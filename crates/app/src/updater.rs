//! Pemeriksaan dan pemasangan pembaruan Nesaia dari GitHub Releases (manual
//! lewat menu `Nesaia > Check for Updates…`).
//!
//! Unduhan dan verifikasi berjalan di thread latar memakai utilitas bawaan
//! macOS (`/usr/bin/curl`, `/usr/bin/shasum`, `/usr/bin/ditto`,
//! `/usr/bin/codesign`). Sebelum aplikasi keluar, bundle baru disalin ke
//! filesystem yang sama dengan `Nesaia.app` aktif, lalu proses helper detached
//! menunggu PID lama berhenti, menukar bundle secara atomik (dengan rollback
//! otomatis bila gagal), dan membuka kembali Nesaia.

use crate::background;
use crate::dialogs;
use crate::state::AppState;
use browser_core::updater::{
    self, BUNDLE_ID, LATEST_RELEASE_API_URL, RELEASES_PAGE_URL, ReleaseInfo, UpdateCheck, Version,
};
use objc2_app_kit::NSApplication;
use std::fs;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::rc::Weak;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static BUSY: AtomicBool = AtomicBool::new(false);

const SWAP_SCRIPT: &str = r#"
pid="$1"
target="$2"
staged="$3"
backup="$4"
stage_dir="$5"
relaunch="$6"

i=0
while [ "$i" -lt 150 ]; do
    if ! kill -0 "$pid" 2>/dev/null; then
        break
    fi
    sleep 0.1
    i=$((i + 1))
done

# Aplikasi lama belum keluar (mis. quit dibatalkan): jangan ganti bundle
# yang sedang dipakai dan jangan jalankan instance kedua.
if kill -0 "$pid" 2>/dev/null; then
    rm -rf "$stage_dir"
    exit 1
fi

if [ ! -d "$staged" ]; then
    rm -rf "$stage_dir"
    exit 1
fi

rm -rf "$backup"
if ! mv "$target" "$backup"; then
    rm -rf "$staged" "$stage_dir"
    exit 1
fi

if mv "$staged" "$target"; then
    rm -rf "$backup" "$stage_dir"
    if [ "$relaunch" = "1" ]; then
        /usr/bin/open "$target"
    fi
    exit 0
else
    mv "$backup" "$target" 2>/dev/null || true
    rm -rf "$staged" "$stage_dir"
    if [ "$relaunch" = "1" ]; then
        /usr/bin/open "$target"
    fi
    exit 1
fi
"#;

/// Apakah pemeriksaan atau pengunduhan pembaruan sedang berlangsung.
pub fn is_busy() -> bool {
    BUSY.load(Ordering::Relaxed)
}

/// Versi aplikasi saat ini dari Cargo/Info.plist.
pub fn current_version() -> Version {
    Version::parse(env!("CARGO_PKG_VERSION")).unwrap_or(Version::new(0, 0, 0))
}

/// Memulai pemeriksaan pembaruan manual dari menu `Nesaia > Check for Updates…`.
pub fn check(state: &AppState) {
    if BUSY.swap(true, Ordering::AcqRel) {
        state.ui.show_notice("Update check already in progress");
        return;
    }
    state.ui.show_notice("Checking for updates…");

    let current = current_version();
    let weak = state.weak();
    background::run(
        move || fetch_and_parse_latest(current),
        move |result| {
            BUSY.store(false, Ordering::Release);
            let Some(state) = weak.upgrade() else { return };
            present_check_result(&state, result);
        },
    );
}

fn fetch_and_parse_latest(current: Version) -> Result<UpdateCheck, String> {
    let ua = format!("Nesaia/{current}");
    let out = Command::new("/usr/bin/curl")
        .args([
            "-fsSL",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--tlsv1.2",
            "--connect-timeout",
            "10",
            "--max-time",
            "20",
            "-H",
            "Accept: application/vnd.github+json",
            "-H",
            &format!("User-Agent: {ua}"),
            LATEST_RELEASE_API_URL,
        ])
        .output()
        .map_err(|e| format!("Could not start curl: {e}"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if stderr.is_empty() {
            format!("GitHub request failed (exit {})", out.status)
        } else {
            format!("Could not reach GitHub Releases: {stderr}")
        });
    }
    let body = String::from_utf8(out.stdout).map_err(|_| "GitHub returned non-UTF-8 response".to_string())?;
    updater::parse_latest_release(&body, current).map_err(|e| e.to_string())
}

