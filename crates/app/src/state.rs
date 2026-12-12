//! Keadaan aplikasi: `Browser` plus view-nya. Aksi UI dan event mesin masuk
//! lewat sini, lalu `refresh()` menggambar ulang dari `take_changes()`.
//!
//! Aturan: borrow `browser` tidak boleh ditahan saat memanggil AppKit, karena
//! AppKit bisa memanggil balik handler aksi secara sinkron.

use crate::actions::ActionTarget;
use crate::chat::Chat;
use crate::command_bar::CommandBar;
use crate::devtools::DevTools;
use crate::dialogs;
use crate::favicons::Favicons;
use crate::find_bar::FindBar;
use crate::history_window::HistoryWindow;
use crate::mcp_access::McpAccess;
use crate::password_manager::PasswordManager;
use crate::passwords::Passwords;
use crate::persistence::{self, Loaded};
use crate::window::Ui;
use block2::RcBlock;
use browser_core::browser::{Browser, SinkFactory, UiChange};
use browser_core::engine::{Emulation, Engine, Page};
use browser_core::find_in_page::{self, FindResult};
use browser_core::page_scripts::ELEMENT_PICKER;
use browser_core::settings::{DevToolsDock, Settings};
use browser_core::sleep::Pressure;
use browser_core::spaces_file::SpaceMeta;
use browser_core::suggest::{CommandBarMode, Suggestion};
use browser_core::tabs::TabId;
use engine_webkit::WebKitEngine;
use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_app_kit::{NSApplication, NSWindow};
use objc2_foundation::{NSBundle, NSPoint, NSRect, NSRunLoop, NSSize, NSString};
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

/// Jeda paling pendek antara dua penyimpanan riwayat saat browsing.
const HISTORY_SAVE_INTERVAL: Duration = Duration::from_secs(120);
/// Pergeseran asal jendela privat baru dari jendela aktif (pt).
const CASCADE_STEP: f64 = 26.0;

thread_local! {
    /// Jendela utama aplikasi (tidak dipegang kuat agar siklus hidup tetap di `main`).
    static PRIMARY_WINDOW: RefCell<Weak<AppState>> = const { RefCell::new(Weak::new()) };
    /// Daftar jendela privat yang sedang terbuka; dilepas segera saat jendelanya ditutup.
    static PRIVATE_WINDOWS: RefCell<Vec<Rc<AppState>>> = const { RefCell::new(Vec::new()) };
}

fn register_primary(state: &Rc<AppState>) {
    PRIMARY_WINDOW.with(|slot| *slot.borrow_mut() = Rc::downgrade(state));
}

fn register_private(state: Rc<AppState>) {
    PRIVATE_WINDOWS.with(|list| list.borrow_mut().push(state));
}

fn matches_window(state: &AppState, win: &NSWindow) -> bool {
    let win_ptr = (win as *const NSWindow).cast::<u8>();
    if std::ptr::eq(Retained::as_ptr(&state.ui.window).cast::<u8>(), win_ptr) {
        return true;
    }
    if state.command_bar.is_window(win) {
        return true;
    }
    if let Some(parent) = win.parentWindow()
        && std::ptr::eq(Retained::as_ptr(&state.ui.window).cast::<u8>(), Retained::as_ptr(&parent).cast::<u8>())
    {
        return true;
    }
    false
}

fn find_window_owner(win: &NSWindow) -> Option<Rc<AppState>> {
    if let Some(found) = PRIVATE_WINDOWS.with(|list| list.borrow().iter().find(|s| matches_window(s, win)).cloned()) {
        return Some(found);
    }
    PRIMARY_WINDOW.with(|slot| slot.borrow().upgrade()).filter(|s| matches_window(s, win))
}

/// Mengembalikan `AppState` pemilik `keyWindow` (atau `mainWindow`) saat ini
/// untuk merutekan item menu utama ke jendela privat maupun utama.
pub fn active_window_state(mtm: MainThreadMarker) -> Option<Rc<AppState>> {
    let app = NSApplication::sharedApplication(mtm);
    if let Some(key) = app.keyWindow()
        && let Some(owner) = find_window_owner(&key)
    {
        return Some(owner);
    }
    if let Some(main) = app.mainWindow()
        && let Some(owner) = find_window_owner(&main)
    {
        return Some(owner);
    }
    None
}

/// Menutup jendela privat, menghentikan panel/proses anaknya, dan melepas
/// `Rc<AppState>` di putaran run loop berikutnya agar `WKWebView` dan
/// `nonPersistentDataStore` segera dibebaskan dari RAM tanpa memutus delegate
/// di tengah `windowWillClose:`.
pub fn close_private_window(target: &Rc<AppState>) {
    let removed = PRIVATE_WINDOWS.with(|list| {
        let mut list = list.borrow_mut();
        list.iter().position(|w| Rc::ptr_eq(w, target)).map(|idx| list.remove(idx))
    });
    target.command_bar.dismiss_on_resign_key(target);
    target.devtools.close(target);
    target.chat.close_if_open(target);
    target.chat.shutdown();
    target.password_manager.close_if_open();
    target.passwords.lock(target, false);
    target.ui.window.setDelegate(None);

    if let Some(state) = removed {
        let slot = RefCell::new(Some(state));
        let block = RcBlock::new(move || {
            objc2::rc::autoreleasepool(|_| {
                drop(slot.borrow_mut().take());
            });
        });
        // SAFETY: dijadwalkan dari main thread ke run loop main thread.
        unsafe { NSRunLoop::mainRunLoop().performBlock(&block) };
    }
}

/// Menutup semua jendela privat secara bersih saat aplikasi akan keluar
/// (tanpa pernah menulis apa pun ke disk).
pub fn shutdown_private_windows() {
    let windows: Vec<Rc<AppState>> = PRIVATE_WINDOWS.with(|list| list.borrow_mut().drain(..).collect());
    objc2::rc::autoreleasepool(|_| {
        for state in windows {
            state.command_bar.dismiss_on_resign_key(&state);
            state.devtools.close(&state);
            state.chat.close_if_open(&state);
            state.chat.shutdown();
            state.password_manager.close_if_open();
            state.passwords.lock(&state, false);
            state.ui.window.setDelegate(None);
        }
    });
}

fn tick_private_windows(pressure: Pressure) {
    let windows: Vec<Rc<AppState>> = PRIVATE_WINDOWS.with(|list| list.borrow().clone());
    for state in windows {
        state.tick(pressure);
    }
}

/// Apakah pesan `UiChange::Notice` adalah notifikasi zoom singkat (`"Zoom: 125%"`).
pub fn is_zoom_notice(message: &str) -> bool {
    message
        .strip_prefix("Zoom: ")
        .and_then(|rest| rest.strip_suffix('%'))
        .is_some_and(|pct| !pct.is_empty() && pct.bytes().all(|b| b.is_ascii_digit()))
}

/// Memformat judul jendela untuk mode biasa maupun jendela privat.
pub fn format_window_title(tab_title: &str, private: bool, claude_interact: bool) -> String {
    let mut title = if private {
        if tab_title.is_empty() { "Private — Nesaia".to_string() } else { format!("{tab_title} — Private") }
    } else if tab_title.is_empty() {
        "Nesaia".to_string()
    } else {
        tab_title.to_string()
    };
    if claude_interact {
        title.push_str(" — Claude can interact");
    }
    title
}

