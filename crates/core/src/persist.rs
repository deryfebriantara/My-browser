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

/// Menulis ke `<path>.tmp` lalu `rename`, supaya berkas lama tetap utuh kalau
/// aplikasi mati di tengah penulisan. Direktori induk dibuat kalau belum ada.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path)
}

/// Seperti `write_atomic`, tetapi berkasnya hanya bisa dibaca pengguna ini
/// (0600) sejak dibuat, untuk data pribadi seperti riwayat.
pub fn write_private(path: &Path, bytes: &[u8]) -> io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    let _ = std::fs::remove_file(&tmp);
    let mut out = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?;
    out.write_all(bytes)?;
    drop(out);
    std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))?;
    std::fs::rename(&tmp, path)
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
}