fn present_check_result(state: &AppState, result: Result<UpdateCheck, String>) {
    let win = state.dialog_window();
    match result {
        Ok(UpdateCheck::UpToDate { current, .. }) => {
            let info = format!("Nesaia {current} is currently the newest version available.");
            if !dialogs::confirm(&win, "Nesaia is Up to Date", &info, &["OK"], |_| {}) {
                state.ui.show_notice(&info);
            }
        }
        Ok(UpdateCheck::Available(info)) => {
            present_update_available(state, info);
        }
        Err(err) => {
            let weak = state.weak();
            let detail = format!("{err}\n\nYou can also check the GitHub Releases page directly.");
            if !dialogs::confirm(
                &win,
                "Unable to Check for Updates",
                &detail,
                &["Open Releases Page", "Close"],
                move |choice| {
                    if choice == 0
                        && let Some(s) = weak.upgrade()
                    {
                        s.open_urls(&[RELEASES_PAGE_URL.to_string()]);
                    }
                },
            ) {
                state.ui.show_notice("Unable to check for updates");
            }
        }
    }
}

fn present_update_available(state: &AppState, info: ReleaseInfo) {
    let current = current_version();
    let title = format!("Update Available — Nesaia {}", info.version);
    let bundle = crate::app_bundle();
    let notes_section = if info.notes.is_empty() { String::new() } else { format!("\n\n{}", info.notes) };
    let win = state.dialog_window();
    let weak = state.weak();

    if let Some(target_app) = bundle {
        let body = format!(
            "Nesaia {} is available (you have {current}). Nesaia will download the update, verify its SHA-256 checksum, replace the app, and relaunch.{notes_section}",
            info.version
        );
        let info_clone = info.clone();
        if !dialogs::confirm(&win, &title, &body, &["Update & Relaunch", "Release Notes", "Later"], move |choice| {
            let Some(s) = weak.upgrade() else { return };
            match choice {
                0 => start_install(&s, info_clone, target_app),
                1 => s.open_urls(&[info_clone.html_url]),
                _ => {}
            }
        }) {
            state.ui.show_notice(&format!("Update available: Nesaia {}", info.version));
        }
    } else {
        let body = format!(
            "Nesaia {} is available (you have {current}). Automatic replacement is only available when running from Nesaia.app.{notes_section}",
            info.version
        );
        let url = info.html_url;
        if !dialogs::confirm(&win, &title, &body, &["Open Release Page", "Later"], move |choice| {
            if choice == 0
                && let Some(s) = weak.upgrade()
            {
                s.open_urls(&[url]);
            }
        }) {
            state.ui.show_notice(&format!("Update available: Nesaia {}", info.version));
        }
    }
}

enum InstallOutcome {
    SwapAndRelaunch { target_app: PathBuf, staged_app: PathBuf, backup_app: PathBuf, stage_dir: PathBuf },
    ManualReveal { extract_dir: PathBuf, release_url: String, version: Version },
}

fn start_install(state: &AppState, info: ReleaseInfo, target_app: PathBuf) {
    if BUSY.swap(true, Ordering::AcqRel) {
        state.ui.show_notice("Update already in progress");
        return;
    }
    state.ui.show_notice(&format!("Downloading Nesaia {}…", info.version));

    let current = current_version();
    let release_url = info.html_url.clone();
    let version = info.version;
    let weak = state.weak();

    background::run(
        move || download_verify_and_stage(current, &info, &target_app),
        move |result| finish_install(weak, version, release_url, result),
    );
}

fn finish_install(weak: Weak<AppState>, version: Version, release_url: String, result: Result<InstallOutcome, String>) {
    let Some(state) = weak.upgrade() else {
        BUSY.store(false, Ordering::Release);
        return;
    };
    match result {
        Ok(InstallOutcome::SwapAndRelaunch { target_app, staged_app, backup_app, stage_dir }) => {
            match spawn_swap_helper(std::process::id(), &target_app, &staged_app, &backup_app, &stage_dir, true) {
                Ok(()) => {
                    state.ui.show_notice(&format!("Installing Nesaia {version} and relaunching…"));
                    NSApplication::sharedApplication(state.mtm()).terminate(None);
                }
                Err(err) => {
                    let _ = fs::remove_dir_all(&staged_app);
                    let _ = fs::remove_dir_all(&stage_dir);
                    BUSY.store(false, Ordering::Release);
                    present_install_error(&state, &err, &release_url);
                }
            }
        }
        Ok(InstallOutcome::ManualReveal { extract_dir, release_url, version }) => {
            BUSY.store(false, Ordering::Release);
            let win = state.dialog_window();
            let body = format!(
                "Nesaia {version} has been downloaded and verified, but Nesaia does not have permission to overwrite its installation folder.\n\nReveal the verified Nesaia.app in Finder and drag it into Applications."
            );
            let reveal_app = extract_dir.join("Nesaia.app");
            let reveal_fallback = reveal_app.clone();
            let weak = state.weak();
            if !dialogs::confirm(
                &win,
                &format!("Nesaia {version} Downloaded"),
                &body,
                &["Reveal in Finder", "Open Release Page", "Close"],
                move |choice| match choice {
                    0 => {
                        let _ = Command::new("/usr/bin/open").arg("-R").arg(&reveal_app).spawn();
                    }
                    1 => {
                        if let Some(s) = weak.upgrade() {
                            s.open_urls(&[release_url]);
                        }
                    }
                    _ => {}
                },
            ) {
                let _ = Command::new("/usr/bin/open").arg("-R").arg(&reveal_fallback).spawn();
            }
        }
        Err(err) => {
            BUSY.store(false, Ordering::Release);
            present_install_error(&state, &err, &release_url);
        }
    }
}