/// Mengurai balasan `evaluate_isolated` dari skrip Find in Page.
pub fn parse_find_result(result: Result<String, String>) -> FindResult {
    result.ok().and_then(|raw| serde_json::from_str::<FindResult>(&raw).ok()).unwrap_or_default()
}

/// Menggeser asal jendela baru sedikit ke kanan bawah dari `ref_origin` dan
/// menahannya di dalam `visible` (area layar yang terlihat) bila tersedia.
pub fn cascade_origin(ref_origin: NSPoint, window_size: NSSize, visible: Option<NSRect>) -> NSPoint {
    let mut x = ref_origin.x + CASCADE_STEP;
    let mut y = ref_origin.y - CASCADE_STEP;
    if let Some(area) = visible {
        let max_x = (area.origin.x + area.size.width - window_size.width).max(area.origin.x);
        let max_y = (area.origin.y + area.size.height - window_size.height).max(area.origin.y);
        x = x.clamp(area.origin.x, max_x);
        y = y.clamp(area.origin.y, max_y);
    }
    NSPoint::new(x.round(), y.round())
}

fn build_find_bar(mtm: MainThreadMarker, weak: &Weak<AppState>) -> FindBar {
    let q_weak = weak.clone();
    let on_query: Rc<dyn Fn(String)> = Rc::new(move |query| {
        if let Some(state) = q_weak.upgrade() {
            state.run_find_query(&query);
        }
    });
    let s_weak = weak.clone();
    let on_step: Rc<dyn Fn(bool)> = Rc::new(move |forward| {
        if let Some(state) = s_weak.upgrade() {
            state.find_step(forward);
        }
    });
    let c_weak = weak.clone();
    let on_close: Rc<dyn Fn()> = Rc::new(move || {
        if let Some(state) = c_weak.upgrade() {
            state.close_find_bar();
        }
    });
    FindBar::new(mtm, on_query, on_step, on_close)
}

pub struct AppState {
    mtm: MainThreadMarker,
    me: Weak<AppState>,
    private: bool,
    pub browser: RefCell<Browser<WebKitEngine>>,
    pub ui: Ui,
    /// Penggambaran ulang tab strip sudah dijadwalkan untuk putaran run loop berikutnya.
    tabs_layout_pending: Cell<bool>,
    /// Claude boleh klik, mengetik, dan menjalankan JavaScript lewat MCP.
    /// Selalu mati saat aplikasi dibuka.
    pub claude_interact: Cell<bool>,
    /// Tab tempat pengguna terakhir memakai Pick Element for Claude.
    pub picked_tab: Cell<Option<TabId>>,
    /// Panel Tanya Claude.
    pub chat: Chat,
    /// Panel Developer Tools (Elements, Console, Network).
    pub devtools: DevTools,
    /// Vault password dan tawaran simpan/isi login.
    pub passwords: Passwords,
    /// Jendela Kelola Password.
    pub password_manager: PasswordManager,
    /// Izin program untuk socket kontrol (MCP).
    pub mcp_access: McpAccess,
    /// Command bar melayang (⌘T / ⌘L).
    pub command_bar: CommandBar,
    /// Jendela Riwayat (⌘Y).
    pub history_window: HistoryWindow,
    /// Terakhir kali riwayat disimpan.
    last_history_save: Cell<Instant>,
    /// Lebar sidebar saat pegangan ubah lebar mulai diseret.
    resize_from: Cell<Option<f64>>,
    /// Ukuran panel DevTools saat pegangan ubah ukuran mulai diseret.
    devtools_resize_from: Cell<Option<f64>>,
    /// `spaces.json` dari versi lebih baru (versi formatnya): status tab
    /// tidak disimpan supaya berkas itu tidak tertimpa.
    newer_spaces: Option<u32>,
    /// Id Space dan id tema yang terakhir diterapkan ke UI (untuk animasi & VoiceOver).
    last_space_id: Cell<u64>,
    last_theme_id: Cell<&'static str>,
    /// Favicon untuk sidebar (cache di `<data>/favicons`).
    pub favicons: Favicons,
    /// Generasi permintaan Find in Page untuk membuang balasan asinkron yang usang.
    find_gen: Cell<u64>,
    /// Tab yang terakhir memiliki sorotan Find in Page (untuk dibersihkan saat pindah tab/Space).
    find_tab: Cell<Option<TabId>>,
}

/// Aksi menu konteks tab di sidebar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TabAction {
    TogglePin,
    ToggleFavorite,
    SetPinnedUrl,
    Sleep,
    CopyLink,
}

struct NavInfo {
    can_back: bool,
    can_forward: bool,
    loading: bool,
    progress: f64,
    url: String,
    title: String,
    blank: bool,
}

/// `Contents/Resources/blocklist` di dalam bundle aplikasi.
fn blocklist_dir() -> PathBuf {
    let resources = NSBundle::mainBundle().resourcePath().map(|p| p.to_string()).unwrap_or_default();
    PathBuf::from(resources).join("blocklist")
}

fn debug_enabled() -> bool {
    std::env::var_os("MYBROWSER_DEBUG").is_some()
}

fn sink_factory(weak: Weak<AppState>) -> SinkFactory {
    Box::new(move |id| {
        let weak = weak.clone();
        Box::new(move |event| {
            if debug_enabled() {
                eprintln!("[debug] tab {} event {:?}", id.0, event);
            }
            let Some(state) = weak.upgrade() else { return };
            // Password tidak pernah masuk ke Browser (core): langsung ke
            // pengelola password.
            if let browser_core::engine::PageEvent::CredentialSubmitted { origin, username, password } = event {
                state.passwords.on_credential(&state, origin, username, password);
                return;
            }
            if let browser_core::engine::PageEvent::InspectElementAt { x, y } = event {
                if state.browser.borrow().tabs().active() == id {
                    state.devtools.open_inspect_at(&state, x, y);
                }
                return;
            }
            let is_active = state.browser.borrow().tabs().active() == id;
            let nav_url = match &event {
                browser_core::engine::PageEvent::UrlChanged(u) if is_active => Some(u.to_string()),
                _ => None,
            };
            let load_finished = is_active && matches!(event, browser_core::engine::PageEvent::LoadFinished);
            state.browser.borrow_mut().handle_event(id, event, Instant::now());
            state.refresh();
            if let Some(url) = nav_url {
                state.reset_find_bar();
                state.devtools.on_page_navigated(&url);
            }
            if load_finished {
                state.devtools.on_page_load_finished(&state);
            }
        })
    })
}

