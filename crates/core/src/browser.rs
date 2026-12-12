//! Controller browser: menghubungkan Space, daftar tab, kebijakan tidur, dan mesin.
//! Tidak tahu apa pun tentang UI; UI membaca `take_changes()` setelah setiap
//! pemanggilan dan menggambar ulang.

use crate::blocking::{host_matches, normalize_host};
use crate::engine::{ColorScheme, Emulation, Engine, JsTag, Page, PageEvent};
use crate::history::{History, note_visit, visit_key};
use crate::omnibox::{Parsed, classify_input, parse_input};
use crate::settings::Settings;
use crate::sleep::{Pressure, TabSnapshot, tabs_to_sleep};
use crate::spaces_file::{SpaceMeta, SpacesFile, StoreRef, new_store_uuid};
use crate::suggest::TabCandidate;
pub use crate::tabs::ZOOM_STEPS;
use crate::tabs::{Closed, ClosedTab, PendingVisit, Tab, TabId, TabIdGen, TabKind, TabList, Url};
use crate::youtube::{VIDEO_TIME_JS, is_youtube_watch, with_resume_time};
use std::collections::HashMap;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const SCROLL_Y_JS: &str = "window.scrollY";

/// Crash kedua dalam jangka ini tidak dimuat ulang otomatis.
const CRASH_RELOAD_WINDOW: Duration = Duration::from_secs(10);
/// Batas stack tab yang baru ditutup secara global lintas Space.
const MAX_CLOSED_TABS: usize = 20;

pub type SinkFactory = Box<dyn Fn(TabId) -> Box<dyn Fn(PageEvent)>>;

