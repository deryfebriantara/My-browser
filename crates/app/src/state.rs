//! Keadaan aplikasi: `Browser` plus view-nya. Aksi UI dan event mesin masuk
//! lewat sini, lalu `refresh()` menggambar ulang dari `take_changes()`.
//!
//! Aturan: borrow `browser` tidak boleh ditahan saat memanggil AppKit, karena
//! AppKit bisa memanggil balik handler aksi secara sinkron.

use crate::actions::ActionTarget;
use crate::address_bar::AddressBar;
use crate::chat::Chat;
use crate::devtools::DevTools;
use crate::dialogs;
use crate::favicons::Favicons;
use crate::history_window::HistoryWindow;
use crate::mcp_access::McpAccess;
use crate::password_manager::PasswordManager;
use crate::passwords::Passwords;
use crate::persistence::{self, Loaded};
use crate::window::Ui;
use block2::RcBlock;
use browser_core::browser::{Browser, SinkFactory, UiChange};
use browser_core::engine::Engine;
use browser_core::engine::{Emulation, Page};
use browser_core::page_scripts::ELEMENT_PICKER;
use browser_core::settings::DevToolsDock;
use browser_core::sleep::Pressure;
use browser_core::spaces_file::SpaceMeta;
use browser_core::suggest::Suggestion;
use browser_core::tabs::TabId;
use engine_webkit::WebKitEngine;
use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_foundation::NSRunLoop;
use objc2_foundation::{NSBundle, NSString};
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

/// Jeda paling pendek antara dua penyimpanan riwayat saat browsing.
const HISTORY_SAVE_INTERVAL: Duration = Duration::from_secs(120);

