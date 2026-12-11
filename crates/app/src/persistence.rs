//! Lokasi dan penyimpanan `settings.json`, `spaces.json`, serta berkas
//! riwayat per Space (`history.json` untuk store bawaan dan
//! `history-<id>.json` untuk Space lainnya).
//! `session.json` lama hanya dibaca untuk diimpor dan tidak pernah ditulis.
//! `MYBROWSER_DATA_DIR` mengganti lokasi bawaan (dipakai saat pengujian).

use browser_core::history::History;
use browser_core::persist::{app_support_dir, migrate_legacy_data_dir, write_private};
use browser_core::session::SessionFile;
use browser_core::settings::Settings;
use browser_core::spaces_file::{LoadedSpaces, SpaceMeta, SpacesFile, StoreRef};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

pub fn data_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("MYBROWSER_DATA_DIR") {
        return PathBuf::from(dir);
    }
    let home = std::env::var_os("HOME").unwrap_or_default();
    let home_path = Path::new(&home);
    migrate_legacy_data_dir(home_path);
    app_support_dir(home_path)
}

fn settings_path() -> PathBuf {
    data_dir().join("settings.json")
}

fn spaces_path() -> PathBuf {
    data_dir().join("spaces.json")
}

/// Lokasi berkas riwayat untuk satu Space (`history.json` untuk Personal /
/// store bawaan, `history-<id>.json` untuk Space lainnya).
pub fn history_path_for(space: &SpaceMeta) -> PathBuf {
    data_dir().join(space.history_filename())
}

/// Semua yang dimuat saat aplikasi dibuka.
pub struct Loaded {
    pub settings: Settings,
    pub spaces: SpacesFile,
    /// `spaces.json` ditulis versi my-browser yang lebih baru (berisi versi
    /// formatnya). Selama ada, status tab tidak disimpan dan pemulihan store
    /// tidak dijalankan.
    pub newer_spaces: Option<u32>,
    /// `spaces.json` rusak dan sudah disisihkan sebagai `.bad`: aplikasi boleh
    /// memulihkan store WebKit yang yatim.
    pub corrupt_spaces: bool,
    /// Berkas `spaces.json` tahap 1 baru saja ditingkatkan (Work ditambahkan
    /// satu kali) sehingga perlu segera disimpan.
    pub spaces_upgraded: bool,
    /// Riwayat masing-masing Space, dipetakan menurut `space.id`.
    pub histories: HashMap<u64, History>,
}

pub fn load() -> Loaded {
    load_from(&data_dir())
}

/// `spaces.json` dipakai kalau ada; kalau tidak atau rusak, `session.json`
/// diimpor (tanpa diubah), atau mulai dengan Space bawaan (Personal + Work).
pub fn load_from(dir: &Path) -> Loaded {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let import = || match SessionFile::load(&dir.join("session.json")) {
        Some(session) => SpacesFile::from_session(&session),
        None => SpacesFile::default_spaces(),
    };
    let (spaces, newer_spaces, corrupt_spaces, spaces_upgraded) = match SpacesFile::load(&dir.join("spaces.json")) {
        LoadedSpaces::Loaded(mut file) => {
            let upgraded = file.ensure_initial_work();
            (file, None, false, upgraded)
        }
        LoadedSpaces::Missing => (import(), None, false, false),
        LoadedSpaces::Corrupt => (import(), None, true, false),
        LoadedSpaces::Newer(version) => (import(), Some(version), false, false),
    };
    let mut histories = HashMap::with_capacity(spaces.spaces.len());
    for space in &spaces.spaces {
        if !can_persist_history(&space.meta(), newer_spaces) {
            continue;
        }
        let path = dir.join(space.history_filename());
        histories.insert(space.id, History::load(&path, now));
    }
    Loaded {
        settings: Settings::load(&dir.join("settings.json")),
        spaces,
        newer_spaces,
        corrupt_spaces,
        spaces_upgraded,
        histories,
    }
}

/// Apakah berkas riwayat Space ini boleh dibaca/ditulis/dihapus di disk.
/// Saat `spaces.json` ditulis oleh versi my-browser yang lebih baru, daftar
/// Space saat ini sintetis, sehingga `history-<id>.json` tidak boleh disentuh
/// (bisa jadi milik Space lain di versi baru); hanya `StoreRef::Default`
/// (`history.json`) yang tetap aman dipakai.
pub fn can_persist_history(space: &SpaceMeta, newer_spaces: Option<u32>) -> bool {
    newer_spaces.is_none() || space.store == StoreRef::Default
}

/// Menyimpan riwayat Space `space` dengan izin 0600 (hanya pengguna ini).
pub fn save_history_for(space: &SpaceMeta, bytes: &[u8]) {
    let path = history_path_for(space);
    if let Err(e) = write_private(&path, bytes) {
        eprintln!("nesaia: gagal menyimpan riwayat {}: {e}", path.display());
    }
}

/// Setelah seluruh riwayat satu Space dihapus: salinan lama yang disisihkan
/// karena rusak juga dibuang.
pub fn remove_history_leftovers_for(space: &SpaceMeta) {
    remove_leftovers(&history_path_for(space));
}

/// Menghapus berkas riwayat milik Space yang dihapus beserta sisa `.bad`/`.tmp`.
pub fn delete_history_file(space: &SpaceMeta) {
    let path = history_path_for(space);
    let _ = std::fs::remove_file(&path);
    remove_leftovers(&path);
}

fn remove_leftovers(path: &Path) {
    for suffix in [".bad", ".tmp"] {
        let mut leftover = path.as_os_str().to_os_string();
        leftover.push(suffix);
        let _ = std::fs::remove_file(leftover);
    }
}

