//! Status Space dan tab di `spaces.json` (menggantikan `session.json`).

use crate::persist::{read_json, write_private};
use crate::session::SessionFile;
use crate::tabs::{TabIdGen, TabKind, TabList, Url};
use serde::{Deserialize, Serialize};
use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::io::{self, Read};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

pub const SPACES_VERSION: u32 = 1;

fn is_false(v: &bool) -> bool {
    !*v
}

/// Menghasilkan UUID v4 RFC 4122 huruf kecil (`xxxxxxxx-xxxx-4xxx-yxxx-xxxxxxxxxxxx`)
/// yang diterima `NSUUID::initWithUUIDString`.
pub fn new_store_uuid() -> String {
    let mut bytes = [0u8; 16];
    let filled = std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut bytes)).is_ok();
    if !filled {
        static COUNTER: AtomicU64 = AtomicU64::new(1);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let t = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos() as u64);
        let mut h1 = RandomState::new().build_hasher();
        h1.write_u64(t);
        h1.write_u64(n);
        let a = h1.finish();
        let mut h2 = RandomState::new().build_hasher();
        h2.write_u64(a);
        h2.write_u64(n.wrapping_mul(0x9e37_79b9_7f4a_7c15));
        let b = h2.finish();
        bytes[..8].copy_from_slice(&a.to_le_bytes());
        bytes[8..].copy_from_slice(&b.to_le_bytes());
    }
    // Versi 4 (random) dan varian RFC 4122.
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        bytes[0],
        bytes[1],
        bytes[2],
        bytes[3],
        bytes[4],
        bytes[5],
        bytes[6],
        bytes[7],
        bytes[8],
        bytes[9],
        bytes[10],
        bytes[11],
        bytes[12],
        bytes[13],
        bytes[14],
        bytes[15],
    )
}