fn download_notice(event: &PageEvent) -> Option<String> {
    match event {
        PageEvent::DownloadFinished(path) => {
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            Some(format!("Downloaded: {name}"))
        }
        PageEvent::DownloadFailed(message) => Some(format!("Download failed: {message}")),
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UiChange {
    /// Daftar tab, judul, atau status tidur berubah.
    Tabs,
    /// Tab aktif berganti; view konten perlu diganti.
    Active,
    /// Space aktif, daftar Space, nama, atau tema berubah.
    Space,
    /// Ukuran viewport emulasi tab aktif berubah; view konten perlu ditata ulang.
    Layout,
    /// URL, status loading, atau back/forward tab aktif berubah.
    Nav,
    /// Pengaturan berubah dan perlu disimpan.
    Settings,
    /// Riwayat Space aktif berubah (kunjungan baru, judul, atau dihapus).
    History,
    /// Halaman http(s) di tab ini selesai dimuat (mis. untuk mengambil favicon).
    Loaded(TabId),
    Notice(String),
}

/// Detik unix sekarang. Bukan `Instant`, yang berhenti saat Mac tidur.
fn unix_now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

pub(crate) struct SpaceState {
    pub(crate) meta: SpaceMeta,
    pub(crate) tabs: TabList,
    pub(crate) history: History,
}

struct GlobalClosedTab {
    space_id: u64,
    tab: ClosedTab,
}

pub struct Browser<E: Engine> {
    engine: E,
    pub(crate) spaces: Vec<SpaceState>,
    pub(crate) active_space: usize,
    next_space_id: u64,
    initialized_default_spaces: bool,
    tab_ids: TabIdGen,
    pages: HashMap<TabId, E::Page>,
    closed_tabs: Vec<GlobalClosedTab>,
    settings: Settings,
    sinks: SinkFactory,
    changes: Vec<UiChange>,
    dirty: bool,
    private: bool,
    /// Jam dinding untuk riwayat (detik unix); bisa diganti di test.
    pub(crate) clock: Box<dyn Fn() -> u64>,
}

impl<E: Engine> Browser<E> {
    /// Memulihkan semua Space dari `spaces` (semua tab tidur) lalu membangunkan
    /// hanya tab aktif di Space aktif. `history` dipasang ke Space ber-store
    /// `StoreRef::Default` (atau Space pertama bila tidak ada).
    pub fn new(
        engine: E,
        settings: Settings,
        spaces: &SpacesFile,
        history: History,
        sinks: SinkFactory,
        now: Instant,
    ) -> Self {
        let mut histories = HashMap::new();
        if let Some(target_id) =
            spaces.spaces.iter().find(|s| s.store == StoreRef::Default).or_else(|| spaces.spaces.first()).map(|s| s.id)
        {
            histories.insert(target_id, history);
        }
        Self::new_with_histories(engine, settings, spaces, histories, sinks, now)
    }

    /// Memulihkan semua Space beserta riwayat masing-masing (dipetakan menurut
    /// `space.id`). Space yang tidak ada di `histories` dimulai dengan riwayat kosong.
    pub fn new_with_histories(
        engine: E,
        settings: Settings,
        spaces: &SpacesFile,
        mut histories: HashMap<u64, History>,
        sinks: SinkFactory,
        now: Instant,
    ) -> Self {
        let loaded = if spaces.spaces.is_empty() { SpacesFile::personal_default() } else { spaces.clone() };
        let active_space = if loaded.active_space < loaded.spaces.len() { loaded.active_space } else { 0 };
        let tab_ids = TabIdGen::new();
        let mut space_states = Vec::with_capacity(loaded.spaces.len());
        let mut max_space_id = 0u64;
        for saved in &loaded.spaces {
            max_space_id = max_space_id.max(saved.id);
            let mut tabs = TabList::from_space_with_gen(saved, now, tab_ids.clone());
            // Tab dari sesi sudah tercatat saat dibuka dulu; memuatnya lagi
            // bukan kunjungan baru.
            let ids: Vec<TabId> = tabs.iter().map(|t| t.id).collect();
            for id in ids {
                if let Some(tab) = tabs.get_mut(id) {
                    tab.visit_key = tab.url.as_ref().and_then(visit_key);
                }
            }
            let history = histories.remove(&saved.id).unwrap_or_default();
            space_states.push(SpaceState { meta: saved.meta(), tabs, history });
        }
        engine.set_blocker_exceptions(&settings.blocker_exceptions);
        if !settings.http3_enabled {
            engine.forget_http3_hints();
        }
        let mut b = Self {
            engine,
            spaces: space_states,
            active_space,
            next_space_id: max_space_id + 1,
            initialized_default_spaces: loaded.initialized_default_spaces,
            tab_ids,
            pages: HashMap::new(),
            closed_tabs: Vec::new(),
            settings,
            sinks,
            changes: Vec::new(),
            dirty: false,
            private: false,
            clock: Box::new(unix_now),
        };
        let active = b.active_tab_id();
        b.wake(active);
        b.change(UiChange::Space);
        b.change(UiChange::Tabs);
        b.change(UiChange::Active);
        b
    }

    /// Membuka jendela privat baru: satu Space `"Private"` dengan tema `"private"`
    /// dan `StoreRef::Ephemeral`. Tidak pernah mencatat riwayat maupun menandai
    /// sesi/riwayat untuk disimpan ke disk.
    pub fn new_private(engine: E, settings: Settings, sink_factory: SinkFactory, now: Instant) -> Self {
        let tab_ids = TabIdGen::new();
        let meta = SpaceMeta { id: 1, name: "Private".into(), theme: "private".into(), store: StoreRef::Ephemeral };
        let tabs = TabList::new_with_gen(now, tab_ids.clone());
        engine.set_blocker_exceptions(&settings.blocker_exceptions);
        if !settings.http3_enabled {
            engine.forget_http3_hints();
        }
        let mut b = Self {
            engine,
            spaces: vec![SpaceState { meta, tabs, history: History::new() }],
            active_space: 0,
            next_space_id: 2,
            initialized_default_spaces: true,
            tab_ids,
            pages: HashMap::new(),
            closed_tabs: Vec::new(),
            settings,
            sinks: sink_factory,
            changes: Vec::new(),
            dirty: false,
            private: true,
            clock: Box::new(unix_now),
        };
        let active = b.active_tab_id();
        b.wake(active);
        b.change(UiChange::Space);
        b.change(UiChange::Tabs);
        b.change(UiChange::Active);
        b
    }

    /// `true` bila browser ini adalah jendela privat (tanpa riwayat & tanpa penyimpanan disk).
    pub fn is_private(&self) -> bool {
        self.private
    }

    fn mark_dirty(&mut self) {
        if !self.private {
            self.dirty = true;
        }
    }

    /// Daftar tab milik Space yang sedang aktif.
    pub fn tabs(&self) -> &TabList {
        &self.spaces[self.active_space].tabs
    }

    /// Tab aktif pada Space yang sedang aktif.
    fn active_tab_id(&self) -> TabId {
        self.spaces[self.active_space].tabs.active()
    }

    /// Mencari indeks Space pemilik tab `id`.
    pub(crate) fn space_of_tab(&self, id: TabId) -> Option<usize> {
        self.spaces.iter().position(|s| s.tabs.get(id).is_some())
    }

    /// Mencari tab dan metadata Space pemiliknya di seluruh Space.
    pub fn tab(&self, id: TabId) -> Option<(&SpaceMeta, &Tab)> {
        let idx = self.space_of_tab(id)?;
        let space = &self.spaces[idx];
        Some((&space.meta, space.tabs.get(id)?))
    }

    /// Semua tab di seluruh Space dalam urutan Space lalu urutan sidebar;
    /// `bool` ketiga menandakan apakah tab tersebut tab aktif global.
    pub fn all_tabs(&self) -> impl Iterator<Item = (&SpaceMeta, &Tab, bool)> {
        let active_space = self.active_space;
        self.spaces.iter().enumerate().flat_map(move |(idx, space)| {
            let active_id = space.tabs.active();
            space.tabs.iter().map(move |t| (&space.meta, t, idx == active_space && t.id == active_id))
        })
    }

    /// Semua tab tidak kosong lintas Space untuk command bar: tab di Space aktif
    /// lebih dulu, lalu Space lain sesuai urutan. Jika `exclude_active` bernilai
    /// `true`, tab yang sedang aktif di Space aktif dilewati.
    pub fn command_bar_tabs(&self, exclude_active: bool) -> Vec<TabCandidate<'_>> {
        let active_id = self.active_tab_id();
        let mut out = Vec::new();
        let active_space = &self.spaces[self.active_space];
        for tab in active_space.tabs.iter() {
            if exclude_active && tab.id == active_id {
                continue;
            }
            if let Some(url) = tab.url.as_ref() {
                out.push(TabCandidate {
                    id: tab.id,
                    title: &tab.title,
                    url,
                    space_name: &active_space.meta.name,
                    is_active_space: true,
                });
            }
        }
        for (idx, space) in self.spaces.iter().enumerate() {
            if idx == self.active_space {
                continue;
            }
            for tab in space.tabs.iter() {
                if let Some(url) = tab.url.as_ref() {
                    out.push(TabCandidate {
                        id: tab.id,
                        title: &tab.title,
                        url,
                        space_name: &space.meta.name,
                        is_active_space: false,
                    });
                }
            }
        }
        out
    }

    fn find_tab_mut(&mut self, id: TabId) -> Option<(usize, &mut Tab)> {
        for (idx, space) in self.spaces.iter_mut().enumerate() {
            if let Some(tab) = space.tabs.get_mut(id) {
                return Some((idx, tab));
            }
        }
        None
    }

    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    pub fn active_view(&self) -> Option<<E::Page as Page>::View> {
        self.pages.get(&self.active_tab_id()).map(Page::view)
    }

    /// Page milik tab yang sedang bangun (bisa di Space mana saja).
    pub fn page(&self, id: TabId) -> Option<&E::Page> {
        self.pages.get(&id)
    }

    /// Ukuran viewport emulasi tab aktif. None: seukuran area konten.
    pub fn active_viewport(&self) -> Option<(f64, f64)> {
        let active = self.active_tab_id();
        self.tabs().get(active).and_then(|t| t.emulation.viewport)
    }

    /// Mengganti emulasi perangkat tab. Page yang bangun langsung mengikuti;
    /// kalau user agent berganti, halaman dimuat ulang supaya situs ikut
    /// menyajikan versi HP atau desktop. true kalau halaman dimuat ulang.
    pub fn set_emulation(&mut self, id: TabId, emulation: Emulation) -> bool {
        let Some((_, tab)) = self.find_tab_mut(id) else { return false };
        let old = std::mem::replace(&mut tab.emulation, emulation);
        let mut reloaded = false;
        if let Some(page) = self.pages.get(&id) {
            if old.color_scheme != emulation.color_scheme {
                page.set_color_scheme(emulation.color_scheme);
            }
            if old.mobile != emulation.mobile {
                page.set_mobile_user_agent(emulation.mobile);
                page.reload();
                reloaded = true;
            }
        }
        if old.viewport != emulation.viewport && id == self.active_tab_id() {
            self.change(UiChange::Layout);
        }
        reloaded
    }

    /// Membuka tab baru berisi input (URL atau kata pencarian) di paling atas
    /// Today pada Space aktif. Tab latar langsung dimuat. None kalau input kosong.
    pub fn open_tab(&mut self, input: &str, activate: bool, now: Instant) -> Option<TabId> {
        self.open_tab_in_space(None, input, activate, now).ok().flatten()
    }

    /// Membuka tab baru di Space bernama `space` (atau Space aktif bila `None`/kosong).
    /// Mengembalikan `Err` bila nama Space tidak ditemukan; `Ok(None)` bila input kosong.
    pub fn open_tab_in_space(
        &mut self,
        space: Option<&str>,
        input: &str,
        activate: bool,
        now: Instant,
    ) -> Result<Option<TabId>, String> {
        let target_idx = match space.map(str::trim).filter(|s| !s.is_empty()) {
            None => self.active_space,
            Some(name) => self.find_space_by_name(name).ok_or_else(|| format!("Space \"{name}\" tidak ditemukan."))?,
        };
        let Some(url) = parse_input(input, &self.settings.search_template) else {
            return Ok(None);
        };
        let id = self.spaces[target_idx].tabs.open(Some(url), now, false);
        if activate {
            self.activate(id, now);
        } else {
            self.wake(id);
            self.tick(now, Pressure::Normal);
            if target_idx == self.active_space {
                self.change(UiChange::Tabs);
            }
        }
        self.mark_dirty();
        Ok(Some(id))
    }

    pub fn new_tab(&mut self, now: Instant) {
        let id = self.spaces[self.active_space].tabs.open(None, now, false);
        self.activate(id, now);
    }

    pub fn close_tab(&mut self, id: TabId, now: Instant) {
        let Some(space_idx) = self.space_of_tab(id) else { return };
        let in_active_space = space_idx == self.active_space;
        let was_active_tab = self.spaces[space_idx].tabs.active() == id;
        let space_id = self.spaces[space_idx].meta.id;
        self.pages.remove(&id);
        match self.spaces[space_idx].tabs.close(id, now) {
            None => return,
            // Slot kembali ke alamat simpanannya; membangunkannya lagi nanti
            // bukan kunjungan baru.
            Some(Closed::Unloaded) => {
                if let Some(tab) = self.spaces[space_idx].tabs.get_mut(id) {
                    tab.visit_key = tab.url.as_ref().and_then(visit_key);
                }
            }
            Some(Closed::Removed(_)) => {
                if let Some(closed) = self.spaces[space_idx].tabs.pop_last_closed() {
                    self.closed_tabs.push(GlobalClosedTab { space_id, tab: closed });
                    if self.closed_tabs.len() > MAX_CLOSED_TABS {
                        self.closed_tabs.remove(0);
                    }
                }
            }
        }
        if in_active_space {
            if was_active_tab {
                let next = self.active_tab_id();
                self.wake(next);
                self.change(UiChange::Active);
                self.change(UiChange::Nav);
            }
            self.change(UiChange::Tabs);
        }
        self.mark_dirty();
    }

    /// Memindahkan tab ke bagian sidebar `kind` di posisi `at`.
    pub fn place_tab(&mut self, id: TabId, kind: TabKind, at: usize) -> bool {
        let Some(space_idx) = self.space_of_tab(id) else { return false };
        if !self.spaces[space_idx].tabs.place(id, kind, at) {
            return false;
        }
        self.mark_dirty();
        if space_idx == self.active_space {
            self.change(UiChange::Tabs);
        }
        true
    }

    /// ⌘D: Today atau Favorite menjadi Pinned (paling bawah, alamat simpanan
    /// favorit tetap); Pinned kembali ke paling atas Today.
    pub fn toggle_pin(&mut self, id: TabId) -> bool {
        let Some(space_idx) = self.space_of_tab(id) else { return false };
        match self.spaces[space_idx].tabs.get(id).map(|t| t.kind) {
            Some(TabKind::Pinned) => self.place_tab(id, TabKind::Today, 0),
            Some(_) => {
                let end = self.spaces[space_idx].tabs.section(TabKind::Pinned).count();
                self.place_tab(id, TabKind::Pinned, end)
            }
            None => false,
        }
    }

    /// Favorite kembali ke paling atas Today; selain itu menjadi favorit terakhir.
    pub fn toggle_favorite(&mut self, id: TabId) -> bool {
        let Some(space_idx) = self.space_of_tab(id) else { return false };
        match self.spaces[space_idx].tabs.get(id).map(|t| t.kind) {
            Some(TabKind::Favorite) => self.place_tab(id, TabKind::Today, 0),
            Some(_) => {
                let end = self.spaces[space_idx].tabs.section(TabKind::Favorite).count();
                self.place_tab(id, TabKind::Favorite, end)
            }
            None => false,
        }
    }

    /// "Set Current Page as Pinned URL".
    pub fn set_pinned_url(&mut self, id: TabId) -> bool {
        let Some(space_idx) = self.space_of_tab(id) else { return false };
        if !self.spaces[space_idx].tabs.set_saved_to_current(id) {
            return false;
        }
        self.mark_dirty();
        if space_idx == self.active_space {
            self.change(UiChange::Tabs);
        }
        true
    }

    /// ⇧⌘T: membuka lagi tab Today yang terakhir ditutup di Space asalnya
    /// (berpindah ke Space itu bila perlu), sehingga login antar-Space tidak
    /// pernah tercampur.
    pub fn reopen_closed_tab(&mut self, now: Instant) -> Option<TabId> {
        while let Some(entry) = self.closed_tabs.pop() {
            let Some(space_idx) = self.spaces.iter().position(|s| s.meta.id == entry.space_id) else {
                continue;
            };
            let id = self.spaces[space_idx].tabs.insert_reopened(entry.tab, now);
            if let Some(tab) = self.spaces[space_idx].tabs.get_mut(id) {
                tab.visit_key = tab.url.as_ref().and_then(visit_key);
            }
            self.activate(id, now);
            return Some(id);
        }
        None
    }

    /// Mengaktifkan tab `id`. Jika tab berada di Space lain, berpindah ke Space
    /// tersebut secara otomatis.
    pub fn activate(&mut self, id: TabId, now: Instant) {
        let Some(target_space) = self.space_of_tab(id) else { return };
        if target_space == self.active_space {
            let prev = self.spaces[self.active_space].tabs.active();
            self.spaces[self.active_space].tabs.activate(id, now);
            self.after_switch(prev, now);
        } else {
            self.record_leaving_active_tab(now);
            self.active_space = target_space;
            self.spaces[target_space].tabs.activate(id, now);
            if let Some(tab) = self.spaces[target_space].tabs.get_mut(id) {
                tab.last_viewed = now;
                tab.sleep_pending = false;
                tab.sleep_forced = false;
                tab.activity_clear = false;
            }
            self.wake(id);
            self.tick(now, Pressure::Normal);
            self.mark_dirty();
            self.change(UiChange::Space);
            self.change(UiChange::Tabs);
            self.change(UiChange::Active);
            self.change(UiChange::Nav);
            self.change(UiChange::History);
        }
    }

    /// Mengaktifkan tab `id` lintas Space (berpindah ke Space pemilik tab dan
    /// membangunkannya bila sedang tidur). `false` kalau `id` tidak ditemukan.
    pub fn activate_tab_across_spaces(&mut self, id: TabId, now: Instant) -> bool {
        if self.space_of_tab(id).is_none() {
            return false;
        }
        self.activate(id, now);
        true
    }

    pub fn activate_index(&mut self, index: usize, now: Instant) {
        let prev = self.active_tab_id();
        self.spaces[self.active_space].tabs.activate_index(index, now);
        self.after_switch(prev, now);
    }

    pub fn activate_next(&mut self, now: Instant) {
        let prev = self.active_tab_id();
        self.spaces[self.active_space].tabs.activate_next(now);
        self.after_switch(prev, now);
    }

    pub fn activate_previous(&mut self, now: Instant) {
        let prev = self.active_tab_id();
        self.spaces[self.active_space].tabs.activate_previous(now);
        self.after_switch(prev, now);
    }

    // ---- Operasi Space ----

    /// Metadata Space yang sedang aktif.
    pub fn space(&self) -> &SpaceMeta {
        &self.spaces[self.active_space].meta
    }

    /// Daftar metadata semua Space sesuai urutan.
    pub fn spaces(&self) -> Vec<&SpaceMeta> {
        self.spaces.iter().map(|s| &s.meta).collect()
    }

    /// Indeks Space yang sedang aktif.
    pub fn active_space_index(&self) -> usize {
        self.active_space
    }

    /// Metadata Space menurut `id`.
    pub fn space_by_id(&self, id: u64) -> Option<&SpaceMeta> {
        self.spaces.iter().find(|s| s.meta.id == id).map(|s| &s.meta)
    }

    /// Mencari indeks Space menurut nama (cocok persis dulu, lalu tanpa beda huruf besar/kecil).
    pub fn find_space_by_name(&self, name: &str) -> Option<usize> {
        let name = name.trim();
        self.spaces
            .iter()
            .position(|s| s.meta.name == name)
            .or_else(|| self.spaces.iter().position(|s| s.meta.name.eq_ignore_ascii_case(name)))
    }

    /// Berpindah ke Space pada indeks `index`.
    pub fn switch_space(&mut self, index: usize, now: Instant) -> bool {
        if index >= self.spaces.len() || index == self.active_space {
            return false;
        }
        self.record_leaving_active_tab(now);
        self.active_space = index;
        let active = self.spaces[index].tabs.active();
        if let Some(tab) = self.spaces[index].tabs.get_mut(active) {
            tab.last_viewed = now;
            tab.sleep_pending = false;
            tab.sleep_forced = false;
            tab.activity_clear = false;
        }
        self.wake(active);
        self.tick(now, Pressure::Normal);
        self.mark_dirty();
        self.change(UiChange::Space);
        self.change(UiChange::Tabs);
        self.change(UiChange::Active);
        self.change(UiChange::Nav);
        self.change(UiChange::History);
        true
    }

    /// Berpindah ke Space berdasarkan `id`.
    pub fn switch_space_by_id(&mut self, id: u64, now: Instant) -> bool {
        let Some(index) = self.spaces.iter().position(|s| s.meta.id == id) else {
            return false;
        };
        self.switch_space(index, now)
    }

    /// ⌘⌥→: berpindah ke Space berikutnya (melingkar).
    pub fn next_space(&mut self, now: Instant) -> bool {
        if self.spaces.len() <= 1 {
            return false;
        }
        self.switch_space((self.active_space + 1) % self.spaces.len(), now)
    }

    /// ⌘⌥←: berpindah ke Space sebelumnya (melingkar).
    pub fn prev_space(&mut self, now: Instant) -> bool {
        if self.spaces.len() <= 1 {
            return false;
        }
        self.switch_space((self.active_space + self.spaces.len() - 1) % self.spaces.len(), now)
    }

    /// Membuat Space baru dengan website data store teridentifikasi (UUID baru).
    /// Mengembalikan `None` kalau nama kosong.
    pub fn create_space(&mut self, name: &str, theme: &str, now: Instant) -> Option<u64> {
        if self.private {
            return None;
        }
        let name = name.trim();
        if name.is_empty() {
            return None;
        }
        let id = self.next_space_id;
        self.next_space_id += 1;
        let theme_id = crate::theme::theme(theme).id.to_string();
        let meta =
            SpaceMeta { id, name: name.to_string(), theme: theme_id, store: StoreRef::Identified(new_store_uuid()) };
        let tabs = TabList::new_with_gen(now, self.tab_ids.clone());
        self.spaces.push(SpaceState { meta, tabs, history: History::new() });
        self.mark_dirty();
        self.change(UiChange::Space);
        Some(id)
    }

    /// Memulihkan store teridentifikasi dari WebKit yang tidak dirujuk oleh Space
    /// mana pun (mis. dipanggil asinkron setelah `spaces.json` rusak), masing-masing
    /// sebagai Space kosong `"Recovered Space n"`. Mengembalikan jumlah Space yang ditambahkan.
    pub fn recover_orphaned_stores(&mut self, store_uuids: &[String], now: Instant) -> usize {
        if self.private {
            return 0;
        }
        let mut recovered = 0usize;
        for raw in store_uuids {
            let uuid = raw.trim();
            if !crate::spaces_file::is_valid_uuid(uuid) {
                continue;
            }
            let attached = self.spaces.iter().any(|s| match &s.meta.store {
                StoreRef::Identified(existing) => existing.eq_ignore_ascii_case(uuid),
                StoreRef::Default | StoreRef::Ephemeral => false,
            });
            if attached {
                continue;
            }
            recovered += 1;
            let id = self.next_space_id;
            self.next_space_id += 1;
            let meta = SpaceMeta {
                id,
                name: format!("Recovered Space {recovered}"),
                theme: "obsidian".into(),
                store: StoreRef::Identified(uuid.to_ascii_lowercase()),
            };
            let tabs = TabList::new_with_gen(now, self.tab_ids.clone());
            self.spaces.push(SpaceState { meta, tabs, history: History::new() });
        }
        if recovered > 0 {
            self.mark_dirty();
            self.change(UiChange::Space);
        }
        recovered
    }

    /// Mengganti nama Space. `false` kalau Space tidak ada, nama kosong, atau tidak berubah.
    pub fn rename_space(&mut self, id: u64, name: &str) -> bool {
        if self.private {
            return false;
        }
        let name = name.trim();
        if name.is_empty() {
            return false;
        }
        let Some(space) = self.spaces.iter_mut().find(|s| s.meta.id == id) else {
            return false;
        };
        if space.meta.name == name {
            return false;
        }
        space.meta.name = name.to_string();
        self.mark_dirty();
        self.change(UiChange::Space);
        true
    }

    /// Mengganti tema Space. `false` kalau Space tidak ada atau tema tidak berubah.
    pub fn set_space_theme(&mut self, id: u64, theme: &str) -> bool {
        if self.private {
            return false;
        }
        let theme_id = crate::theme::theme(theme).id;
        let Some(space) = self.spaces.iter_mut().find(|s| s.meta.id == id) else {
            return false;
        };
        if space.meta.theme == theme_id {
            return false;
        }
        space.meta.theme = theme_id.to_string();
        self.mark_dirty();
        self.change(UiChange::Space);
        true
    }

    /// Menghapus Space beserta seluruh halaman dan website data store-nya.
    /// Menolak (`None`) kalau hanya tersisa satu Space.
    /// Mengembalikan `SpaceMeta` Space yang dihapus supaya aplikasi bisa menghapus
    /// berkas riwayatnya.
    pub fn delete_space(&mut self, id: u64, now: Instant) -> Option<SpaceMeta> {
        if self.spaces.len() <= 1 {
            return None;
        }
        let idx = self.spaces.iter().position(|s| s.meta.id == id)?;
        let removed = self.spaces.remove(idx);

        // Semua page Space yang dihapus dilepas SEBELUM store-nya dihapus/dibersihkan.
        for tab in removed.tabs.iter() {
            self.pages.remove(&tab.id);
        }
        self.closed_tabs.retain(|entry| entry.space_id != removed.meta.id);

        match &removed.meta.store {
            StoreRef::Identified(uuid) => self.engine.remove_store(uuid),
            StoreRef::Default => self.engine.clear_store(&StoreRef::Default),
            StoreRef::Ephemeral => self.engine.clear_store(&StoreRef::Ephemeral),
        }

        if idx < self.active_space {
            self.active_space -= 1;
        } else if idx == self.active_space {
            self.active_space = idx.min(self.spaces.len() - 1);
            let active = self.active_tab_id();
            if let Some(tab) = self.spaces[self.active_space].tabs.get_mut(active) {
                tab.last_viewed = now;
                tab.sleep_pending = false;
                tab.sleep_forced = false;
                tab.activity_clear = false;
            }
            self.wake(active);
            self.tick(now, Pressure::Normal);
            self.change(UiChange::Tabs);
            self.change(UiChange::Active);
            self.change(UiChange::Nav);
            self.change(UiChange::History);
        }
        self.mark_dirty();
        self.change(UiChange::Space);
        Some(removed.meta)
    }

    /// Memindahkan tab ke Space lain:
    /// - Tab Today dibuka ulang di store Space tujuan (paling atas Today) dan ditutup di Space asal.
    /// - Slot Favorite/Pinned dipindahkan utuh (mempertahankan `kind` dan `saved_url`) lalu dihapus dari Space asal.
    ///
    /// Mengembalikan `TabId` baru di Space tujuan, atau `None` bila gagal/tidak berubah.
    pub fn move_tab_to_space(&mut self, tab_id: TabId, target_space_id: u64, now: Instant) -> Option<TabId> {
        let src_idx = self.space_of_tab(tab_id)?;
        let dst_idx = self.spaces.iter().position(|s| s.meta.id == target_space_id)?;
        if src_idx == dst_idx {
            return None;
        }
        let (kind, url, title, saved_url, saved_title, was_awake) = {
            let tab = self.spaces[src_idx].tabs.get(tab_id)?;
            let url = tab.url.clone()?;
            (tab.kind, url, tab.title.clone(), tab.saved_url.clone(), tab.saved_title.clone(), tab.awake)
        };
        let src_was_active_space = src_idx == self.active_space;
        let src_was_active_tab = self.spaces[src_idx].tabs.active() == tab_id;
        let dst_was_active_space = dst_idx == self.active_space;
        let dst_prev_active = self.spaces[dst_idx].tabs.active();

        self.pages.remove(&tab_id);
        self.spaces[src_idx].tabs.remove_slot(tab_id, now)?;

        let new_id = self.spaces[dst_idx].tabs.insert_moved(kind, url, title, saved_url, saved_title, now);
        if let Some(tab) = self.spaces[dst_idx].tabs.get_mut(new_id) {
            tab.visit_key = tab.url.as_ref().and_then(visit_key);
        }
        let dst_active_is_blank = {
            let dst_tabs = &self.spaces[dst_idx].tabs;
            dst_tabs.get(dst_tabs.active()).is_some_and(Tab::is_blank)
        };
        if dst_active_is_blank || kind == TabKind::Today {
            self.spaces[dst_idx].tabs.activate(new_id, now);
        }
        let dst_active_changed = self.spaces[dst_idx].tabs.active() != dst_prev_active;

        if kind == TabKind::Today || was_awake || (dst_was_active_space && dst_active_changed) {
            self.wake(new_id);
        }

        if src_was_active_space && src_was_active_tab {
            let next = self.spaces[src_idx].tabs.active();
            self.wake(next);
            self.change(UiChange::Active);
            self.change(UiChange::Nav);
        }
        if dst_was_active_space && dst_active_changed {
            self.change(UiChange::Active);
            self.change(UiChange::Nav);
        }
        self.tick(now, Pressure::Normal);
        if src_was_active_space || dst_was_active_space {
            self.change(UiChange::Tabs);
        }
        self.mark_dirty();
        Some(new_id)
    }

    // ---- Navigasi ----

    /// Memuat input address bar di tab aktif. `false` kalau input kosong.
    pub fn navigate(&mut self, input: &str, now: Instant) -> bool {
        let id = self.active_tab_id();
        self.navigate_tab(id, input, now)
    }

    /// Memuat input address bar yang diketik pengguna di tab aktif. Alamat
    /// dihitung sebagai ketikan di riwayat (untuk melengkapi alamat), pencarian
    /// tidak. `false` kalau input kosong.
    pub fn navigate_from_address(&mut self, input: &str, now: Instant) -> bool {
        let Some(parsed) = classify_input(input, &self.settings.search_template) else { return false };
        let typed = matches!(parsed, Parsed::Url(_));
        let id = self.active_tab_id();
        self.navigate_url(id, parsed.into_url(), typed, now)
    }

    /// Membuka input yang diketik di command bar sebagai tab Today baru di Space
    /// aktif (dipakai mode NewTab dan ⌘Enter). Alamat dihitung sebagai ketikan.
    pub fn open_from_address_in_new_tab(&mut self, input: &str, now: Instant) -> Option<TabId> {
        let parsed = classify_input(input, &self.settings.search_template)?;
        let typed = matches!(parsed, Parsed::Url(_));
        Some(self.open_url_in_new_tab(parsed.into_url(), typed, now))
    }

    /// Membuka `url` pada tab Today baru di paling atas Space aktif dan langsung
    /// mengaktifkannya. `typed` menandai apakah kunjungan dicatat sebagai ketikan.
    pub fn open_url_in_new_tab(&mut self, url: Url, typed: bool, now: Instant) -> TabId {
        let id = self.spaces[self.active_space].tabs.open(Some(url), now, false);
        if let Some(tab) = self.spaces[self.active_space].tabs.get_mut(id) {
            tab.pending_visit = Some(PendingVisit { typed });
        }
        self.activate(id, now);
        self.mark_dirty();
        id
    }

    /// Memuat input di tab tertentu. `false` kalau input kosong atau tab tidak ada.
    pub fn navigate_tab(&mut self, id: TabId, input: &str, now: Instant) -> bool {
        let Some(url) = parse_input(input, &self.settings.search_template) else { return false };
        self.navigate_url(id, url, false, now)
    }

    /// Memuat `url` di tab `id`. Kunjungannya dicatat ke riwayat Space pemilik
    /// tab saat selesai dimuat, walaupun alamatnya sama dengan yang sedang terbuka.
    pub fn navigate_url(&mut self, id: TabId, url: Url, typed: bool, now: Instant) -> bool {
        self.forget_http3_hints_if_disabled();
        let Some(space_idx) = self.space_of_tab(id) else { return false };
        let Some(tab) = self.spaces[space_idx].tabs.get_mut(id) else { return false };
        tab.pending_visit = Some(PendingVisit { typed });
        tab.url = Some(url.clone());
        tab.scroll_y = 0.0;
        tab.restore_scroll = false;
        tab.video_time = None;
        match self.pages.get(&id) {
            Some(page) => {
                tab.loading = true;
                tab.progress = 0.0;
                page.load(&url);
            }
            None => {
                self.wake(id);
                self.tick(now, Pressure::Normal);
            }
        }
        self.mark_dirty();
        if space_idx == self.active_space {
            self.change(UiChange::Tabs);
            if id == self.active_tab_id() {
                self.change(UiChange::Nav);
            }
        }
        true
    }

    pub fn go_back(&mut self) {
        self.go_back_in(self.active_tab_id());
    }

    pub fn go_forward(&mut self) {
        self.go_forward_in(self.active_tab_id());
    }

    pub fn go_back_in(&mut self, id: TabId) {
        if let Some(page) = self.pages.get(&id) {
            page.go_back();
        }
    }

    pub fn go_forward_in(&mut self, id: TabId) {
        if let Some(page) = self.pages.get(&id) {
            page.go_forward();
        }
    }

    pub fn reload_in(&mut self, id: TabId) {
        if let Some(page) = self.pages.get(&id) {
            page.reload();
        }
    }

    pub fn reload_or_stop(&mut self) {
        let id = self.active_tab_id();
        let loading = self.tabs().get(id).is_some_and(|t| t.loading);
        match self.pages.get(&id) {
            Some(page) if loading => page.stop(),
            Some(page) => page.reload(),
            None => self.wake(id),
        }
    }

    /// ⇧⌘R: memuat ulang tab aktif tanpa memakai cache lokal, atau membangunkannya bila tidur.
    pub fn reload_ignoring_cache(&mut self) {
        let id = self.active_tab_id();
        self.reload_ignoring_cache_in(id);
    }

    /// Memuat ulang tab `id` tanpa memakai cache lokal, atau membangunkannya bila tidur.
    pub fn reload_ignoring_cache_in(&mut self, id: TabId) {
        match self.pages.get(&id) {
            Some(page) => page.reload_from_origin(),
            None => self.wake(id),
        }
    }

    /// Menghapus seluruh data situs (cookie, cache, storage) milik Space yang sedang aktif.
    pub fn clear_active_space_website_data(&mut self) {
        let store = self.spaces[self.active_space].meta.store.clone();
        let space_name = self.spaces[self.active_space].meta.name.clone();
        self.engine.clear_store(&store);
        self.change(UiChange::Notice(format!("Website data cleared for {space_name}")));
    }

    /// Faktor perbesaran halaman tab aktif (`1.0` = 100%).
    pub fn active_zoom(&self) -> f64 {
        let id = self.active_tab_id();
        self.tabs().get(id).map_or(1.0, |t| t.zoom)
    }

    /// ⌘+: memperbesar tab aktif satu langkah dalam `ZOOM_STEPS`.
    pub fn zoom_in(&mut self) -> f64 {
        let id = self.active_tab_id();
        self.zoom_in_tab(id).unwrap_or(1.0)
    }

    /// ⌘-: memperkecil tab aktif satu langkah dalam `ZOOM_STEPS`.
    pub fn zoom_out(&mut self) -> f64 {
        let id = self.active_tab_id();
        self.zoom_out_tab(id).unwrap_or(1.0)
    }

    /// ⌘0: mengembalikan perbesaran tab aktif ke `1.0` (100%).
    pub fn zoom_reset(&mut self) -> f64 {
        let id = self.active_tab_id();
        self.zoom_reset_tab(id).unwrap_or(1.0)
    }

    /// Mengatur faktor perbesaran tab `id` (dijepit ke `0.5..=3.0`).
    /// Mengembalikan faktor yang diterapkan, atau `None` bila tab tidak ditemukan
    /// atau `factor` bukan angka yang sah.
    pub fn set_zoom_in(&mut self, id: TabId, factor: f64) -> Option<f64> {
        if !factor.is_finite() {
            return None;
        }
        let min = ZOOM_STEPS[0];
        let max = *ZOOM_STEPS.last().expect("ZOOM_STEPS tidak kosong");
        let clamped = factor.clamp(min, max);
        let (_, tab) = self.find_tab_mut(id)?;
        tab.zoom = clamped;
        if let Some(page) = self.pages.get(&id) {
            page.set_zoom(clamped);
        }
        if id == self.active_tab_id() {
            let pct = (clamped * 100.0).round() as u32;
            self.change(UiChange::Notice(format!("Zoom: {pct}%")));
        }
        Some(clamped)
    }

    /// Memperbesar tab `id` satu langkah dalam `ZOOM_STEPS`.
    pub fn zoom_in_tab(&mut self, id: TabId) -> Option<f64> {
        let current = self.tab(id)?.1.zoom;
        let next = ZOOM_STEPS
            .iter()
            .copied()
            .find(|&step| step > current + 1e-6)
            .unwrap_or_else(|| *ZOOM_STEPS.last().expect("ZOOM_STEPS tidak kosong"));
        self.set_zoom_in(id, next)
    }

    /// Memperkecil tab `id` satu langkah dalam `ZOOM_STEPS`.
    pub fn zoom_out_tab(&mut self, id: TabId) -> Option<f64> {
        let current = self.tab(id)?.1.zoom;
        let prev = ZOOM_STEPS.iter().rev().copied().find(|&step| step < current - 1e-6).unwrap_or(ZOOM_STEPS[0]);
        self.set_zoom_in(id, prev)
    }

    /// Mengembalikan perbesaran tab `id` ke `1.0` (100%).
    pub fn zoom_reset_tab(&mut self, id: TabId) -> Option<f64> {
        self.set_zoom_in(id, 1.0)
    }

    // ---- Kebijakan tidur (global lintas Space) ----

    /// Menandai tab yang layak tidur di seluruh Space, lalu meminta status
    /// aktivitas terbaru. Tab benar-benar ditidurkan saat balasan `Activity`
    /// menyatakan aman.
    pub fn tick(&mut self, now: Instant, pressure: Pressure) {
        self.forget_http3_hints_if_disabled();
        let policy = self.settings.sleep_policy();
        let snapshots: Vec<TabSnapshot> = self
            .spaces
            .iter()
            .enumerate()
            .flat_map(|(idx, s)| s.tabs.snapshots_with_active(idx == self.active_space))
            .collect();
        for id in tabs_to_sleep(&snapshots, now, &policy, pressure) {
            if let Some((_, tab)) = self.find_tab_mut(id) {
                tab.sleep_pending = true;
                tab.sleep_forced |= pressure == Pressure::Critical;
            }
        }
        let active = self.active_tab_id();
        let background: Vec<TabId> = self
            .spaces
            .iter()
            .flat_map(|s| s.tabs.iter())
            .filter(|t| t.id != active && self.pages.contains_key(&t.id))
            .map(|t| t.id)
            .collect();
        for id in background {
            self.check_activity(id);
        }
    }

    /// Meminta tab latar yang sedang bangun untuk tidur. Tab tetap bangun
    /// kalau ternyata sedang memutar media atau ada teks yang belum dikirim.
    /// `false` kalau tab aktif atau sudah tidur.
    pub fn request_sleep(&mut self, id: TabId) -> bool {
        if id == self.active_tab_id() || !self.pages.contains_key(&id) {
            return false;
        }
        if let Some((_, tab)) = self.find_tab_mut(id) {
            tab.sleep_pending = true;
        }
        self.check_activity(id);
        true
    }

    /// Meminta status media dan teks yang belum dikirim (dan posisi video
    /// untuk YouTube) tab latar.
    fn check_activity(&mut self, id: TabId) {
        let Some(page) = self.pages.get(&id) else { return };
        let youtube = self.tab(id).is_some_and(|(_, t)| t.url.as_ref().is_some_and(is_youtube_watch));
        // Posisi video diminta lebih dulu; tab YouTube baru ditidurkan setelah
        // balasannya datang (lihat sleep_if_ready).
        if youtube {
            page.request_number(JsTag::VideoTime, VIDEO_TIME_JS);
        }
        page.request_activity();
        if let Some((_, tab)) = self.find_tab_mut(id) {
            tab.awaiting_video_time |= youtube;
        }
    }

    /// Menidurkan tab yang menunggu tidur kalau status aktivitas sudah aman
    /// dan posisi video (khusus YouTube) sudah diterima.
    fn sleep_if_ready(&mut self, id: TabId) {
        let active = self.active_tab_id();
        let ready = self
            .tab(id)
            .is_some_and(|(_, t)| t.id != active && t.sleep_pending && t.activity_clear && !t.awaiting_video_time);
        if ready {
            self.sleep(id);
        }
    }

    // ---- Event halaman ----

    /// Event dari page milik tab `id`. Event untuk tab yang sudah ditutup atau
    /// sedang tidur diabaikan. Semua efek samping (riwayat, `OpenInNewTab`)
    /// masuk ke Space pemilik tab `id`, bukan Space yang kebetulan sedang aktif.
    pub fn handle_event(&mut self, id: TabId, event: PageEvent, now: Instant) {
        if !self.pages.contains_key(&id) {
            return;
        }
        let Some(space_idx) = self.space_of_tab(id) else { return };
        let in_active_space = space_idx == self.active_space;
        let is_active = in_active_space && self.spaces[space_idx].tabs.active() == id;
        let record = !self.private && self.settings.history_enabled;
        let unix = (self.clock)();
        let mut history_changed = false;

        match event {
            PageEvent::UrlChanged(url) => {
                if let Some(tab) = self.spaces[space_idx].tabs.get_mut(id) {
                    tab.url = Some(url);
                }
                self.mark_dirty();
                if in_active_space {
                    self.change(UiChange::Tabs);
                }
                if is_active {
                    self.change(UiChange::Nav);
                }
            }
            PageEvent::SameDocumentNavigation(url) => {
                let space = &mut self.spaces[space_idx];
                if let Some(tab) = space.tabs.get_mut(id) {
                    tab.url = Some(url);
                    // pushState (mis. klik video di YouTube) tidak memicu
                    // LoadFinished, jadi dicatat di sini. #fragment saja tidak.
                    history_changed = record && note_visit(&mut space.history, tab, false, false, unix);
                }
                self.mark_dirty();
                if in_active_space {
                    self.change(UiChange::Tabs);
                }
                if is_active {
                    self.change(UiChange::Nav);
                }
            }
            PageEvent::TitleChanged(title) => {
                let space = &mut self.spaces[space_idx];
                if let Some(tab) = space.tabs.get_mut(id) {
                    tab.title = crate::engine::clean_page_title(&title);
                    // Judul hanya untuk entri halaman yang sedang tampil; selama
                    // halaman baru dimuat, URL tab sudah berganti, jadi entri
                    // sebelumnya tidak ikut berganti nama.
                    if record
                        && let Some(key) = tab.visit_key.as_deref()
                        && tab.url.as_ref().and_then(visit_key).as_deref() == Some(key)
                    {
                        history_changed = space.history.set_title(key, &tab.title);
                    }
                }
                self.mark_dirty();
                if in_active_space {
                    self.change(UiChange::Tabs);
                }
            }
            PageEvent::LoadingChanged(loading) => {
                let Some(tab) = self.spaces[space_idx].tabs.get_mut(id) else { return };
                let changed = tab.loading != loading;
                tab.loading = loading;
                if !loading || tab.progress >= 1.0 {
                    tab.progress = 0.0;
                }
                if changed && in_active_space {
                    self.change(UiChange::Tabs);
                }
                if is_active {
                    self.change(UiChange::Nav);
                }
            }
            PageEvent::ProgressChanged(progress) => {
                if progress.is_finite() {
                    if let Some(tab) = self.spaces[space_idx].tabs.get_mut(id) {
                        tab.progress = progress.clamp(0.0, 1.0);
                    }
                    if is_active {
                        self.change(UiChange::Nav);
                    }
                }
            }
            PageEvent::LoadFinished => {
                let mut scroll_script = None;
                let mut is_http = false;
                {
                    let space = &mut self.spaces[space_idx];
                    if let Some(tab) = space.tabs.get_mut(id) {
                        tab.committed_url = tab.url.clone();
                        tab.progress = 1.0;
                        tab.loads += 1;
                        let pending = tab.pending_visit.take();
                        if record {
                            let typed = pending.is_some_and(|p| p.typed);
                            history_changed = note_visit(&mut space.history, tab, typed, pending.is_some(), unix);
                        }
                        if tab.restore_scroll {
                            tab.restore_scroll = false;
                            scroll_script = Some(format!("window.scrollTo(0, {})", tab.scroll_y.round() as i64));
                        }
                        is_http = tab.url.as_ref().is_some_and(|u| matches!(u.scheme(), "http" | "https"));
                    }
                }
                if let Some(script) = scroll_script {
                    self.pages[&id].run_script(&script);
                }
                // Halaman web selesai dimuat: UI boleh mengambil favicon-nya.
                if is_http {
                    self.change(UiChange::Loaded(id));
                }
            }
            PageEvent::NavState { can_back, can_forward } => {
                if let Some(tab) = self.spaces[space_idx].tabs.get_mut(id) {
                    tab.can_back = can_back;
                    tab.can_forward = can_forward;
                }
                if is_active {
                    self.change(UiChange::Nav);
                }
            }
            PageEvent::OpenInNewTab(url) => {
                if !crate::engine::page_may_open(&url) {
                    return;
                }
                // Tab baru selalu masuk ke Space yang SAMA dengan halaman pembukanya,
                // supaya login tidak pernah bocor antar-Space.
                let new_id = self.spaces[space_idx].tabs.open(Some(url), now, false);
                if in_active_space {
                    self.activate(new_id, now);
                } else {
                    self.wake(new_id);
                    self.tick(now, Pressure::Normal);
                }
                self.mark_dirty();
            }
            PageEvent::Activity { media, draft } => {
                let mut should_check_sleep = false;
                if let Some(tab) = self.spaces[space_idx].tabs.get_mut(id) {
                    tab.media_active = media;
                    tab.draft = draft;
                    if tab.sleep_pending {
                        if media || is_active || (draft && !tab.sleep_forced) {
                            tab.sleep_pending = false;
                            tab.sleep_forced = false;
                            tab.activity_clear = false;
                        } else {
                            tab.activity_clear = true;
                            should_check_sleep = true;
                        }
                    }
                }
                if should_check_sleep {
                    self.sleep_if_ready(id);
                }
            }
            PageEvent::Number { tag, value } => {
                // Angka tidak terhingga/NaN tidak bisa disimpan di JSON sesi.
                let value = value.filter(|v| v.is_finite());
                match (tag, value) {
                    (JsTag::ScrollY, Some(y)) => {
                        if let Some(tab) = self.spaces[space_idx].tabs.get_mut(id) {
                            tab.scroll_y = y;
                        }
                        self.mark_dirty();
                    }
                    (JsTag::VideoTime, v) => {
                        if let Some(tab) = self.spaces[space_idx].tabs.get_mut(id) {
                            if v.is_some() {
                                tab.video_time = v;
                            }
                            tab.awaiting_video_time = false;
                        }
                        self.sleep_if_ready(id);
                    }
                    (JsTag::ScrollY, None) => {}
                }
            }
            PageEvent::ProcessCrashed => {
                let previous = self.spaces[space_idx].tabs.get_mut(id).and_then(|t| t.last_crash.replace(now));
                if !is_active {
                    self.sleep(id);
                } else if previous.is_some_and(|p| now.saturating_duration_since(p) < CRASH_RELOAD_WINDOW) {
                    self.change(UiChange::Notice("This page keeps crashing. Press ⌘R to reload.".into()));
                } else {
                    self.pages[&id].reload();
                }
            }
            PageEvent::DownloadStarted => {
                if let Some(tab) = self.spaces[space_idx].tabs.get_mut(id) {
                    tab.pending_visit = None;
                    tab.url = tab.committed_url.clone();
                    tab.loading = false;
                    tab.progress = 0.0;
                }
                self.mark_dirty();
                if in_active_space {
                    self.change(UiChange::Tabs);
                }
                if is_active {
                    self.change(UiChange::Nav);
                }
            }
            event @ (PageEvent::DownloadFinished(_) | PageEvent::DownloadFailed(_)) => {
                if let Some(message) = download_notice(&event) {
                    self.change(UiChange::Notice(message));
                }
            }
            PageEvent::LoadFailed(message) => {
                let was_loading = if let Some(tab) = self.spaces[space_idx].tabs.get_mut(id) {
                    let prev = tab.loading;
                    tab.loading = false;
                    tab.progress = 0.0;
                    tab.restore_scroll = false;
                    tab.pending_visit = None;
                    prev
                } else {
                    false
                };
                if was_loading && in_active_space {
                    self.change(UiChange::Tabs);
                }
                if is_active {
                    self.change(UiChange::Nav);
                    self.change(UiChange::Notice(format!("Couldn't load page: {message}")));
                }
            }
            // Ditangani aplikasi (pengelola password) sebelum sampai ke sini.
            PageEvent::CredentialSubmitted { .. } | PageEvent::InspectElementAt { .. } => {}
        }
        if history_changed && in_active_space {
            self.change(UiChange::History);
        }
    }

    fn active_host(&self) -> Option<String> {
        let tab = self.tabs().get(self.active_tab_id())?;
        tab.url.as_ref()?.host_str().map(normalize_host)
    }

    /// Apakah pemblokir dimatikan untuk host tab aktif (untuk centang menu).
    pub fn active_host_excepted(&self) -> bool {
        self.active_host().is_some_and(|h| host_matches(&h, &self.settings.blocker_exceptions))
    }

    /// Mengubah pengaturan; perubahannya disimpan oleh UI (`UiChange::Settings`).
    pub fn update_settings(&mut self, change: impl FnOnce(&mut Settings)) {
        change(&mut self.settings);
        self.change(UiChange::Settings);
    }

    /// Menyalakan/mematikan pengecualian pemblokir untuk host tab aktif, lalu
    /// memuat ulang tab itu. Mengembalikan status pengecualian yang baru, atau
    /// `None` kalau tab aktif tidak punya host.
    pub fn toggle_blocker_exception(&mut self) -> Option<bool> {
        let host = self.active_host()?;
        let list = &mut self.settings.blocker_exceptions;
        let excepted = if host_matches(&host, list) {
            // Hapus semua entri yang menaungi host ini (host sendiri atau domain induknya).
            list.retain(|e| !host_matches(&host, std::slice::from_ref(e)));
            false
        } else {
            list.push(host);
            true
        };
        self.engine.set_blocker_exceptions(&self.settings.blocker_exceptions);
        if let Some(page) = self.pages.get(&self.active_tab_id()) {
            page.reload();
        }
        self.change(UiChange::Settings);
        Some(excepted)
    }

    /// Event dari `Engine::set_global_sink`.
    pub fn handle_global_event(&mut self, event: PageEvent) {
        if let Some(message) = download_notice(&event) {
            self.change(UiChange::Notice(message));
        }
    }

    pub fn take_changes(&mut self) -> Vec<UiChange> {
        std::mem::take(&mut self.changes)
    }

    pub fn session_if_dirty(&mut self) -> Option<SpacesFile> {
        if self.private || !self.dirty {
            return None;
        }
        self.dirty = false;
        Some(self.spaces_file())
    }

    /// Status lengkap seluruh Space untuk `spaces.json`.
    pub fn spaces_file(&self) -> SpacesFile {
        SpacesFile {
            version: crate::spaces_file::SPACES_VERSION,
            active_space: self.active_space,
            spaces: self.spaces.iter().map(|s| s.tabs.to_space(&s.meta)).collect(),
            initialized_default_spaces: self.initialized_default_spaces,
        }
    }

    /// Berpindah ke preset tema berikutnya pada Space aktif dan menandai
    /// sesi kotor supaya tersimpan ke `spaces.json`.
    pub fn cycle_theme(&mut self) -> &'static crate::theme::Theme {
        if self.private {
            return &crate::theme::PRIVATE;
        }
        let presets = crate::theme::PRESETS;
        let current = presets.iter().position(|t| t.id == self.space().theme).unwrap_or(0);
        let next = &presets[(current + 1) % presets.len()];
        self.spaces[self.active_space].meta.theme = next.id.to_string();
        self.mark_dirty();
        self.change(UiChange::Space);
        next
    }

    /// HTTP/3 dimatikan (bawaan): petunjuk HTTP/3 dihapus sebelum koneksi baru
    /// sempat memakainya (saat dibuka, setiap tick, sebelum navigasi).
    fn forget_http3_hints_if_disabled(&self) {
        if !self.settings.http3_enabled {
            self.engine.forget_http3_hints();
        }
    }

    pub(crate) fn change(&mut self, change: UiChange) {
        if matches!(change, UiChange::Notice(_)) || !self.changes.contains(&change) {
            self.changes.push(change);
        }
    }

    /// Mencatat waktu terakhir dilihat dan meminta posisi gulir/video tab aktif
    /// sebelum berpindah ke Space lain.
    fn record_leaving_active_tab(&mut self, now: Instant) {
        let prev = self.active_tab_id();
        if let Some(tab) = self.spaces[self.active_space].tabs.get_mut(prev) {
            tab.last_viewed = now;
        }
        if let Some(page) = self.pages.get(&prev) {
            page.request_number(JsTag::ScrollY, SCROLL_Y_JS);
            if self.spaces[self.active_space]
                .tabs
                .get(prev)
                .is_some_and(|t| t.url.as_ref().is_some_and(is_youtube_watch))
            {
                page.request_number(JsTag::VideoTime, VIDEO_TIME_JS);
            }
        }
    }

    fn after_switch(&mut self, prev: TabId, now: Instant) {
        let now_active = self.active_tab_id();
        if now_active == prev {
            return;
        }
        if let Some(page) = self.pages.get(&prev) {
            page.request_number(JsTag::ScrollY, SCROLL_Y_JS);
            if self.tabs().get(prev).is_some_and(|t| t.url.as_ref().is_some_and(is_youtube_watch)) {
                page.request_number(JsTag::VideoTime, VIDEO_TIME_JS);
            }
        }
        self.wake(now_active);
        // Batas tab bangun ditegakkan langsung, bukan menunggu tick berikutnya.
        self.tick(now, Pressure::Normal);
        self.mark_dirty();
        self.change(UiChange::Active);
        self.change(UiChange::Tabs);
        self.change(UiChange::Nav);
    }

    /// Membuat page untuk tab tidur yang punya URL di store milik Space-nya, lalu memuatnya.
    fn wake(&mut self, id: TabId) {
        if self.pages.contains_key(&id) {
            return;
        }
        let Some(space_idx) = self.space_of_tab(id) else { return };
        let store = self.spaces[space_idx].meta.store.clone();
        let Some(tab) = self.spaces[space_idx].tabs.get(id) else { return };
        let (Some(url), emulation, zoom) = (tab.url.clone(), tab.emulation, tab.zoom) else { return };
        let page = self.engine.create_page(&store, (self.sinks)(id));
        // Jalankan setelah create_page supaya store teridentifikasi yang baru dibuka
        // sudah masuk ke cache mesin, tetapi sebelum load() memulai koneksi.
        self.forget_http3_hints_if_disabled();
        // Emulasi dipasang sebelum memuat, supaya request pertama sudah
        // memakai user agent yang benar.
        if emulation.mobile {
            page.set_mobile_user_agent(true);
        }
        if emulation.color_scheme != ColorScheme::System {
            page.set_color_scheme(emulation.color_scheme);
        }
        if (zoom - 1.0).abs() > f64::EPSILON {
            page.set_zoom(zoom);
        }
        page.load(&url);
        self.pages.insert(id, page);
        if let Some(tab) = self.spaces[space_idx].tabs.get_mut(id) {
            tab.awake = true;
            tab.loading = true;
            tab.progress = 0.0;
        }
        if space_idx == self.active_space {
            self.change(UiChange::Tabs);
            // View baru untuk tab aktif harus dipasang ke area konten.
            if id == self.active_tab_id() {
                self.change(UiChange::Active);
            }
        }
    }

    /// Melepas page tab. Halaman YouTube menyimpan posisi video ke URL.
    fn sleep(&mut self, id: TabId) {
        self.pages.remove(&id);
        let active_space = self.active_space;
        let mut in_active_space = false;
        if let Some((space_idx, tab)) = self.find_tab_mut(id) {
            in_active_space = space_idx == active_space;
            if let (Some(url), Some(t)) = (&tab.url, tab.video_time)
                && is_youtube_watch(url)
            {
                tab.url = Some(with_resume_time(url, t));
            }
            tab.awake = false;
            tab.sleep_pending = false;
            tab.sleep_forced = false;
            tab.activity_clear = false;
            tab.awaiting_video_time = false;
            tab.media_active = false;
            tab.draft = false;
            tab.loading = false;
            tab.progress = 0.0;
            tab.restore_scroll = tab.scroll_y > 0.0;
        }
        self.mark_dirty();
        if in_active_space {
            self.change(UiChange::Tabs);
        }
    }
}

mod history;
#[cfg(test)]
mod tests;