impl AppState {
    pub fn new(mtm: MainThreadMarker, loaded: Loaded) -> Rc<AppState> {
        let Loaded { settings, spaces, newer_spaces, corrupt_spaces, spaces_upgraded, histories } = loaded;
        let state = Rc::new_cyclic(|weak: &Weak<AppState>| {
            let target = ActionTarget::new(mtm, weak.clone());
            let initial_space = spaces.spaces.get(spaces.active_space).or(spaces.spaces.first());
            let initial_space_id = initial_space.map_or(1, |s| s.id);
            let theme = browser_core::theme::theme(initial_space.map_or("personal", |s| s.theme.as_str()));
            let find_bar = build_find_bar(mtm, weak);
            let ui = Ui::build(mtm, target, theme, settings.sidebar_width, settings.sidebar_visible, find_bar, false);
            let engine = WebKitEngine::new(mtm);
            engine.set_inspectable(settings.web_inspector_enabled);
            engine.load_blocklists(&blocklist_dir());
            let global = weak.clone();
            engine.set_global_sink(Box::new(move |event| {
                if debug_enabled() {
                    eprintln!("[debug] global event {:?}", event);
                }
                if let Some(state) = global.upgrade() {
                    state.browser.borrow_mut().handle_global_event(event);
                    state.refresh();
                }
            }));
            // Bila `spaces.json` rusak (dan bukan berkas versi lebih baru), pulihkan
            // store WebKit teridentifikasi yang tidak dirujuk Space mana pun.
            if corrupt_spaces && newer_spaces.is_none() {
                let recover_weak = weak.clone();
                engine.fetch_all_store_identifiers(Box::new(move |uuids| {
                    let Some(state) = recover_weak.upgrade() else { return };
                    let recovered = state.browser.borrow_mut().recover_orphaned_stores(&uuids, Instant::now());
                    if recovered > 0 {
                        state.save_spaces_if_allowed();
                        state.refresh();
                        let label = if recovered == 1 { "Space" } else { "Spaces" };
                        state.ui.show_notice(&format!("Recovered {recovered} {label} from saved logins"));
                    }
                }));
            }
            let (dt_dock, dt_height, dt_width) =
                (settings.devtools_dock, settings.devtools_height, settings.devtools_width);
            let browser = Browser::new_with_histories(
                engine,
                settings,
                &spaces,
                histories,
                sink_factory(weak.clone()),
                Instant::now(),
            );
            let devtools = DevTools::default();
            devtools.init_from_settings(dt_dock, dt_height, dt_width);
            AppState {
                mtm,
                me: weak.clone(),
                private: false,
                browser: RefCell::new(browser),
                ui,
                tabs_layout_pending: Cell::new(false),
                claude_interact: Cell::new(false),
                picked_tab: Cell::new(None),
                chat: Chat::default(),
                devtools,
                passwords: Passwords::default(),
                password_manager: PasswordManager::default(),
                mcp_access: McpAccess::default(),
                last_history_save: Cell::new(Instant::now()),
                command_bar: CommandBar::default(),
                history_window: HistoryWindow::default(),
                newer_spaces,
                last_space_id: Cell::new(initial_space_id),
                last_theme_id: Cell::new(theme.id),
                resize_from: Cell::new(None),
                devtools_resize_from: Cell::new(None),
                favicons: Favicons::new(persistence::data_dir().join("favicons")),
                find_gen: Cell::new(0),
                find_tab: Cell::new(None),
            }
        });
        state.ui.sidebar.install_drops(Rc::downgrade(&state));
        state.install_window_hooks();
        register_primary(&state);
        // Ikon situs yang tidak lagi ada di tab atau riwayat (mis. riwayat
        // dimatikan, atau sudah kedaluwarsa) tidak disimpan sebagai jejak.
        state.favicons.forget_unused(&state);
        if spaces_upgraded {
            state.save_spaces_if_allowed();
        }
        if state.newer_spaces.is_some() {
            state.ui.show_notice("Tabs won't be saved: spaces.json was written by a newer version of Nesaia.");
        }
        state
    }

    /// Membuka jendela privat baru: penyimpanan ephemeral (RAM saja), tanpa
    /// riwayat, tanpa penulisan ke disk, dan tidak terhubung ke server MCP.
    pub fn new_private(mtm: MainThreadMarker, settings: Settings) -> Rc<AppState> {
        let ref_frame = active_window_state(mtm)
            .or_else(|| PRIMARY_WINDOW.with(|s| s.borrow().upgrade()))
            .map(|s| s.ui.window.frame());
        let state = Rc::new_cyclic(|weak: &Weak<AppState>| {
            let target = ActionTarget::new(mtm, weak.clone());
            let theme = &browser_core::theme::PRIVATE;
            let find_bar = build_find_bar(mtm, weak);
            let ui = Ui::build(mtm, target, theme, settings.sidebar_width, settings.sidebar_visible, find_bar, true);
            let engine = WebKitEngine::new(mtm);
            engine.set_inspectable(settings.web_inspector_enabled);
            engine.load_blocklists(&blocklist_dir());
            let global = weak.clone();
            engine.set_global_sink(Box::new(move |event| {
                if debug_enabled() {
                    eprintln!("[debug] private global event {:?}", event);
                }
                if let Some(state) = global.upgrade() {
                    state.browser.borrow_mut().handle_global_event(event);
                    state.refresh();
                }
            }));
            let (dt_dock, dt_height, dt_width) =
                (settings.devtools_dock, settings.devtools_height, settings.devtools_width);
            let browser = Browser::new_private(engine, settings, sink_factory(weak.clone()), Instant::now());
            let devtools = DevTools::default();
            devtools.init_from_settings(dt_dock, dt_height, dt_width);
            AppState {
                mtm,
                me: weak.clone(),
                private: true,
                browser: RefCell::new(browser),
                ui,
                tabs_layout_pending: Cell::new(false),
                claude_interact: Cell::new(false),
                picked_tab: Cell::new(None),
                chat: Chat::default(),
                devtools,
                passwords: Passwords::default(),
                password_manager: PasswordManager::default(),
                mcp_access: McpAccess::default(),
                last_history_save: Cell::new(Instant::now()),
                command_bar: CommandBar::default(),
                history_window: HistoryWindow::default(),
                newer_spaces: None,
                last_space_id: Cell::new(1),
                last_theme_id: Cell::new(theme.id),
                resize_from: Cell::new(None),
                devtools_resize_from: Cell::new(None),
                favicons: Favicons::new(persistence::data_dir().join("favicons")),
                find_gen: Cell::new(0),
                find_tab: Cell::new(None),
            }
        });
        state.ui.sidebar.install_drops(Rc::downgrade(&state));
        state.install_window_hooks();
        state.passwords.install_lock_observers(&state);
        if let Some(base) = ref_frame {
            let win_size = state.ui.window.frame().size;
            let visible = state.ui.window.screen().map(|s| s.visibleFrame());
            let origin = cascade_origin(base.origin, win_size, visible);
            state.ui.window.setFrameOrigin(origin);
        }
        state.refresh();
        register_private(state.clone());
        state.ui.window.makeKeyAndOrderFront(None);
        state
    }

    pub fn is_private(&self) -> bool {
        self.private
    }

    pub fn open_private_window(&self) {
        let settings = self.browser.borrow().settings().clone();
        let _ = AppState::new_private(self.mtm, settings);
    }

    fn nav_info(&self) -> NavInfo {
        let b = self.browser.borrow();
        let tab = b.tabs().get(b.tabs().active()).expect("tab aktif ada");
        NavInfo {
            can_back: tab.can_back,
            can_forward: tab.can_forward,
            loading: tab.loading,
            progress: tab.progress,
            url: tab.url.as_ref().map(|u| u.to_string()).unwrap_or_default(),
            title: tab.title.clone(),
            blank: tab.url.is_none(),
        }
    }

