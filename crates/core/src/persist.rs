//! Lokasi data pengguna dan penulisan berkas yang aman dari crash.

use std::io;
use std::path::{Path, PathBuf};

/// `<home>/Library/Application Support/nesaia`
pub fn app_support_dir(home: &Path) -> PathBuf {
    home.join("Library").join("Application Support").join("nesaia")
}

/// Migrasi satu kali dari lokasi lama `Application Support/my-browser` ke
/// `Application Support/nesaia` supaya sesi, Spaces, riwayat, dan vault
/// pengguna lama tetap terbawa.
pub fn migrate_legacy_data_dir(home: &Path) {
    let target = app_support_dir(home);
    if target.exists() {
        return;
    }
    let legacy = home.join("Library").join("Application Support").join("my-browser");
    if legacy.exists() {
        let _ = std::fs::rename(&legacy, &target);
    }
}

/// Menulis ke berkas sementara lalu `rename`, supaya berkas lama tetap utuh
/// kalau aplikasi mati di tengah penulisan. Direktori induk dibuat kalau
/// belum ada.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    write_durable(path, bytes, 0o644)
}

/// Seperti `write_atomic`, tetapi berkasnya hanya bisa dibaca pengguna ini
/// (0600) sejak dibuat, untuk data pribadi seperti riwayat.
pub fn write_private(path: &Path, bytes: &[u8]) -> io::Result<()> {
    write_durable(path, bytes, 0o600)
}

/// Nama berkas sementara unik per proses dan per penulisan, supaya dua
/// penulis (dua window, dua instance) tidak saling menghapus atau menimpa
/// berkas sementara milik yang lain.
fn temp_path(path: &Path) -> PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(format!(".{}.{n}.tmp", std::process::id()));
    PathBuf::from(tmp)
}

/// Isi berkas di-`fsync` sebelum `rename`, lalu direktori induk di-`fsync`
/// sesudahnya. Tanpa ini, mati listrik bisa meninggalkan berkas kosong
/// (rename sudah tercatat, isinya belum) dan semua tab hilang.
fn write_durable(path: &Path, bytes: &[u8], mode: u32) -> io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    let parent = path.parent().filter(|p| !p.as_os_str().is_empty());
    if let Some(parent) = parent {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = temp_path(path);
    let result = (|| {
        let mut out = std::fs::OpenOptions::new().write(true).create_new(true).mode(mode).open(&tmp)?;
        out.write_all(bytes)?;
        out.sync_all()?;
        drop(out);
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(mode))?;
        std::fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
        return result;
    }
    if let Some(parent) = parent
        && let Ok(dir) = std::fs::File::open(parent)
    {
        let _ = dir.sync_all();
    }
    Ok(())
}

/// Membaca dan mengurai JSON. Berkas yang tidak ada menghasilkan `None` tanpa
/// peringatan; berkas rusak menghasilkan `None` dengan satu baris di stderr.
pub(crate) fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Option<T> {
    let bytes = match std::fs::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return None,
        Err(e) => {
            eprintln!("nesaia: gagal membaca {}: {e}", path.display());
            return None;
        }
    };
    match serde_json::from_slice(&bytes) {
        Ok(v) => Some(v),
        Err(e) => {
            // Berkas rusak disisihkan, bukan ditimpa, supaya isinya (mis.
            // pengecualian pemblokir) masih bisa dipulihkan dengan tangan.
            let mut aside = path.as_os_str().to_owned();
            aside.push(".bad");
            let _ = std::fs::rename(path, &aside);
            eprintln!(
                "nesaia: {} rusak ({e}), disisihkan ke {}, memakai nilai bawaan",
                path.display(),
                std::path::Path::new(&aside).display()
            );
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migrate_legacy_data_dir_moves_my_browser_to_nesaia_once() {
        let home = tempfile::tempdir().unwrap();
        let legacy = home.path().join("Library/Application Support/my-browser");
        std::fs::create_dir_all(&legacy).unwrap();
        std::fs::write(legacy.join("spaces.json"), b"{}").unwrap();

        migrate_legacy_data_dir(home.path());
        let target = app_support_dir(home.path());
        assert!(target.join("spaces.json").exists());
        assert!(!legacy.exists());
    }

    #[test]
    fn durable_writes_replace_content_set_mode_and_leave_no_temp_files() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub").join("settings.json");
        write_atomic(&path, b"satu").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        write_private(&path, b"dua").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"dua");
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "berkas lama 0644 menjadi 0600");
        let names: Vec<_> =
            std::fs::read_dir(path.parent().unwrap()).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(names, vec![std::ffi::OsString::from("settings.json")]);
        assert_ne!(temp_path(&path), temp_path(&path), "nama sementara unik per penulisan");
    }
}