fn present_install_error(state: &AppState, err: &str, release_url: &str) {
    let win = state.dialog_window();
    let weak = state.weak();
    let url = release_url.to_string();
    let detail = format!("{err}\n\nYou can download the update manually from GitHub Releases.");
    if !dialogs::confirm(&win, "Update Failed", &detail, &["Open Release Page", "Close"], move |choice| {
        if choice == 0
            && let Some(s) = weak.upgrade()
        {
            s.open_urls(&[url]);
        }
    }) {
        state.ui.show_notice("Update failed");
    }
}

fn download_verify_and_stage(
    current: Version,
    info: &ReleaseInfo,
    target_app: &Path,
) -> Result<InstallOutcome, String> {
    let stage_dir = create_stage_dir()?;
    let result = (|| {
        let ua = format!("Nesaia/{current}");
        let sums_path = stage_dir.join(updater::CHECKSUMS_ASSET_NAME);
        download_file(&info.checksums_url, &sums_path, &ua, "30")?;
        let sums_text = fs::read_to_string(&sums_path).map_err(|e| format!("Could not read SHA256SUMS.txt: {e}"))?;
        let expected_sha = updater::find_sha256(&sums_text, &info.zip_name)
            .ok_or_else(|| format!("SHA256SUMS.txt does not list {}", info.zip_name))?;

        let zip_path = stage_dir.join(&info.zip_name);
        download_file(&info.zip_url, &zip_path, &ua, "180")?;

        let actual_sha = compute_sha256(&zip_path)?;
        if !updater::verify_sha256(&expected_sha, &actual_sha) {
            return Err("Downloaded archive failed SHA-256 verification".to_string());
        }

        let extract_dir = stage_dir.join("extract");
        fs::create_dir_all(&extract_dir).map_err(|e| format!("Could not create extract directory: {e}"))?;
        run_checked(
            Command::new("/usr/bin/ditto").args(["-x", "-k"]).arg(&zip_path).arg(&extract_dir),
            "Failed to unpack update archive",
        )?;

        let extracted_app = extract_dir.join("Nesaia.app");
        validate_extracted_bundle(&extracted_app, info.version)?;

        // Hapus quarantine attribute bila ada (best-effort).
        let _ = Command::new("/usr/bin/xattr").args(["-dr", "com.apple.quarantine"]).arg(&extracted_app).status();

        let parent = target_app.parent().ok_or_else(|| "Invalid installation path".to_string())?;
        if is_translocated_or_volume(target_app) || !can_write_dir(parent) {
            let _ = fs::remove_file(&zip_path);
            let _ = fs::remove_file(&sums_path);
            return Ok(InstallOutcome::ManualReveal {
                extract_dir,
                release_url: info.html_url.clone(),
                version: info.version,
            });
        }

        let pid = std::process::id();
        let staged_app = parent.join(format!(".Nesaia.app.new.{pid}"));
        let backup_app = parent.join(format!(".Nesaia.app.backup.{pid}"));
        if staged_app.exists() {
            let _ = fs::remove_dir_all(&staged_app);
        }

        // Pindahkan bundle terverifikasi ke filesystem yang sama dengan target
        // sebelum aplikasi keluar agar swap akhir bersifat atomik dan instan.
        if fs::rename(&extracted_app, &staged_app).is_err() {
            run_checked(
                Command::new("/usr/bin/ditto").arg(&extracted_app).arg(&staged_app),
                "Failed to copy update into Applications folder",
            )?;
            let _ = fs::remove_dir_all(&extracted_app);
        }
        if !staged_app.join("Contents/MacOS/nesaia").is_file() {
            let _ = fs::remove_dir_all(&staged_app);
            return Err("Staged application bundle is incomplete".to_string());
        }

        Ok(InstallOutcome::SwapAndRelaunch {
            target_app: target_app.to_path_buf(),
            staged_app,
            backup_app,
            stage_dir: stage_dir.clone(),
        })
    })();

    if result.is_err() {
        let _ = fs::remove_dir_all(&stage_dir);
    }
    result
}