    pub fn refresh(&self) {
        let changes = self.browser.borrow_mut().take_changes();
        if changes.is_empty() {
            return;
        }
        let has = |c: UiChange| changes.contains(&c);
        let nav = self.nav_info();

        if has(UiChange::Space) {
            self.command_bar.close_if_open(self);
            self.reset_find_bar();
            let (space_id, space_name, theme_id, spaces_snapshot, active_idx) = {
                let b = self.browser.borrow();
                let s = b.space();
                (
                    s.id,
                    s.name.clone(),
                    s.theme.clone(),
                    b.spaces().into_iter().cloned().collect::<Vec<SpaceMeta>>(),
                    b.active_space_index(),
                )
            };
            let theme = browser_core::theme::theme(&theme_id);
            let prev_space = self.last_space_id.replace(space_id);
            let prev_theme = self.last_theme_id.replace(theme.id);
            let space_switched = prev_space != space_id;
            let theme_changed = prev_theme != theme.id;
            self.ui.set_theme(theme, theme_changed);
            self.ui.sidebar.render_spaces(&spaces_snapshot, active_idx);
            self.ui.card.show_empty(nav.blank.then_some(space_name.as_str()));
            self.history_window.space_changed(self);
            if space_switched {
                self.announce_space(&space_name);
            }
        }
        if has(UiChange::Tabs) || has(UiChange::Active) || has(UiChange::Space) {
            self.layout_sidebar();
            self.update_window_title(&nav.title);
        }
        if has(UiChange::Active) {
            self.command_bar.close_if_open(self);
            self.reset_find_bar();
            let (view, viewport) = {
                let b = self.browser.borrow();
                (b.active_view(), b.active_viewport())
            };
            self.ui.show_content(view, viewport);
            let space = self.browser.borrow().space().name.clone();
            self.ui.card.show_empty(nav.blank.then_some(space.as_str()));
        } else if has(UiChange::Layout) {
            let viewport = self.browser.borrow().active_viewport();
            self.ui.layout_content(viewport);
        }
        if (has(UiChange::Active) || has(UiChange::Space))
            && let Some(me) = self.me.upgrade()
        {
            self.devtools.on_active_tab_changed(&me);
        }
        let active_changed = has(UiChange::Active);
        if has(UiChange::Nav) || active_changed {
            self.ui.sidebar.update_nav(nav.can_back, nav.can_forward, nav.loading, &nav.url);
            self.ui.card.set_progress(nav.loading && !nav.blank, nav.progress, !active_changed);
        }
        if has(UiChange::Nav) || active_changed || has(UiChange::Settings) {
            self.ui.sidebar.update_blocker(self.blocker_menu_state());
        }
        if has(UiChange::Settings) && !self.private {
            let settings = self.browser.borrow().settings().clone();
            persistence::save_settings(&settings);
        }
        if has(UiChange::History) && !has(UiChange::Space) {
            self.history_window.changed(self);
        }
        for change in changes {
            match change {
                UiChange::Notice(message) => {
                    if is_zoom_notice(&message) {
                        self.ui.show_brief_notice(&message);
                    } else {
                        self.ui.show_notice(&message);
                    }
                }
                UiChange::Loaded(id) => {
                    if !self.private
                        && let Some(me) = self.me.upgrade()
                    {
                        self.favicons.page_loaded(&me, id);
                    }
                }
                _ => {}
            }
        }
    }

    /// Judul window mengikuti tab aktif, ditambah penanda jendela privat dan
    /// selama Claude boleh berinteraksi.
    fn update_window_title(&self, tab_title: &str) {
        let title = format_window_title(tab_title, self.private, self.claude_interact.get());
        self.ui.window.setTitle(&NSString::from_str(&title));
    }

    pub fn toggle_claude_interact(&self) {
        let on = !self.claude_interact.get();
        self.claude_interact.set(on);
        let title = self.nav_info().title;
        self.update_window_title(&title);
        self.ui.card.set_outline(on);
        self.ui.sidebar.set_interact(on);
        self.ui.show_notice(if on {
            "Claude can now click, type, and run JavaScript"
        } else {
            "Claude interaction turned off"
        });
        self.chat.sync_mode(self);
    }

    /// Mode Tunjuk Elemen di tab aktif: pengguna mengklik satu elemen, lalu
    /// Claude membacanya lewat get_selection.
    pub fn start_pick(&self) {
        let id = self.browser.borrow().tabs().active();
        let started = self.browser.borrow().page(id).map(|page| page.run_script(ELEMENT_PICKER)).is_some();
        if !started {
            self.ui.show_notice("Open a page first to pick an element");
            return;
        }
        self.picked_tab.set(Some(id));
        // Fokus ke halaman supaya Esc sampai ke mode pilih, bukan ke address bar.
        if let Some(view) = self.ui.shown_view() {
            self.ui.window.makeFirstResponder(Some(&view));
        }
        self.ui.show_notice("Click the element to show Claude (Esc to cancel)");
    }

    /// Rc dari state ini (untuk pengait uji yang butuh `&Rc<AppState>`).
    #[cfg(debug_assertions)]
    pub fn me(&self) -> Option<Rc<AppState>> {
        self.me.upgrade()
    }

    pub fn mtm(&self) -> MainThreadMarker {
        self.mtm
    }

    pub fn weak(&self) -> Weak<AppState> {
        self.me.clone()
    }

    pub fn check_for_updates(&self) {
        crate::updater::check(self);
    }

    /// Jendela untuk dialog: jendela yang sedang aktif (mis. Kelola Password),
    /// kalau tidak ada, jendela browser.
    pub fn dialog_window(&self) -> objc2::rc::Retained<objc2_app_kit::NSWindow> {
        objc2_app_kit::NSApplication::sharedApplication(self.mtm).keyWindow().unwrap_or_else(|| self.ui.window.clone())
    }

    /// Tab aktif sedang memakai emulasi perangkat dari Claude.
    pub fn active_emulated(&self) -> bool {
        let b = self.browser.borrow();
        b.tabs().get(b.tabs().active()).is_some_and(|t| t.emulation != Emulation::default())
    }

    pub fn reset_emulation(&self) {
        let id = self.browser.borrow().tabs().active();
        self.browser.borrow_mut().set_emulation(id, Emulation::default());
        self.refresh();
        self.ui.show_notice("Back to normal view");
    }

    /// Menjadwalkan penggambaran ulang sidebar di putaran run loop berikutnya.
    /// Tidak langsung, karena aksi baris tab sendiri yang sering memicunya, dan
    /// membuang baris itu di tengah aksinya berisiko crash.
    pub fn layout_sidebar(&self) {
        if self.tabs_layout_pending.replace(true) {
            return;
        }
        let me = self.me.clone();
        let block = RcBlock::new(move || {
            if let Some(state) = me.upgrade() {
                state.tabs_layout_pending.set(false);
                let (model, spaces, active_space_index) = {
                    let b = state.browser.borrow();
                    (
                        browser_core::sidebar::sidebar_model(b.tabs()),
                        b.spaces().into_iter().cloned().collect::<Vec<SpaceMeta>>(),
                        b.active_space_index(),
                    )
                };
                let pointer = state.ui.window.mouseLocationOutsideOfEventStream();
                state.ui.sidebar.render(
                    &model,
                    &spaces,
                    active_space_index,
                    &state.favicons,
                    &state.ui.target,
                    Some(pointer),
                );
            }
        });
        // SAFETY: dijadwalkan dari main thread ke run loop main thread.
        unsafe { NSRunLoop::mainRunLoop().performBlock(&block) };
    }