/// Memeriksa format UUID standar 8-4-4-4-12 heksadesimal (huruf besar atau kecil).
pub fn is_valid_uuid(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() != 36 {
        return false;
    }
    for (i, &c) in b.iter().enumerate() {
        let hyphen = matches!(i, 8 | 13 | 18 | 23);
        if hyphen {
            if c != b'-' {
                return false;
            }
        } else if !c.is_ascii_hexdigit() {
            return false;
        }
    }
    true
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SpacesFile {
    pub version: u32,
    pub active_space: usize,
    pub spaces: Vec<SavedSpace>,
    /// Menandai bahwa Space bawaan tahap 2 (Personal + Work) sudah pernah disiapkan,
    /// supaya menghapus Work tidak memunculkannya lagi saat aplikasi dibuka ulang.
    /// Diabaikan oleh build tahap 1 (downgrade-safe).
    #[serde(default, skip_serializing_if = "is_false")]
    pub initialized_default_spaces: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SavedSpace {
    pub id: u64,
    pub name: String,
    pub theme: String,
    pub store: StoreRef,
    pub active_index: Option<usize>,
    pub tabs: Vec<SpaceTab>,
}

/// Penyimpanan data situs (cookie, login) milik Space.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StoreRef {
    /// `WKWebsiteDataStore.defaultDataStore` (login yang sudah ada).
    Default,
    /// `dataStoreForIdentifier` dengan UUID ini.
    Identified(String),
    /// `WKWebsiteDataStore.nonPersistentDataStore` untuk jendela privat.
    /// Tidak pernah diserialisasi atau disimpan ke disk.
    #[serde(skip_serializing, skip_deserializing)]
    Ephemeral,
}

impl StoreRef {
    pub fn is_ephemeral(&self) -> bool {
        matches!(self, Self::Ephemeral)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SpaceTab {
    pub kind: TabKind,
    pub url: String,
    pub title: String,
    pub scroll_y: f64,
    #[serde(default)]
    pub saved_url: Option<String>,
    #[serde(default)]
    pub saved_title: String,
}

/// Identitas Space yang sedang dipakai (tanpa tab).
#[derive(Debug, Clone, PartialEq)]
pub struct SpaceMeta {
    pub id: u64,
    pub name: String,
    pub theme: String,
    pub store: StoreRef,
}

impl SpaceMeta {
    /// Nama berkas riwayat untuk Space ini: `history.json` untuk Space yang
    /// memakai store bawaan (Personal), dan `history-<id>.json` untuk lainnya.
    pub fn history_filename(&self) -> String {
        history_filename_for(self.id, &self.store)
    }
}

/// Nama berkas riwayat Space.
pub fn history_filename_for(space_id: u64, store: &StoreRef) -> String {
    match store {
        StoreRef::Default => "history.json".to_string(),
        StoreRef::Identified(_) => format!("history-{space_id}.json"),
        StoreRef::Ephemeral => "history-private.json".to_string(),
    }
}

pub enum LoadedSpaces {
    Loaded(SpacesFile),
    /// Berkas belum ada.
    Missing,
    /// Berkas rusak (sudah disisihkan sebagai `.bad`): pemanggil boleh memulihkan
    /// store teridentifikasi yang yatim.
    Corrupt,
    /// Ditulis versi my-browser yang lebih baru: berkas dibiarkan apa adanya.
    Newer(u32),
}

#[derive(Deserialize)]
struct VersionOnly {
    version: u32,
}

impl SavedSpace {
    pub fn meta(&self) -> SpaceMeta {
        SpaceMeta { id: self.id, name: self.name.clone(), theme: self.theme.clone(), store: self.store.clone() }
    }

    pub fn history_filename(&self) -> String {
        history_filename_for(self.id, &self.store)
    }
}

impl SpacesFile {
    pub fn load(path: &Path) -> LoadedSpaces {
        let bytes = match std::fs::read(path) {
            Ok(b) => b,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return LoadedSpaces::Missing,
            Err(e) => {
                eprintln!("my-browser: gagal membaca {}: {e}", path.display());
                return LoadedSpaces::Corrupt;
            }
        };
        // Versi dibaca dulu: berkas dari versi lebih baru tidak boleh
        // disisihkan sebagai rusak hanya karena ada kolom yang belum dikenal.
        if let Ok(v) = serde_json::from_slice::<VersionOnly>(&bytes)
            && v.version > SPACES_VERSION
        {
            return LoadedSpaces::Newer(v.version);
        }
        match read_json::<SpacesFile>(path) {
            Some(file) => LoadedSpaces::Loaded(file),
            None => LoadedSpaces::Corrupt,
        }
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        write_private(path, &serde_json::to_vec_pretty(self).map_err(io::Error::other)?)
    }

    /// Impor `session.json` lama: Personal memakai store bawaan dan menerima
    /// semua tab di Today; Work memakai store teridentifikasi baru yang kosong.
    pub fn from_session(s: &SessionFile) -> SpacesFile {
        let tabs = s
            .tabs
            .iter()
            .map(|t| SpaceTab {
                kind: TabKind::Today,
                url: t.url.clone(),
                title: t.title.clone(),
                scroll_y: t.scroll_y,
                saved_url: None,
                saved_title: String::new(),
            })
            .collect();
        let mut file = Self::default_spaces();
        file.spaces[0].active_index = s.active_index;
        file.spaces[0].tabs = tabs;
        file
    }

    /// Space bawaan tahap 2: Personal (store bawaan) dan Work (store teridentifikasi baru).
    pub fn default_spaces() -> SpacesFile {
        SpacesFile {
            version: SPACES_VERSION,
            active_space: 0,
            spaces: vec![
                SavedSpace {
                    id: 1,
                    name: "Personal".into(),
                    theme: "personal".into(),
                    store: StoreRef::Default,
                    active_index: None,
                    tabs: Vec::new(),
                },
                SavedSpace {
                    id: 2,
                    name: "Work".into(),
                    theme: "work".into(),
                    store: StoreRef::Identified(new_store_uuid()),
                    active_index: None,
                    tabs: Vec::new(),
                },
            ],
            initialized_default_spaces: true,
        }
    }

    /// Satu Space Personal tanpa tab.
    pub fn personal_default() -> SpacesFile {
        SpacesFile {
            version: SPACES_VERSION,
            active_space: 0,
            spaces: vec![SavedSpace {
                id: 1,
                name: "Personal".into(),
                theme: "personal".into(),
                store: StoreRef::Default,
                active_index: None,
                tabs: Vec::new(),
            }],
            initialized_default_spaces: true,
        }
    }

    /// Untuk berkas tahap 1 (hanya punya Personal, tanpa `initialized_default_spaces`):
    /// menambahkan Work satu kali dengan store teridentifikasi baru. Mengembalikan
    /// `true` kalau berkas berubah dan perlu disimpan.
    pub fn ensure_initial_work(&mut self) -> bool {
        if self.initialized_default_spaces {
            return false;
        }
        self.initialized_default_spaces = true;
        if self.spaces.len() == 1 && !self.spaces.iter().any(|s| s.name.eq_ignore_ascii_case("work")) {
            let next_id = self.spaces.iter().map(|s| s.id).max().unwrap_or(0) + 1;
            self.spaces.push(SavedSpace {
                id: next_id,
                name: "Work".into(),
                theme: "work".into(),
                store: StoreRef::Identified(new_store_uuid()),
                active_index: None,
                tabs: Vec::new(),
            });
            return true;
        }
        true
    }

    /// Memulihkan store teridentifikasi dari WebKit yang tidak dirujuk oleh Space
    /// mana pun (mis. setelah `spaces.json` rusak), masing-masing sebagai Space
    /// kosong bernama `"Recovered Space n"`. Mengembalikan jumlah Space yang dipulihkan.
    pub fn recover_orphaned_stores(&mut self, store_uuids: &[String]) -> usize {
        let mut next_id = self.spaces.iter().map(|s| s.id).max().unwrap_or(0) + 1;
        let mut recovered = 0usize;
        for raw in store_uuids {
            let uuid = raw.trim();
            if !is_valid_uuid(uuid) {
                continue;
            }
            let already_attached = self.spaces.iter().any(|s| match &s.store {
                StoreRef::Identified(existing) => existing.eq_ignore_ascii_case(uuid),
                StoreRef::Default | StoreRef::Ephemeral => false,
            });
            if already_attached {
                continue;
            }
            recovered += 1;
            self.spaces.push(SavedSpace {
                id: next_id,
                name: format!("Recovered Space {recovered}"),
                theme: "obsidian".into(),
                store: StoreRef::Identified(uuid.to_ascii_lowercase()),
                active_index: None,
                tabs: Vec::new(),
            });
            next_id += 1;
        }
        recovered
    }
}

impl TabList {
    /// Semua tab dipulihkan dalam keadaan tidur. URL yang tidak valid
    /// dilewati; Space tanpa tab menghasilkan satu tab kosong.
    pub fn from_space(s: &SavedSpace, now: Instant) -> TabList {
        Self::from_space_with_gen(s, now, TabIdGen::new())
    }

    /// Seperti `from_space`, tetapi memakai penghasil `TabId` bersama lintas Space.
    pub fn from_space_with_gen(s: &SavedSpace, now: Instant, ids: TabIdGen) -> TabList {
        let mut list = TabList::new_with_gen(now, ids);
        let mut active = None;
        let mut first = None;
        // Tab baru masuk di paling atas bagiannya, jadi dibuka dari belakang.
        for (i, saved) in s.tabs.iter().enumerate().rev() {
            let Ok(url) = Url::parse(&saved.url) else { continue };
            let id = list.open(Some(url), now, true);
            if saved.kind != TabKind::Today {
                list.place(id, saved.kind, 0);
            }
            let tab = list.get_mut(id).expect("tab baru ada");
            tab.title = saved.title.clone();
            tab.scroll_y = saved.scroll_y;
            tab.restore_scroll = saved.scroll_y > 0.0;
            if saved.kind != TabKind::Today {
                tab.saved_url = saved.saved_url.as_deref().and_then(|u| Url::parse(u).ok()).or(tab.url.clone());
                tab.saved_title = saved.saved_title.clone();
            }
            if s.active_index == Some(i) {
                active = Some(id);
            }
            first = Some(id);
        }
        if let Some(target) = active.or(first) {
            list.activate(target, now);
        }
        list
    }

    /// Tab kosong tidak disimpan.
    pub fn to_space(&self, meta: &SpaceMeta) -> SavedSpace {
        let mut active_index = None;
        let mut tabs = Vec::new();
        for tab in self.iter() {
            let Some(url) = &tab.url else { continue };
            if tab.id == self.active() {
                active_index = Some(tabs.len());
            }
            tabs.push(SpaceTab {
                kind: tab.kind,
                url: url.to_string(),
                title: tab.title.clone(),
                scroll_y: tab.scroll_y,
                saved_url: tab.saved_url.as_ref().map(|u| u.to_string()),
                saved_title: tab.saved_title.clone(),
            });
        }
        SavedSpace {
            id: meta.id,
            name: meta.name.clone(),
            theme: meta.theme.clone(),
            store: meta.store.clone(),
            active_index,
            tabs,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::{SESSION_VERSION, SavedTab, SessionFile};
    use crate::tabs::{TabKind, TabList, Url};
    use std::os::unix::fs::PermissionsExt;
    use std::time::Instant;

    fn u(s: &str) -> Url {
        Url::parse(s).unwrap()
    }

    fn meta() -> SpaceMeta {
        SpaceMeta { id: 1, name: "Personal".into(), theme: "personal".into(), store: StoreRef::Default }
    }

    /// [Pinned p, Today a, Today b], b aktif.
    fn sample(t0: Instant) -> TabList {
        let mut l = TabList::new(t0);
        let b = l.open(Some(u("https://b.example/")), t0, true);
        let a = l.open(Some(u("https://a.example/")), t0, true);
        let p = l.open(Some(u("https://p.example/")), t0, true);
        l.get_mut(p).unwrap().title = "P".into();
        l.place(p, TabKind::Pinned, 0);
        l.get_mut(p).unwrap().url = Some(u("https://p.example/now"));
        l.get_mut(a).unwrap().scroll_y = 120.0;
        l.activate(b, t0);
        l
    }

    fn file_with(tabs: &TabList) -> SpacesFile {
        SpacesFile {
            version: SPACES_VERSION,
            active_space: 0,
            spaces: vec![tabs.to_space(&meta())],
            initialized_default_spaces: true,
        }
    }

    #[test]
    fn round_trip_keeps_kinds_saved_urls_and_active_index() {
        let t0 = Instant::now();
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("spaces.json");
        file_with(&sample(t0)).save(&path).unwrap();
        let LoadedSpaces::Loaded(back) = SpacesFile::load(&path) else { panic!("harus Loaded") };
        let space = &back.spaces[0];
        assert_eq!(space.active_index, Some(2));
        let kinds: Vec<TabKind> = space.tabs.iter().map(|t| t.kind).collect();
        assert_eq!(kinds, vec![TabKind::Pinned, TabKind::Today, TabKind::Today]);
        assert_eq!(space.tabs[0].url, "https://p.example/now");
        assert_eq!(space.tabs[0].saved_url.as_deref(), Some("https://p.example/"));
        assert_eq!(space.tabs[0].saved_title, "P");
        let list = TabList::from_space(space, t0);
        let p = list.iter().next().unwrap();
        assert_eq!(p.kind, TabKind::Pinned);
        assert_eq!(p.saved_url.as_ref().unwrap().as_str(), "https://p.example/");
        assert_eq!(list.get(list.active()).unwrap().url.as_ref().unwrap().as_str(), "https://b.example/");
        assert!(list.iter().all(|t| !t.awake));
        let a = list.iter().nth(1).unwrap();
        assert_eq!(a.scroll_y, 120.0);
        assert!(a.restore_scroll);
    }

    #[test]
    fn saved_file_is_private_0600() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("spaces.json");
        SpacesFile::personal_default().save(&path).unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[test]
    fn missing_file_is_missing() {
        let d = tempfile::tempdir().unwrap();
        assert!(matches!(SpacesFile::load(&d.path().join("spaces.json")), LoadedSpaces::Missing));
    }

    #[test]
    fn corrupt_file_is_set_aside_and_corrupt() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("spaces.json");
        std::fs::write(&path, b"{\"version\":1,\"spa").unwrap();
        assert!(matches!(SpacesFile::load(&path), LoadedSpaces::Corrupt));
        assert!(d.path().join("spaces.json.bad").exists());
    }

    #[test]
    fn newer_version_is_reported_and_left_untouched() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("spaces.json");
        let bytes = br#"{"version":2,"active_space":0,"spaces":[],"future":true}"#;
        std::fs::write(&path, bytes).unwrap();
        assert!(matches!(SpacesFile::load(&path), LoadedSpaces::Newer(2)));
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        assert!(!d.path().join("spaces.json.bad").exists());
    }

    #[test]
    fn import_from_session_puts_tabs_in_personal_today_and_creates_work() {
        let saved = |url: &str, title: &str| SavedTab { url: url.into(), title: title.into(), scroll_y: 0.0 };
        let s = SessionFile {
            version: SESSION_VERSION,
            active_index: Some(1),
            tabs: vec![saved("https://a.example/", "A"), saved("https://b.example/", "B")],
        };
        let f = SpacesFile::from_session(&s);
        assert_eq!(f.version, SPACES_VERSION);
        assert_eq!(f.active_space, 0);
        assert_eq!(f.spaces.len(), 2);
        let personal = &f.spaces[0];
        assert_eq!((personal.id, personal.name.as_str(), personal.theme.as_str()), (1, "Personal", "personal"));
        assert_eq!(personal.store, StoreRef::Default);
        assert_eq!(personal.active_index, Some(1));
        assert!(personal.tabs.iter().all(|t| t.kind == TabKind::Today && t.saved_url.is_none()));
        assert_eq!(personal.tabs[1].title, "B");
        let work = &f.spaces[1];
        assert_eq!((work.id, work.name.as_str(), work.theme.as_str()), (2, "Work", "work"));
        assert!(work.tabs.is_empty());
        match &work.store {
            StoreRef::Identified(uuid) => assert!(is_valid_uuid(uuid), "uuid tidak valid: {uuid}"),
            StoreRef::Default | StoreRef::Ephemeral => panic!("Work harus memakai StoreRef::Identified"),
        }
    }

    #[test]
    fn new_store_uuid_is_valid_lowercase_rfc4122_v4_and_unique() {
        let a = new_store_uuid();
        let b = new_store_uuid();
        assert_ne!(a, b);
        for uuid in [&a, &b] {
            assert!(is_valid_uuid(uuid), "{uuid}");
            assert_eq!(uuid, &uuid.to_ascii_lowercase());
            assert_eq!(uuid.as_bytes()[14], b'4', "versi harus 4: {uuid}");
            assert!(matches!(uuid.as_bytes()[19], b'8' | b'9' | b'a' | b'b'), "varian RFC 4122: {uuid}");
        }
    }

    #[test]
    fn stage1_spaces_file_upgrades_once_and_does_not_resurrect_deleted_work() {
        let stage1_json = br#"{
            "version": 1,
            "active_space": 0,
            "spaces": [
                { "id": 1, "name": "Personal", "theme": "personal", "store": "default", "active_index": null, "tabs": [] }
            ]
        }"#;
        let mut file: SpacesFile = serde_json::from_slice(stage1_json).unwrap();
        assert!(!file.initialized_default_spaces);
        assert!(file.ensure_initial_work());
        assert!(file.initialized_default_spaces);
        assert_eq!(file.spaces.len(), 2);
        assert_eq!(file.spaces[1].name, "Work");
        assert_eq!(file.spaces[1].theme, "work");
        assert!(matches!(&file.spaces[1].store, StoreRef::Identified(u) if is_valid_uuid(u)));

        // Setelah Work dihapus dan berkas disimpan/dimuat ulang, Work tidak muncul lagi.
        file.spaces.remove(1);
        let bytes = serde_json::to_vec(&file).unwrap();
        let mut reloaded: SpacesFile = serde_json::from_slice(&bytes).unwrap();
        assert!(!reloaded.ensure_initial_work());
        assert_eq!(reloaded.spaces.len(), 1);
    }

    #[test]
    fn recover_orphaned_stores_attaches_unreferenced_uuids_case_insensitively() {
        let mut file = SpacesFile::default_spaces();
        let StoreRef::Identified(work_uuid) = file.spaces[1].store.clone() else { panic!() };
        let orphan_a = new_store_uuid().to_ascii_uppercase();
        let orphan_b = new_store_uuid();
        let added = file.recover_orphaned_stores(&[
            work_uuid.to_ascii_uppercase(),
            orphan_a.clone(),
            "bad".into(),
            orphan_b.clone(),
        ]);
        assert_eq!(added, 2);
        assert_eq!(file.spaces.len(), 4);
        assert_eq!(file.spaces[2].name, "Recovered Space 1");
        assert_eq!(file.spaces[2].store, StoreRef::Identified(orphan_a.to_ascii_lowercase()));
        assert_eq!(file.spaces[3].name, "Recovered Space 2");
        assert_eq!(file.spaces[3].store, StoreRef::Identified(orphan_b));
        assert_ne!(file.spaces[2].id, file.spaces[3].id);
    }

    #[test]
    fn history_filename_uses_default_for_personal_and_id_for_other_spaces() {
        let file = SpacesFile::default_spaces();
        assert_eq!(file.spaces[0].history_filename(), "history.json");
        assert_eq!(file.spaces[1].history_filename(), "history-2.json");
    }

    #[test]
    fn import_skips_invalid_urls_and_bad_active_index() {
        let saved = |url: &str| SavedTab { url: url.into(), title: String::new(), scroll_y: 0.0 };
        let s = SessionFile {
            version: SESSION_VERSION,
            active_index: Some(7),
            tabs: vec![saved("not a url"), saved("https://a.example/")],
        };
        let t0 = Instant::now();
        let list = TabList::from_space(&SpacesFile::from_session(&s).spaces[0], t0);
        assert_eq!(list.visible().count(), 1);
        assert_eq!(list.get(list.active()).unwrap().url.as_ref().unwrap().as_str(), "https://a.example/");
    }

    #[test]
    fn empty_space_restores_one_blank_tab() {
        let t0 = Instant::now();
        let list = TabList::from_space(&SpacesFile::personal_default().spaces[0], t0);
        assert_eq!(list.iter().count(), 1);
        assert!(list.get(list.active()).unwrap().is_blank());
    }

    #[test]
    fn blank_tabs_are_not_saved() {
        let t0 = Instant::now();
        let mut l = sample(t0);
        l.open(None, t0, true);
        let space = l.to_space(&meta());
        assert_eq!(space.tabs.len(), 3);
        assert_eq!(space.active_index, None);
    }

    #[test]
    fn ephemeral_store_ref_is_never_serialized_or_deserialized() {
        assert!(StoreRef::Ephemeral.is_ephemeral());
        assert!(!StoreRef::Default.is_ephemeral());
        assert!(serde_json::to_string(&StoreRef::Ephemeral).is_err());
        assert!(serde_json::from_str::<StoreRef>("\"ephemeral\"").is_err());
        assert_eq!(history_filename_for(1, &StoreRef::Ephemeral), "history-private.json");

        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("spaces.json");
        let file = SpacesFile {
            version: SPACES_VERSION,
            active_space: 0,
            spaces: vec![SavedSpace {
                id: 1,
                name: "Private".into(),
                theme: "private".into(),
                store: StoreRef::Ephemeral,
                active_index: None,
                tabs: Vec::new(),
            }],
            initialized_default_spaces: true,
        };
        assert!(file.save(&path).is_err());
        assert!(!path.exists());
    }
}