/// Menyimpan status Space dan tab dengan izin 0600.
pub fn save_spaces(file: &SpacesFile) {
    if let Err(e) = file.save(&spaces_path()) {
        eprintln!("nesaia: gagal menyimpan spaces.json: {e}");
    }
}

pub fn save_settings(settings: &Settings) {
    if let Err(e) = settings.save(&settings_path()) {
        eprintln!("nesaia: gagal menyimpan pengaturan: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SESSION: &[u8] =
        br#"{"version":1,"active_index":0,"tabs":[{"url":"https://a.example/","title":"A","scroll_y":0.0}]}"#;

    #[test]
    fn session_json_is_imported_and_left_untouched() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("session.json"), SESSION).unwrap();
        let loaded = load_from(d.path());
        assert_eq!(loaded.spaces.spaces.len(), 2);
        assert_eq!(loaded.spaces.spaces[0].name, "Personal");
        assert_eq!(loaded.spaces.spaces[0].tabs[0].url, "https://a.example/");
        assert_eq!(loaded.spaces.spaces[1].name, "Work");
        assert!(loaded.spaces.spaces[1].tabs.is_empty());
        assert_eq!(loaded.newer_spaces, None);
        assert!(!loaded.corrupt_spaces);
        assert_eq!(std::fs::read(d.path().join("session.json")).unwrap(), SESSION);
        assert!(!d.path().join("spaces.json").exists());
    }

    #[test]
    fn newer_spaces_file_sets_newer_spaces_and_not_corrupt() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("session.json"), SESSION).unwrap();
        std::fs::write(d.path().join("spaces.json"), br#"{"version":2,"active_space":0,"spaces":[]}"#).unwrap();
        let loaded = load_from(d.path());
        assert_eq!(loaded.newer_spaces, Some(2));
        assert!(!loaded.corrupt_spaces);
        assert_eq!(loaded.spaces.spaces[0].tabs[0].url, "https://a.example/");
    }

    #[test]
    fn corrupt_spaces_file_sets_corrupt_flag_and_falls_back() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("session.json"), SESSION).unwrap();
        std::fs::write(d.path().join("spaces.json"), b"{\"version\":1,\"broken").unwrap();
        let loaded = load_from(d.path());
        assert!(loaded.corrupt_spaces);
        assert_eq!(loaded.newer_spaces, None);
        assert!(d.path().join("spaces.json.bad").exists());
        assert_eq!(loaded.spaces.spaces[0].tabs[0].url, "https://a.example/");
    }

    #[test]
    fn existing_spaces_json_wins_over_session_json() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("session.json"), SESSION).unwrap();
        SpacesFile::personal_default().save(&d.path().join("spaces.json")).unwrap();
        let loaded = load_from(d.path());
        assert!(loaded.spaces.spaces[0].tabs.is_empty());
        assert_eq!(loaded.spaces.spaces.len(), 1);
        assert!(!loaded.spaces_upgraded);
    }

    #[test]
    fn stage1_spaces_json_adds_work_and_loads_per_space_histories() {
        let d = tempfile::tempdir().unwrap();
        let stage1 = br#"{
            "version": 1,
            "active_space": 0,
            "spaces": [
                { "id": 1, "name": "Personal", "theme": "personal", "store": "default", "active_index": null, "tabs": [] }
            ]
        }"#;
        std::fs::write(d.path().join("spaces.json"), stage1).unwrap();
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
        let mut h1 = History::new();
        h1.record("https://personal.example/", "Personal", false, now);
        write_private(&d.path().join("history.json"), &h1.to_bytes(now)).unwrap();
        let mut h2 = History::new();
        h2.record("https://work.example/", "Work", false, now);
        write_private(&d.path().join("history-2.json"), &h2.to_bytes(now)).unwrap();

        let loaded = load_from(d.path());
        assert!(loaded.spaces_upgraded);
        assert_eq!(loaded.spaces.spaces.len(), 2);
        assert_eq!(loaded.spaces.spaces[1].id, 2);
        assert!(matches!(loaded.spaces.spaces[1].store, StoreRef::Identified(_)));
        assert_eq!(loaded.histories[&1].entries()[0].url, "https://personal.example/");
        assert_eq!(loaded.histories[&2].entries()[0].url, "https://work.example/");
    }

    #[test]
    fn newer_spaces_only_loads_and_persists_default_store_history() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("session.json"), SESSION).unwrap();
        std::fs::write(d.path().join("spaces.json"), br#"{"version":2,"active_space":0,"spaces":[]}"#).unwrap();
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
        let mut h1 = History::new();
        h1.record("https://personal.example/", "Personal", false, now);
        write_private(&d.path().join("history.json"), &h1.to_bytes(now)).unwrap();
        let mut h2 = History::new();
        h2.record("https://newer-space.example/", "Newer Space", false, now);
        write_private(&d.path().join("history-2.json"), &h2.to_bytes(now)).unwrap();

        let loaded = load_from(d.path());
        assert_eq!(loaded.newer_spaces, Some(2));
        let personal = loaded.spaces.spaces[0].meta();
        let synthetic_work = loaded.spaces.spaces[1].meta();
        assert!(can_persist_history(&personal, loaded.newer_spaces));
        assert!(!can_persist_history(&synthetic_work, loaded.newer_spaces));
        assert!(can_persist_history(&synthetic_work, None));
        assert_eq!(loaded.histories[&personal.id].entries()[0].url, "https://personal.example/");
        assert!(!loaded.histories.contains_key(&synthetic_work.id));
    }
}