    /// Dipanggil timer (Normal) dan sinyal memory pressure (Warning/Critical).
    pub fn tick(&self, pressure: Pressure) {
        self.browser.borrow_mut().tick(Instant::now(), pressure);
        self.passwords.tick(self);
        if debug_enabled() {
            eprintln!("[debug] WKWebView terlepas yang masih hidup: {}", engine_webkit::dropped_webviews_alive());
            let b = self.browser.borrow();
            for (space, t, _) in b.all_tabs() {
                eprintln!(
                    "[debug] tick {:?}: [{}] tab {} awake={} pending={} media={} idle={:?}",
                    pressure,
                    space.name,
                    t.id.0,
                    t.awake,
                    t.sleep_pending,
                    t.media_active,
                    t.last_viewed.elapsed()
                );
            }
        }
        self.refresh();
        if self.private {
            return;
        }
        let spaces = self.browser.borrow_mut().session_if_dirty();
        if let Some(spaces) = spaces
            && self.newer_spaces.is_none()
        {
            persistence::save_spaces(&spaces);
        }
        // Riwayat bisa sekitar 1,5 MB per Space: disimpan paling sering sekali per 2 menit.
        if self.last_history_save.get().elapsed() >= HISTORY_SAVE_INTERVAL {
            let dirty = self.browser.borrow_mut().history_bytes_if_dirty_for_spaces();
            if !dirty.is_empty() {
                for (meta, bytes) in dirty {
                    if self.can_persist_history(&meta) {
                        persistence::save_history_for(&meta, &bytes);
                    }
                }
                self.last_history_save.set(Instant::now());
            }
        }
        tick_private_windows(pressure);
    }

    /// Apakah berkas riwayat Space ini aman ditulis/dihapus (bukan jendela privat
    /// dan bukan Space sintetis saat `spaces.json` berasal dari versi lebih baru).
    pub fn can_persist_history(&self, space: &SpaceMeta) -> bool {
        !self.private && persistence::can_persist_history(space, self.newer_spaces)
    }

    /// Menyimpan `spaces.json` sekarang bila bukan jendela privat dan bukan berkas versi lebih baru.
    pub fn save_spaces_if_allowed(&self) {
        if !self.private && self.newer_spaces.is_none() {
            let spaces = self.browser.borrow().spaces_file();
            persistence::save_spaces(&spaces);
        }
    }

    /// Menyimpan riwayat Space aktif sekarang (setelah dihapus pengguna).
    pub fn save_history_now(&self) {
        if self.private {
            return;
        }
        let (meta, bytes) = self.browser.borrow_mut().active_history_bytes();
        if self.can_persist_history(&meta) {
            persistence::save_history_for(&meta, &bytes);
        }
        self.last_history_save.set(Instant::now());
    }

    /// Menyimpan riwayat Space tertentu sekarang (mis. selesai Clear History).
    pub fn save_history_for_space_now(&self, space_id: u64) {
        if self.private {
            return;
        }
        if let Some((meta, bytes)) = self.browser.borrow_mut().history_bytes_for_space(space_id) {
            if self.can_persist_history(&meta) {
                persistence::save_history_for(&meta, &bytes);
            }
            self.last_history_save.set(Instant::now());
        }
    }

    /// Dipanggil saat aplikasi akan keluar: sesi selalu disimpan. Pengaturan
    /// hanya disimpan saat berubah (UiChange::Settings), supaya editan tangan
    /// di settings.json tidak ditimpa nilai lama di memory.
    pub fn save_all(&self) {
        if self.private {
            return;
        }
        self.favicons.forget_unused(self);
        self.save_spaces_if_allowed();
        for (meta, bytes) in self.browser.borrow_mut().history_bytes_if_dirty_for_spaces() {
            if self.can_persist_history(&meta) {
                persistence::save_history_for(&meta, &bytes);
            }
        }
    }

    /// URL dari argumen baris perintah. URL pertama memakai tab aktif kalau
    /// tab itu masih kosong.
    pub fn open_urls(&self, urls: &[String]) {
        // Tab baru masuk di paling atas Today, jadi URL dibuka dari belakang
        // supaya urutan di sidebar sama dengan urutan argumen (yang pertama aktif).
        for (i, url) in urls.iter().rev().enumerate() {
            let blank = self.nav_info().blank;
            if !(i == 0 && blank) {
                self.browser.borrow_mut().new_tab(Instant::now());
            }
            self.browser.borrow_mut().navigate(url, Instant::now());
        }
        if !urls.is_empty() {
            self.command_bar.close_if_open(self);
        }
        self.refresh();
    }

    /// ⌘T, tombol "＋ New Tab", dan pill kosong membuka command bar mode `NewTab`
    /// tanpa membuat tab kosong lebih dulu (§8).
    pub fn new_tab(&self) {
        self.open_command_bar(CommandBarMode::NewTab);
    }

    pub fn close_active_tab(&self) {
        let id = self.browser.borrow().tabs().active();
        self.browser.borrow_mut().close_tab(id, Instant::now());
        self.refresh();
    }

    pub fn close_tab(&self, id: u64) {
        self.browser.borrow_mut().close_tab(TabId(id), Instant::now());
        self.refresh();
    }

    /// Aksi pada satu tab dari menu konteks sidebar atau menu File (`None`: tab aktif).
    pub fn tab_action(&self, id: Option<u64>, action: TabAction) {
        let id = id.map_or_else(|| self.browser.borrow().tabs().active(), TabId);
        match action {
            TabAction::TogglePin => {
                self.browser.borrow_mut().toggle_pin(id);
            }
            TabAction::ToggleFavorite => {
                self.browser.borrow_mut().toggle_favorite(id);
            }
            TabAction::SetPinnedUrl => {
                self.browser.borrow_mut().set_pinned_url(id);
            }
            TabAction::Sleep => {
                self.browser.borrow_mut().request_sleep(id);
            }
            TabAction::CopyLink => {
                let url = self.browser.borrow().tab(id).and_then(|(_, t)| t.url.as_ref().map(|u| u.to_string()));
                if let Some(url) = url {
                    let board = objc2_app_kit::NSPasteboard::generalPasteboard();
                    board.clearContents();
                    // SAFETY: tipe string standar pasteboard.
                    board
                        .setString_forType(&NSString::from_str(&url), unsafe { objc2_app_kit::NSPasteboardTypeString });
                }
            }
        }
        self.refresh();
    }

    fn install_window_hooks(&self) {
        let (edge, sidebar, resize, dt_resize) = (self.me.clone(), self.me.clone(), self.me.clone(), self.me.clone());
        self.ui.install_hooks(
            Rc::new(move |inside| {
                if let Some(s) = edge.upgrade() {
                    s.edge_hover(inside);
                }
            }),
            Rc::new(move |inside| {
                if let Some(s) = sidebar.upgrade() {
                    s.sidebar_hover(inside);
                }
            }),
            Rc::new(move |dx, done| {
                if let Some(s) = resize.upgrade() {
                    s.resize_sidebar(dx, done);
                }
            }),
        );
        self.ui.set_devtools_resize_handler(Rc::new(move |delta, done| {
            if let Some(s) = dt_resize.upgrade() {
                s.resize_devtools(delta, done);
            }
        }));
    }

    /// ⌘S: sembunyikan atau tampilkan sidebar (disimpan di pengaturan).
    pub fn toggle_sidebar(&self) {
        let visible = self.ui.sidebar_mode() != crate::layout::SidebarMode::Docked;
        self.ui.set_sidebar_visible(visible);
        self.browser.borrow_mut().update_settings(|s| s.sidebar_visible = visible);
        self.layout_sidebar();
        self.refresh();
    }

    /// Kursor masuk/keluar pita tepi kiri saat sidebar tersembunyi; setelah
    /// diam 150 ms di sana, sidebar muncul melayang.
    pub fn edge_hover(&self, inside: bool) {
        self.ui.set_edge_hovered(inside);
        if !inside || self.command_bar.is_open() || self.ui.sidebar_mode() != crate::layout::SidebarMode::Hidden {
            return;
        }
        let me = self.me.clone();
        let show = RcBlock::new(move |_timer: std::ptr::NonNull<objc2_foundation::NSTimer>| {
            if let Some(s) = me.upgrade()
                && s.ui.edge_hovered()
                && !s.command_bar.is_open()
            {
                s.ui.show_overlay();
                s.layout_sidebar();
            }
        });
        let _ = unsafe { objc2_foundation::NSTimer::scheduledTimerWithTimeInterval_repeats_block(0.15, false, &show) };
    }