pub struct AppState {
    mtm: MainThreadMarker,
    me: Weak<AppState>,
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
    /// Pelengkapan dan dropdown saran address bar.
    pub address: AddressBar,
    /// Jendela Riwayat (⌘Y).
    pub history_window: HistoryWindow,
    /// Terakhir kali riwayat disimpan.
    last_history_save: Cell<Instant>,
    /// Lebar sidebar saat pegangan ubah lebar mulai diseret.
    resize_from: Cell<Option<f64>>,
    /// Ukuran panel DevTools saat pegangan ubah ukuran mulai diseret.
    devtools_resize_from: Cell<Option<f64>>,
    /// Overlay dibuka untuk mengetik alamat: bertahan sampai pengeditan selesai.
    overlay_for_address: Cell<bool>,
    /// Monitor klik lokal selama bar alamat lebar tampil.
    editor_monitor: RefCell<Option<Retained<AnyObject>>>,
    /// `spaces.json` dari versi lebih baru (versi formatnya): status tab
    /// tidak disimpan supaya berkas itu tidak tertimpa.
    newer_spaces: Option<u32>,
    /// Id Space dan id tema yang terakhir diterapkan ke UI (untuk animasi & VoiceOver).
    last_space_id: Cell<u64>,
    last_theme_id: Cell<&'static str>,
    /// Favicon untuk sidebar (cache di `<data>/favicons`).
    pub favicons: Favicons,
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
            let ui = Ui::build(mtm, target, theme, settings.sidebar_width, settings.sidebar_visible);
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
                address: AddressBar::default(),
                history_window: HistoryWindow::default(),
                newer_spaces,
                last_space_id: Cell::new(initial_space_id),
                last_theme_id: Cell::new(theme.id),
                resize_from: Cell::new(None),
                devtools_resize_from: Cell::new(None),
                overlay_for_address: Cell::new(false),
                editor_monitor: RefCell::new(None),
                favicons: Favicons::new(persistence::data_dir().join("favicons")),
            }
        });
        state.ui.sidebar.install_drops(Rc::downgrade(&state));
        state.install_window_hooks();
        // Ikon situs yang tidak lagi ada di tab atau riwayat (mis. riwayat
        // dimatikan, atau sudah kedaluwarsa) tidak disimpan sebagai jejak.
        state.favicons.forget_unused(&state);
        if spaces_upgraded {
            state.save_spaces_if_allowed();
        }
        if state.newer_spaces.is_some() {
            state.ui.show_notice("Tabs won't be saved: spaces.json was written by a newer version of my-browser.");
        }
        state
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
            self.address.end();
            let (view, viewport) = {
                let b = self.browser.borrow();
                (b.active_view(), b.active_viewport())
            };
            self.ui.show_content(view, viewport);
            let space = self.browser.borrow().space().name.clone();
            self.ui.card.show_empty(nav.blank.then_some(space.as_str()));
            // Berpindah tab mengakhiri pengeditan address bar (juga fokus
            // otomatis saat jendela aktif), supaya field menampilkan alamat
            // tab yang baru.
            if !nav.blank && self.ui.sidebar.is_editing() {
                self.end_address_editing();
            }
            if nav.blank {
                self.ui.sidebar.address.setStringValue(&NSString::new());
                self.focus_address();
            }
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
        if has(UiChange::Settings) {
            let settings = self.browser.borrow().settings().clone();
            persistence::save_settings(&settings);
        }
        if has(UiChange::History) && !has(UiChange::Space) {
            self.history_window.changed(self);
        }
        for change in changes {
            match change {
                UiChange::Notice(message) => self.ui.show_notice(&message),
                UiChange::Loaded(id) => {
                    if let Some(me) = self.me.upgrade() {
                        self.favicons.page_loaded(&me, id);
                    }
                }
                _ => {}
            }
        }
    }

    /// Judul window mengikuti tab aktif, ditambah penanda selama Claude boleh
    /// berinteraksi.
    fn update_window_title(&self, tab_title: &str) {
        let mut title = if tab_title.is_empty() { "my-browser".to_string() } else { tab_title.to_string() };
        if self.claude_interact.get() {
            title.push_str(" — Claude can interact");
        }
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
    }

    /// Apakah berkas riwayat Space ini aman ditulis/dihapus (bukan Space sintetis
    /// saat `spaces.json` berasal dari versi yang lebih baru).
    pub fn can_persist_history(&self, space: &SpaceMeta) -> bool {
        persistence::can_persist_history(space, self.newer_spaces)
    }

    /// Menyimpan `spaces.json` sekarang bila bukan berkas versi lebih baru.
    pub fn save_spaces_if_allowed(&self) {
        if self.newer_spaces.is_none() {
            let spaces = self.browser.borrow().spaces_file();
            persistence::save_spaces(&spaces);
        }
    }

    /// Menyimpan riwayat Space aktif sekarang (setelah dihapus pengguna).
    pub fn save_history_now(&self) {
        let (meta, bytes) = self.browser.borrow_mut().active_history_bytes();
        if self.can_persist_history(&meta) {
            persistence::save_history_for(&meta, &bytes);
        }
        self.last_history_save.set(Instant::now());
    }

    /// Menyimpan riwayat Space tertentu sekarang (mis. selesai Clear History).
    pub fn save_history_for_space_now(&self, space_id: u64) {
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
        // Tab kosong saat aplikasi dibuka memfokuskan address bar; setelah
        // URL dibuka, field itu harus menampilkan alamat halaman lagi.
        if !urls.is_empty() && !self.nav_info().blank {
            self.end_address_editing();
        }
        self.refresh();
    }

    pub fn new_tab(&self) {
        self.browser.borrow_mut().new_tab(Instant::now());
        self.refresh();
        // ⌘T di tab yang masih kosong memakai tab itu lagi: cukup fokus ke address bar.
        let blank = {
            let b = self.browser.borrow();
            b.tabs().get(b.tabs().active()).is_some_and(|t| t.is_blank())
        };
        if blank {
            self.focus_address();
        }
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
        if !inside || self.ui.sidebar_mode() != crate::layout::SidebarMode::Hidden {
            return;
        }
        let me = self.me.clone();
        let show = RcBlock::new(move |_timer: std::ptr::NonNull<objc2_foundation::NSTimer>| {
            if let Some(s) = me.upgrade()
                && s.ui.edge_hovered()
            {
                s.ui.show_overlay();
                s.layout_sidebar();
            }
        });
        let _ = unsafe { objc2_foundation::NSTimer::scheduledTimerWithTimeInterval_repeats_block(0.15, false, &show) };
    }

    /// Kursor keluar dari sidebar yang melayang: sidebar kembali tersembunyi.
    pub fn sidebar_hover(&self, inside: bool) {
        // Selama mengetik alamat (atau dropdown saran terbuka, yang menjorok
        // keluar dari overlay) overlay tetap terbuka.
        if inside || self.overlay_for_address.get() || self.ui.sidebar.is_editing() || self.address.popup_visible() {
            return;
        }
        if self.ui.sidebar_mode() == crate::layout::SidebarMode::Overlay {
            self.ui.hide_overlay();
        }
    }

    /// Menampilkan bar alamat lebar dan memasang monitor klik: klik di jendela
    /// utama di luar bar (tombol, sidebar, halaman) mengakhiri pengeditan
    /// sebelum klik itu diproses.
    pub fn show_address_editor(&self) {
        self.ui.show_editor(true);
        if self.editor_monitor.borrow().is_some() {
            return;
        }
        let me = self.me.clone();
        let handler =
            RcBlock::new(move |event: std::ptr::NonNull<objc2_app_kit::NSEvent>| -> *mut objc2_app_kit::NSEvent {
                if let Some(s) = me.upgrade() {
                    // SAFETY: AppKit memberi event yang berlaku selama handler berjalan.
                    s.editor_click(unsafe { event.as_ref() });
                }
                event.as_ptr()
            });
        // SAFETY: monitor lokal berjalan di main thread; handler mengembalikan event apa adanya.
        let monitor = unsafe {
            objc2_app_kit::NSEvent::addLocalMonitorForEventsMatchingMask_handler(
                objc2_app_kit::NSEventMask::LeftMouseDown,
                &handler,
            )
        };
        *self.editor_monitor.borrow_mut() = monitor;
    }

    /// Menyembunyikan bar alamat lebar, melepas monitor klik, dan
    /// mengembalikan isi field ke alamat tab (teks yang ditinggalkan dibuang).
    fn hide_address_editor(&self) {
        self.ui.show_editor(false);
        if let Some(monitor) = self.editor_monitor.borrow_mut().take() {
            // SAFETY: objek dari addLocalMonitorForEventsMatchingMask_handler.
            unsafe { objc2_app_kit::NSEvent::removeMonitor(&monitor) };
        }
        if !self.ui.sidebar.is_editing() {
            let url = self.nav_info().url;
            self.ui.sidebar.address.setStringValue(&NSString::from_str(&url));
        }
    }

    fn editor_click(&self, event: &objc2_app_kit::NSEvent) {
        let in_main = event
            .window(self.mtm)
            .is_some_and(|w| std::ptr::eq(Retained::as_ptr(&w), Retained::as_ptr(&self.ui.window)));
        if !in_main || !self.ui.sidebar.is_editing() {
            return;
        }
        let point = event.locationInWindow();
        if objc2_foundation::NSPointInRect(point, self.ui.sidebar.editor_box().frame()) {
            return;
        }
        self.end_address_editing();
    }

    /// Mengakhiri pengeditan address bar tanpa menyimpan teksnya. abortEditing
    /// tidak mengirim controlTextDidEndEditing, jadi penutupan overlay
    /// diperiksa di sini juga.
    fn end_address_editing(&self) {
        self.ui.sidebar.address.abortEditing();
        self.hide_address_editor();
        self.address_editing_ended();
    }

    /// Pengeditan address bar selesai: overlay ditutup kalau kursor tidak di
    /// atasnya. Diperiksa di putaran run loop berikutnya, karena memfokuskan
    /// field juga mengakhiri sesi edit sebelumnya sesaat sebelum memulai yang baru.
    pub fn address_editing_ended(&self) {
        let me = self.me.clone();
        let check = RcBlock::new(move || {
            let Some(s) = me.upgrade() else { return };
            if s.ui.sidebar.is_editing() {
                return;
            }
            s.hide_address_editor();
            s.overlay_for_address.set(false);
            if s.ui.sidebar_mode() == crate::layout::SidebarMode::Overlay && !s.ui.pointer_in_sidebar() {
                s.ui.hide_overlay();
            }
        });
        // SAFETY: dijadwalkan dari main thread ke run loop main thread.
        unsafe { NSRunLoop::mainRunLoop().performBlock(&check) };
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

    pub fn focus_address(&self) {
        // Field di sidebar yang tersembunyi tidak terlihat: munculkan sebagai overlay dulu.
        if self.ui.sidebar_mode() == crate::layout::SidebarMode::Hidden {
            self.overlay_for_address.set(true);
            self.ui.show_overlay();
            self.layout_sidebar();
        }
        // Bar lebar tampil dulu, supaya pengeditan dimulai di field yang terlihat.
        self.show_address_editor();
        self.address.begin();
        self.ui.window.makeFirstResponder(Some(&self.ui.sidebar.address));
        unsafe { self.ui.sidebar.address.selectText(None) };
        self.ui.sidebar.style_editor();
    }

    pub fn revert_address(&self) {
        self.address.end();
        let url = self.nav_info().url;
        self.end_address_editing();
        self.ui.sidebar.address.setStringValue(&NSString::from_str(&url));
        self.focus_address();
    }

    /// Enter di address bar tanpa saran yang dipilih.
    pub fn navigate_from_address(&self) {
        self.address.end();
        // Selama diedit, teks terbaru ada di field editor.
        let text = match self.ui.sidebar.address.currentEditor() {
            Some(editor) => editor.string().to_string(),
            None => self.ui.sidebar.address.stringValue().to_string(),
        };
        let ok = self.browser.borrow_mut().navigate_from_address(&text, Instant::now());
        self.refresh();
        if ok && let Some(view) = self.ui.shown_view() {
            self.ui.window.makeFirstResponder(Some(&view));
        }
    }

    /// Membuka saran dari dropdown address bar.
    pub fn activate_suggestion(&self, suggestion: &Suggestion) {
        self.address.end();
        self.end_address_editing();
        self.browser.borrow_mut().open_suggestion(suggestion, Instant::now());
        self.refresh();
        if let Some(view) = self.ui.shown_view() {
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
        if self.newer_spaces.is_some() {
            self.ui.show_notice("Spaces can't be changed: spaces.json was written by a newer version of my-browser.");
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

    pub fn go_back(&self) {
        self.browser.borrow_mut().go_back();
        self.refresh();
    }

    pub fn go_forward(&self) {
        self.browser.borrow_mut().go_forward();
        self.refresh();
    }
}