fn create_stage_dir() -> Result<PathBuf, String> {
    let ts = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    let dir = std::env::temp_dir().join(format!("nesaia-update-{}-{ts}", std::process::id()));
    fs::create_dir_all(&dir).map_err(|e| format!("Could not create temp directory: {e}"))?;
    Ok(dir)
}

fn download_file(url: &str, dest: &Path, user_agent: &str, max_time_secs: &str) -> Result<(), String> {
    if !updater::is_allowed_release_url(url) {
        return Err(format!("Refused untrusted URL: {url}"));
    }
    let out = Command::new("/usr/bin/curl")
        .args([
            "-fsSL",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--tlsv1.2",
            "--max-redirs",
            "5",
            "--connect-timeout",
            "15",
            "--max-time",
            max_time_secs,
            "-H",
            &format!("User-Agent: {user_agent}"),
            "-o",
        ])
        .arg(dest)
        .arg(url)
        .output()
        .map_err(|e| format!("Could not start curl: {e}"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if stderr.is_empty() {
            format!("Download failed (exit {})", out.status)
        } else {
            format!("Download failed: {stderr}")
        });
    }
    Ok(())
}

fn compute_sha256(path: &Path) -> Result<String, String> {
    let out = Command::new("/usr/bin/shasum")
        .args(["-a", "256"])
        .arg(path)
        .output()
        .map_err(|e| format!("Could not run shasum: {e}"))?;
    if !out.status.success() {
        return Err("Failed to calculate SHA-256 checksum".to_string());
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    updater::parse_shasum_output(&stdout).ok_or_else(|| "Unexpected shasum output".to_string())
}

fn validate_extracted_bundle(app_path: &Path, expected_version: Version) -> Result<(), String> {
    if !app_path.is_dir() {
        return Err("Update archive does not contain Nesaia.app".to_string());
    }
    if !app_path.join("Contents/MacOS/nesaia").is_file() {
        return Err("Update archive is missing Nesaia executable".to_string());
    }
    let plist = app_path.join("Contents/Info.plist");
    if !plist.is_file() {
        return Err("Update archive is missing Info.plist".to_string());
    }

    let bundle_id = read_plist_string(&plist, "CFBundleIdentifier")?;
    if bundle_id != BUNDLE_ID {
        return Err(format!("Unexpected bundle identifier: {bundle_id}"));
    }
    let version = read_plist_string(&plist, "CFBundleShortVersionString")?;
    if version != expected_version.to_string() {
        return Err(format!("Bundle version {version} does not match release {expected_version}"));
    }

    run_checked(
        Command::new("/usr/bin/codesign").args(["--verify", "--deep", "--strict"]).arg(app_path),
        "Updated app failed code signature verification",
    )?;
    Ok(())
}

fn read_plist_string(plist: &Path, key: &str) -> Result<String, String> {
    let out = Command::new("/usr/libexec/PlistBuddy")
        .args(["-c", &format!("Print :{key}")])
        .arg(plist)
        .output()
        .map_err(|e| format!("Could not run PlistBuddy: {e}"))?;
    if !out.status.success() {
        return Err(format!("Info.plist is missing {key}"));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn run_checked(cmd: &mut Command, context: &str) -> Result<(), String> {
    let out = cmd.output().map_err(|e| format!("{context}: {e}"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if stderr.is_empty() { context.to_string() } else { format!("{context}: {stderr}") });
    }
    Ok(())
}

/// Apakah lokasi `.app` berada di DMG (`/Volumes/...`) atau macOS App
/// Translocation sehingga tidak boleh ditimpa di tempat.
fn is_translocated_or_volume(app_path: &Path) -> bool {
    let s = app_path.to_string_lossy();
    s.starts_with("/Volumes/") || s.contains("/AppTranslocation/")
}

/// Menguji apakah direktori `dir` benar-benar bisa ditulis oleh proses saat ini
/// (menghormati permission POSIX maupun ACL macOS).
fn can_write_dir(dir: &Path) -> bool {
    let probe = dir.join(format!(".nesaia-write-probe-{}", std::process::id()));
    match fs::OpenOptions::new().write(true).create_new(true).open(&probe) {
        Ok(_) => {
            let _ = fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

/// Menjalankan helper `/bin/sh` terpisah dalam process group sendiri untuk
/// menukar bundle setelah proses Nesaia lama selesai.
fn spawn_swap_helper(
    pid: u32,
    target_app: &Path,
    staged_app: &Path,
    backup_app: &Path,
    stage_dir: &Path,
    relaunch: bool,
) -> Result<(), String> {
    let mut cmd = Command::new("/bin/sh");
    cmd.args(["-c", SWAP_SCRIPT, "nesaia-updater"])
        .arg(pid.to_string())
        .arg(target_app)
        .arg(staged_app)
        .arg(backup_app)
        .arg(stage_dir)
        .arg(if relaunch { "1" } else { "0" })
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0);
    cmd.spawn().map_err(|e| format!("Could not launch updater helper: {e}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn translocated_and_volume_paths_are_not_replaced_in_place() {
        assert!(is_translocated_or_volume(Path::new("/Volumes/Nesaia/Nesaia.app")));
        assert!(is_translocated_or_volume(Path::new("/private/var/folders/xx/yy/T/AppTranslocation/ABC/d/Nesaia.app")));
        assert!(!is_translocated_or_volume(Path::new("/Applications/Nesaia.app")));
        assert!(!is_translocated_or_volume(Path::new("/Users/me/Applications/Nesaia.app")));
    }

    #[test]
    fn can_write_dir_detects_writable_and_readonly() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(can_write_dir(tmp.path()));

        let ro = tmp.path().join("readonly");
        fs::create_dir(&ro).unwrap();
        fs::set_permissions(&ro, fs::Permissions::from_mode(0o555)).unwrap();
        let writable = can_write_dir(&ro);
        fs::set_permissions(&ro, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(!writable);
    }

    #[test]
    fn swap_script_replaces_bundle_and_cleans_up() {
        let tmp = tempfile::tempdir().unwrap();
        let target = tmp.path().join("Nesaia.app");
        let staged = tmp.path().join(".Nesaia.app.new");
        let backup = tmp.path().join(".Nesaia.app.backup");
        let stage_dir = tmp.path().join("stage");

        fs::create_dir_all(target.join("Contents")).unwrap();
        fs::write(target.join("Contents/version"), "0.6.0").unwrap();
        fs::create_dir_all(staged.join("Contents")).unwrap();
        fs::write(staged.join("Contents/version"), "0.7.0").unwrap();
        fs::create_dir_all(&stage_dir).unwrap();
        fs::write(stage_dir.join("archive.zip"), "zip").unwrap();

        // Pakai PID proses anak yang sudah selesai agar loop wait langsung lanjut.
        let mut child = Command::new("/usr/bin/true").spawn().unwrap();
        let exited_pid = child.id();
        let _ = child.wait();

        let status = Command::new("/bin/sh")
            .args(["-c", SWAP_SCRIPT, "nesaia-updater"])
            .arg(exited_pid.to_string())
            .arg(&target)
            .arg(&staged)
            .arg(&backup)
            .arg(&stage_dir)
            .arg("0")
            .status()
            .unwrap();
        assert!(status.success());
        assert_eq!(fs::read_to_string(target.join("Contents/version")).unwrap(), "0.7.0");
        assert!(!staged.exists());
        assert!(!backup.exists());
        assert!(!stage_dir.exists());
    }

    #[test]
    fn swap_script_keeps_original_when_staged_missing() {
        let tmp = tempfile::tempdir().unwrap();
        let target = tmp.path().join("Nesaia.app");
        let staged = tmp.path().join(".Nesaia.app.missing");
        let backup = tmp.path().join(".Nesaia.app.backup");
        let stage_dir = tmp.path().join("stage");

        fs::create_dir_all(target.join("Contents")).unwrap();
        fs::write(target.join("Contents/version"), "0.6.0").unwrap();
        fs::create_dir_all(&stage_dir).unwrap();

        let mut child = Command::new("/usr/bin/true").spawn().unwrap();
        let exited_pid = child.id();
        let _ = child.wait();

        let status = Command::new("/bin/sh")
            .args(["-c", SWAP_SCRIPT, "nesaia-updater"])
            .arg(exited_pid.to_string())
            .arg(&target)
            .arg(&staged)
            .arg(&backup)
            .arg(&stage_dir)
            .arg("0")
            .status()
            .unwrap();
        assert!(!status.success());
        assert_eq!(fs::read_to_string(target.join("Contents/version")).unwrap(), "0.6.0");
        assert!(!stage_dir.exists());
    }
}