    /// Kursor keluar dari sidebar yang melayang: sidebar kembali tersembunyi.
    pub fn sidebar_hover(&self, inside: bool) {
        if inside {
            return;
        }
        if self.ui.sidebar_mode() == crate::layout::SidebarMode::Overlay {
            self.ui.hide_overlay();
        }
    }

    /// Pegangan ubah lebar diseret sejauh `dx`; saat dilepas, lebarnya disimpan.
    pub fn resize_sidebar(&self, dx: f64, done: bool) {
        let from = match self.resize_from.get() {
            Some(from) => from,
            None => {
                let from = self.ui.sidebar_width();
                self.resize_from.set(Some(from));
                from
            }
        };
        self.ui.set_sidebar_width(from + dx);
        if done {
            self.resize_from.set(None);
            let width = self.ui.sidebar_width();
            self.browser.borrow_mut().update_settings(|s| s.sidebar_width = width);
            self.refresh();
        }
        self.layout_sidebar();
    }

    /// Pegangan ubah ukuran DevTools diseret sejauh `delta` (ke atas untuk
    /// Bottom, ke kanan untuk Right); saat dilepas, ukurannya disimpan.
    pub fn resize_devtools(&self, delta: f64, done: bool) {
        let Some(me) = self.me.upgrade() else { return };
        let from = match self.devtools_resize_from.get() {
            Some(from) => from,
            None => {
                let from = self.ui.devtools_size();
                self.devtools_resize_from.set(Some(from));
                from
            }
        };
        let next = match self.devtools.dock() {
            DevToolsDock::Bottom => from + delta,
            DevToolsDock::Right => from - delta,
        };
        if done {
            self.devtools_resize_from.set(None);
        }
        self.devtools.resize(&me, next, done);
    }

    pub fn active_tab_id(&self) -> Option<u64> {
        Some(self.browser.borrow().tabs().active().0)
    }

    pub fn save_devtools_settings(&self, dock: DevToolsDock, height: f64, width: f64) {
        self.browser.borrow_mut().update_settings(|s| {
            s.devtools_dock = dock;
            s.devtools_height = height;
            s.devtools_width = width;
        });
        self.refresh();
    }

    /// Memindahkan tab ke bagian sidebar `kind` di posisi `at` (seret-lepas).
    pub fn place_tab(&self, id: u64, kind: browser_core::tabs::TabKind, at: usize) {
        self.browser.borrow_mut().place_tab(TabId(id), kind, at);
        self.refresh();
    }

    /// Bagian tab aktif dan apakah tab itu kosong (untuk judul menu Pin/Favorit).
    pub fn active_tab_kind(&self) -> Option<(browser_core::tabs::TabKind, bool)> {
        let b = self.browser.borrow();
        b.tabs().get(b.tabs().active()).map(|t| (t.kind, t.is_blank()))
    }

    pub fn active_saved_differs(&self) -> bool {
        let b = self.browser.borrow();
        b.tabs().get(b.tabs().active()).is_some_and(|t| {
            t.kind != browser_core::tabs::TabKind::Today && t.saved_url.is_some() && t.saved_url != t.url
        })
    }

    pub fn select_tab(&self, id: u64) {
        self.browser.borrow_mut().activate(TabId(id), Instant::now());
        self.refresh();
        self.layout_sidebar();
    }

    pub fn select_tab_index(&self, index: usize) {
        self.browser.borrow_mut().activate_index(index, Instant::now());
        self.refresh();
    }

    pub fn next_tab(&self) {
        self.browser.borrow_mut().activate_next(Instant::now());
        self.refresh();
    }

    pub fn previous_tab(&self) {
        self.browser.borrow_mut().activate_previous(Instant::now());
        self.refresh();
    }

    pub fn reopen_closed_tab(&self) {
        self.browser.borrow_mut().reopen_closed_tab(Instant::now());
        self.refresh();
    }

    /// ⌘L atau klik tampilan alamat sidebar: buka command bar mode `CurrentTab`.
    pub fn focus_address(&self) {
        self.open_command_bar(CommandBarMode::CurrentTab);
    }

    pub fn open_command_bar(&self, mode: CommandBarMode) {
        if let Some(me) = self.me.upgrade() {
            self.command_bar.open(&me, mode);
        }
    }

    pub fn dismiss_command_bar(&self) {
        self.command_bar.close(self);
    }

    /// Membuka input yang diketik di command bar tanpa baris saran terpilih.
    pub fn navigate_command_bar_text(&self, text: &str, open_in_new_tab: bool) {
        let ok = if open_in_new_tab {
            self.browser.borrow_mut().open_from_address_in_new_tab(text, Instant::now()).is_some()
        } else {
            self.browser.borrow_mut().navigate_from_address(text, Instant::now())
        };
        self.refresh();
        if ok && let Some(view) = self.ui.shown_view() {
            self.ui.window.makeFirstResponder(Some(&view));
        }
    }

    /// Membuka baris saran dari command bar (tab baru atau tab aktif).
    pub fn activate_command_bar_suggestion(&self, suggestion: &Suggestion, open_in_new_tab: bool) {
        let ok = if open_in_new_tab {
            self.browser.borrow_mut().open_suggestion_in_new_tab(suggestion, Instant::now())
        } else {
            self.browser.borrow_mut().open_suggestion(suggestion, Instant::now())
        };
        self.refresh();
        if ok && let Some(view) = self.ui.shown_view() {
            self.ui.window.makeFirstResponder(Some(&view));
        }
    }

    /// Status menu pemblokir: `None` kalau tab aktif tidak punya host (menu
    /// dinonaktifkan), `Some(true)` kalau pemblokir dimatikan untuk situs ini.
    pub fn blocker_menu_state(&self) -> Option<bool> {
        let b = self.browser.borrow();
        let tab = b.tabs().get(b.tabs().active())?;
        tab.url.as_ref()?.host_str()?;
        Some(b.active_host_excepted())
    }

    pub fn toggle_blocker(&self) {
        self.browser.borrow_mut().toggle_blocker_exception();
        self.refresh();
    }

    pub fn copy_active_link(&self) {
        let url = {
            let b = self.browser.borrow();
            b.tabs().get(b.tabs().active()).and_then(|t| t.url.as_ref().map(|u| u.to_string()))
        };
        if let Some(url) = url {
            let board = objc2_app_kit::NSPasteboard::generalPasteboard();
            board.clearContents();
            // SAFETY: tipe string standar pasteboard.
            board.setString_forType(&NSString::from_str(&url), unsafe { objc2_app_kit::NSPasteboardTypeString });
            self.ui.show_notice("Link copied");
        }
    }

    pub fn cycle_theme(&self) {
        let theme = self.browser.borrow_mut().cycle_theme();
        self.refresh();
        self.ui.show_notice(&format!("Theme: {}", theme.name));
    }

    /// Mengumumkan nama Space baru ke VoiceOver saat berpindah Space (§14).
    fn announce_space(&self, name: &str) {
        use objc2_app_kit::{
            NSAccessibilityAnnouncementKey, NSAccessibilityAnnouncementRequestedNotification,
            NSAccessibilityPostNotificationWithUserInfo, NSAccessibilityPriorityKey, NSAccessibilityPriorityLevel,
        };
        use objc2_foundation::{NSDictionary, NSNumber};
        let msg = NSString::from_str(&format!("Space {name}"));
        let priority = NSNumber::new_isize(NSAccessibilityPriorityLevel::Medium.0);
        // SAFETY: pasangan kunci dan nilai sesuai dokumentasi AppKit Accessibility.
        unsafe {
            let info = NSDictionary::from_slices(
                &[NSAccessibilityAnnouncementKey, NSAccessibilityPriorityKey],
                &[&*msg as &AnyObject, &*priority as &AnyObject],
            );
            NSAccessibilityPostNotificationWithUserInfo(
                &self.ui.window,
                NSAccessibilityAnnouncementRequestedNotification,
                Some(&info),
            );
        }
    }

    // ---- Operasi Space ----

    pub fn switch_space(&self, index: usize) -> bool {
        let switched = self.browser.borrow_mut().switch_space(index, Instant::now());
        self.refresh();
        switched
    }

    pub fn switch_space_by_id(&self, id: u64) -> bool {
        let switched = self.browser.borrow_mut().switch_space_by_id(id, Instant::now());
        self.refresh();
        switched
    }

    pub fn next_space(&self) -> bool {
        let switched = self.browser.borrow_mut().next_space(Instant::now());
        self.refresh();
        switched
    }

    pub fn prev_space(&self) -> bool {
        let switched = self.browser.borrow_mut().prev_space(Instant::now());
        self.refresh();
        switched
    }

    fn guard_newer_spaces(&self) -> bool {
        if self.private {
            return false;
        }
        if self.newer_spaces.is_some() {
            self.ui.show_notice("Spaces can't be changed: spaces.json was written by a newer version of Nesaia.");
            return false;
        }
        true
    }

    pub fn create_space(&self, name: &str, theme: &str) -> Option<u64> {
        if !self.guard_newer_spaces() {
            return None;
        }
        let id = self.browser.borrow_mut().create_space(name, theme, Instant::now())?;
        self.browser.borrow_mut().switch_space_by_id(id, Instant::now());
        self.save_spaces_if_allowed();
        self.refresh();
        Some(id)
    }

    pub fn rename_space(&self, id: u64, name: &str) -> bool {
        if !self.guard_newer_spaces() {
            return false;
        }
        let renamed = self.browser.borrow_mut().rename_space(id, name);
        if renamed {
            self.save_spaces_if_allowed();
            self.refresh();
        }
        renamed
    }

    pub fn set_space_theme(&self, id: u64, theme: &str) -> bool {
        if !self.guard_newer_spaces() {
            return false;
        }
        let changed = self.browser.borrow_mut().set_space_theme(id, theme);
        if changed {
            self.save_spaces_if_allowed();
            self.refresh();
        }
        changed
    }

    pub fn delete_space(&self, id: u64) -> bool {
        if !self.guard_newer_spaces() {
            return false;
        }
        let removed = self.browser.borrow_mut().delete_space(id, Instant::now());
        let Some(meta) = removed else { return false };
        if self.can_persist_history(&meta) {
            persistence::delete_history_file(&meta);
        }
        self.favicons.forget_unused(self);
        self.save_spaces_if_allowed();
        self.refresh();
        self.ui.show_notice(&format!("Deleted Space “{}”", meta.name));
        true
    }

    pub fn move_tab_to_space(&self, tab_id: u64, target_space_id: u64) {
        let target_name = self.browser.borrow().space_by_id(target_space_id).map(|s| s.name.clone());
        let moved = self.browser.borrow_mut().move_tab_to_space(TabId(tab_id), target_space_id, Instant::now());
        self.refresh();
        if moved.is_some()
            && let Some(name) = target_name
        {
            self.ui.show_notice(&format!("Moved tab to {name}"));
        }
    }

    pub fn prompt_new_space(&self) {
        if !self.guard_newer_spaces() {
            return;
        }
        let default_theme = {
            let b = self.browser.borrow();
            let used: Vec<&str> = b.spaces().into_iter().map(|s| s.theme.as_str()).collect();
            browser_core::theme::PRESETS
                .iter()
                .find(|t| !used.contains(&t.id))
                .unwrap_or(&browser_core::theme::PRESETS[0])
                .id
        };
        let weak = self.me.clone();
        let shown = dialogs::new_space(&self.dialog_window(), default_theme, move |result| {
            let (Some(state), Some((name, theme))) = (weak.upgrade(), result) else { return };
            state.create_space(&name, &theme);
        });
        if !shown {
            self.ui.show_notice("Close the other dialog first, then try New Space again");
        }
    }

    pub fn prompt_rename_space(&self, id: Option<u64>) {
        if !self.guard_newer_spaces() {
            return;
        }
        let target = {
            let b = self.browser.borrow();
            match id {
                Some(id) => b.space_by_id(id).map(|s| (s.id, s.name.clone())),
                None => Some((b.space().id, b.space().name.clone())),
            }
        };
        let Some((space_id, current_name)) = target else { return };
        let weak = self.me.clone();
        let shown = dialogs::rename_space(&self.dialog_window(), &current_name, move |result| {
            let (Some(state), Some(new_name)) = (weak.upgrade(), result) else { return };
            state.rename_space(space_id, &new_name);
        });
        if !shown {
            self.ui.show_notice("Close the other dialog first, then try Rename Space again");
        }
    }

    pub fn prompt_delete_space(&self, id: Option<u64>) {
        if !self.guard_newer_spaces() {
            return;
        }
        let target = {
            let b = self.browser.borrow();
            if b.spaces().len() <= 1 {
                None
            } else {
                match id {
                    Some(id) => b.space_by_id(id).map(|s| (s.id, s.name.clone())),
                    None => Some((b.space().id, b.space().name.clone())),
                }
            }
        };
        let Some((space_id, name)) = target else {
            self.ui.show_notice("Can't delete the last remaining Space");
            return;
        };
        let weak = self.me.clone();
        let shown = dialogs::delete_space(&self.dialog_window(), &name, move |confirmed| {
            if confirmed && let Some(state) = weak.upgrade() {
                state.delete_space(space_id);
            }
        });
        if !shown {
            self.ui.show_notice("Close the other dialog first, then try Delete Space again");
        }
    }

    pub fn reload_or_stop(&self) {
        self.browser.borrow_mut().reload_or_stop();
        self.refresh();
    }

    pub fn reload_ignoring_cache(&self) {
        if self.active_tab_is_blank() {
            return;
        }
        self.browser.borrow_mut().reload_ignoring_cache();
        self.refresh();
    }

    pub fn zoom_in(&self) {
        if self.active_tab_is_blank() {
            return;
        }
        self.browser.borrow_mut().zoom_in();
        self.refresh();
    }

    pub fn zoom_out(&self) {
        if self.active_tab_is_blank() {
            return;
        }
        self.browser.borrow_mut().zoom_out();
        self.refresh();
    }

    pub fn zoom_reset(&self) {
        if self.active_tab_is_blank() {
            return;
        }
        self.browser.borrow_mut().zoom_reset();
        self.refresh();
    }

    pub fn prompt_clear_website_data(&self) {
        if self.private {
            return;
        }
        let space_name = self.browser.borrow().space().name.clone();
        let title = format!("Clear Website Data for “{space_name}”?");
        let info = format!(
            "All cookies, cache, and local storage for {space_name} will be removed. \
             You may be signed out of websites in this Space. Saved passwords are kept."
        );
        let weak = self.me.clone();
        let shown =
            dialogs::confirm(&self.dialog_window(), &title, &info, &["Clear Website Data", "Cancel"], move |button| {
                if button == 0
                    && let Some(state) = weak.upgrade()
                {
                    state.browser.borrow_mut().clear_active_space_website_data();
                    state.refresh();
                }
            });
        if !shown {
            self.ui.show_notice("Close the other dialog first, then try Clear Website Data again");
        }
    }

    // ---- Find in Page (⌘F / ⌘G / ⇧⌘G / Esc) ----

    pub fn active_tab_is_blank(&self) -> bool {
        let b = self.browser.borrow();
        b.tabs().get(b.tabs().active()).is_none_or(|t| t.is_blank())
    }

    pub fn find_query(&self) -> String {
        self.ui.card.find_bar().map_or_else(String::new, |fb| fb.query())
    }

    pub fn open_find_bar(&self) {
        if self.active_tab_is_blank() {
            return;
        }
        self.command_bar.close_if_open(self);
        let Some(find_bar) = self.ui.card.find_bar() else { return };
        find_bar.show(&self.ui.window);
        let query = find_bar.query();
        if !query.is_empty() {
            self.run_find_query(&query);
        }
    }

    fn run_find_query(&self, query: &str) {
        let generation = self.find_gen.get().wrapping_add(1);
        self.find_gen.set(generation);
        if query.is_empty() {
            let target = self.find_tab.take().unwrap_or_else(|| self.browser.borrow().tabs().active());
            if let Some(page) = self.browser.borrow().page(target) {
                page.evaluate_isolated(&find_in_page::clear(), Box::new(|_| {}));
            }
            if let Some(fb) = self.ui.card.find_bar() {
                fb.set_matches(0, 0);
            }
            return;
        }
        let b = self.browser.borrow();
        let tab_id = b.tabs().active();
        let Some(page) = b.page(tab_id) else {
            drop(b);
            if let Some(fb) = self.ui.card.find_bar() {
                fb.set_matches(0, 0);
            }
            return;
        };
        self.find_tab.set(Some(tab_id));
        let weak = self.me.clone();
        page.evaluate_isolated(
            &find_in_page::find(query),
            Box::new(move |res| {
                let Some(state) = weak.upgrade() else { return };
                if state.find_gen.get() != generation || state.browser.borrow().tabs().active() != tab_id {
                    return;
                }
                let parsed = parse_find_result(res);
                if let Some(fb) = state.ui.card.find_bar() {
                    fb.set_matches(parsed.current, parsed.total);
                }
            }),
        );
    }

    pub fn find_step(&self, forward: bool) {
        if self.active_tab_is_blank() {
            return;
        }
        let Some(find_bar) = self.ui.card.find_bar() else { return };
        let query = find_bar.query();
        if query.is_empty() {
            if !find_bar.is_visible() {
                find_bar.show(&self.ui.window);
            }
            return;
        }
        if !find_bar.is_visible() {
            find_bar.show(&self.ui.window);
            self.run_find_query(&query);
            return;
        }
        let generation = self.find_gen.get().wrapping_add(1);
        self.find_gen.set(generation);
        let b = self.browser.borrow();
        let tab_id = b.tabs().active();
        let Some(page) = b.page(tab_id) else { return };
        self.find_tab.set(Some(tab_id));
        let weak = self.me.clone();
        page.evaluate_isolated(
            &find_in_page::step(forward),
            Box::new(move |res| {
                let Some(state) = weak.upgrade() else { return };
                if state.find_gen.get() != generation || state.browser.borrow().tabs().active() != tab_id {
                    return;
                }
                let parsed = parse_find_result(res);
                if let Some(fb) = state.ui.card.find_bar() {
                    fb.set_matches(parsed.current, parsed.total);
                }
            }),
        );
    }

    pub fn close_find_bar(&self) {
        self.find_gen.set(self.find_gen.get().wrapping_add(1));
        if let Some(fb) = self.ui.card.find_bar() {
            fb.hide();
        }
        let target = self.find_tab.take().unwrap_or_else(|| self.browser.borrow().tabs().active());
        if let Some(page) = self.browser.borrow().page(target) {
            page.evaluate_isolated(&find_in_page::clear(), Box::new(|_| {}));
        }
        if let Some(view) = self.ui.shown_view() {
            self.ui.window.makeFirstResponder(Some(&view));
        }
    }

    pub fn reset_find_bar(&self) {
        let had_tab = self.find_tab.take();
        let had_ui = self.ui.card.find_bar().is_some_and(|fb| fb.is_visible() || !fb.query().is_empty());
        if had_tab.is_none() && !had_ui {
            return;
        }
        self.find_gen.set(self.find_gen.get().wrapping_add(1));
        if let Some(prev_id) = had_tab
            && let Some(page) = self.browser.borrow().page(prev_id)
        {
            page.evaluate_isolated(&find_in_page::clear(), Box::new(|_| {}));
        }
        if let Some(fb) = self.ui.card.find_bar() {
            fb.reset();
        }
    }

    pub fn go_back(&self) {
        self.browser.borrow_mut().go_back();
        self.refresh();
    }

    pub fn go_forward(&self) {
        self.browser.borrow_mut().go_forward();
        self.refresh();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn is_zoom_notice_matches_only_zoom_percentage_notices() {
        assert!(is_zoom_notice("Zoom: 100%"));
        assert!(is_zoom_notice("Zoom: 125%"));
        assert!(is_zoom_notice("Zoom: 67%"));
        assert!(!is_zoom_notice("Zoom: %"));
        assert!(!is_zoom_notice("Zoom: 100"));
        assert!(!is_zoom_notice("Website data cleared for Personal"));
        assert!(!is_zoom_notice("Link copied"));
    }

    #[test]
    fn format_window_title_handles_private_and_claude_modes() {
        assert_eq!(format_window_title("", false, false), "Nesaia");
        assert_eq!(format_window_title("Example", false, false), "Example");
        assert_eq!(format_window_title("Example", false, true), "Example — Claude can interact");
        assert_eq!(format_window_title("", true, false), "Private — Nesaia");
        assert_eq!(format_window_title("Example", true, false), "Example — Private");
        assert_eq!(format_window_title("Example", true, true), "Example — Private — Claude can interact");
    }

    #[test]
    fn parse_find_result_handles_valid_and_invalid_replies() {
        assert_eq!(
            parse_find_result(Ok(r#"{"total":12,"current":3}"#.to_string())),
            FindResult { total: 12, current: 3 }
        );
        assert_eq!(parse_find_result(Ok("not-json".to_string())), FindResult::default());
        assert_eq!(parse_find_result(Err("boom".to_string())), FindResult::default());
    }

    #[test]
    fn cascade_origin_offsets_and_clamps_within_visible_screen() {
        let visible = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(1440.0, 900.0));
        let size = NSSize::new(1280.0, 800.0);
        let shifted = cascade_origin(NSPoint::new(80.0, 60.0), size, Some(visible));
        assert_eq!(shifted, NSPoint::new(106.0, 34.0));

        // Terlalu dekat tepi kanan/bawah: dijepit agar tetap di dalam layar.
        let clamped = cascade_origin(NSPoint::new(200.0, 10.0), size, Some(visible));
        assert_eq!(clamped, NSPoint::new(160.0, 0.0));
    }
}
