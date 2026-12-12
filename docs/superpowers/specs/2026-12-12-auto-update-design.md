# Auto-Update ("Check for Updates…") Design Spec

## Goal
Allow installed copies of **Nesaia** (`Nesaia.app`) to check for new GitHub Releases manually from the app menu (`Nesaia > Check for Updates…`), download the macOS `.zip` release asset, verify its SHA-256 checksum against CI-generated `SHA256SUMS.txt`, validate the extracted `.app` bundle, atomically replace the installed `.app` with automatic rollback on failure, and relaunch cleanly.

> **Note:** Existing installations prior to this release (e.g., `v0.6.0`) do not contain the updater and must be updated manually once. Every subsequent release updates in-app.

## Non-Goals
- No automatic background check on startup (strictly manual trigger per user preference).
- No Sparkle framework or external HTTP crates (keeps bundle small, avoids ad-hoc signing conflicts, zero new Cargo dependencies).
- No Ed25519 signing keys or GitHub Secrets required (trust model is HTTPS GitHub Releases + CI `SHA256SUMS.txt` + bundle/codesign validation).

## Architecture

### 1. Packaging & CI (`scripts/package.sh`, `.github/workflows/ci.yml`)
- `scripts/package.sh` computes SHA-256 hashes for both `Nesaia-<version>-macos-arm64.dmg` and `Nesaia-<version>-macos-arm64.zip` inside `dist/` and writes `dist/SHA256SUMS.txt` in standard `shasum -a 256` format (`<64-hex>  <filename>`).
- `.github/workflows/ci.yml`:
  - `build` uploads `dist/SHA256SUMS.txt` alongside the `.dmg` and `.zip` artifacts.
  - `release` attaches all files in `out/*` (including `SHA256SUMS.txt`) to the GitHub Release automatically.

### 2. Core Logic (`crates/core/src/updater.rs`)
Pure, macOS-independent module with comprehensive unit tests:
- `Version { major: u64, minor: u64, patch: u64 }` implementing `Ord`, `Display`, and `Version::parse(&str)`:
  - Accepts optional leading `v` / `V`.
  - Rejects prerelease suffixes (e.g., `0.7.0-rc.1`), build metadata, or non-numeric parts.
- `ReleaseInfo`:
  - `version: Version`
  - `tag: String`
  - `html_url: String`
  - `notes: String` (trimmed summary of release body)
  - `zip_name: String` (`Nesaia-<ver>-macos-arm64.zip`)
  - `zip_url: String`
  - `checksums_url: String`
- `UpdateCheck`:
  - `UpToDate { current: Version, latest: Version }`
  - `Available(ReleaseInfo)`
- `parse_latest_release(json: &str, current: Version) -> Result<UpdateCheck, UpdateError>`:
  - Ignores `draft: true` or `prerelease: true` releases.
  - Parses `tag_name` as `Version`.
  - If `latest <= current`, returns `UpdateCheck::UpToDate` without requiring assets.
  - If `latest > current`, requires both `Nesaia-<ver>-macos-arm64.zip` and `SHA256SUMS.txt` assets and validates all URLs via `is_allowed_release_url`.
- `is_allowed_release_url(url: &str) -> bool`:
  - Scheme MUST be `https`.
  - Host MUST be one of: `github.com`, `api.github.com`, `objects.githubusercontent.com`, `release-assets.githubusercontent.com`.
- `find_sha256(checksums_text: &str, filename: &str) -> Option<String>`:
  - Parses `shasum -a 256` lines (`<64-hex>  <name>` or `<64-hex> *<name>`, handling optional `./` prefix), returning lowercase 64-char hex digest.
- `verify_sha256(expected_hex: &str, actual_hex: &str) -> bool`:
  - Case-insensitive exact match of validated 64-char hex strings.
- `format_release_notes(body: &str, max_chars: usize) -> String`:
  - Extracts a concise plain-text summary suitable for an `NSAlert` informative text.

### 3. App Updater & UI (`crates/app/src/updater.rs`, `menu.rs`, `actions.rs`, `state.rs`)
- **Menu entry:** Add `"Check for Updates…"` (action `checkForUpdates:`) to the `"Nesaia"` application menu above `"Quit Nesaia"` with a separator.
  - Because `ActionTarget` handles `checkForUpdates:` and `menu.rs` registers it in the main menu, it is also automatically discoverable via Command Bar (`⌘T`).
  - Enabled in both normal and private windows, disabled while an update check or download is already in progress.
- **State tracking:** `Updater` struct stored on `AppState` (or global `AtomicBool` busy guard so private & primary windows cannot start concurrent updates).
- **Check flow (`Updater::check(state)`):**
  1. If already busy, show notice `"Update check already in progress"` and return.
  2. Show notice `"Checking for updates…"`.
  3. Spawn background thread running `/usr/bin/curl -fsSL --proto =https --proto-redir =https --tlsv1.2 --connect-timeout 10 --max-time 20 -H "Accept: application/vnd.github+json" -H "User-Agent: Nesaia/<ver>" https://api.github.com/repos/deryfebriantara/nesaia/releases/latest`.
  4. Dispatch result back to main thread (`NSRunLoop::mainRunLoop().performBlock`):
     - `UpToDate`: native sheet `"Nesaia is Up to Date"` (`"Nesaia <ver> is currently the newest version available."`, button `OK`).
     - `Available(info)`:
       - Detect installed bundle via `app_bundle()` (returns `Some(PathBuf)` when running inside a `.app` bundle, `None` for `cargo run` dev binaries).
       - If inside a `.app` bundle: sheet `"Update Available — Nesaia <new>"` with current → new version and release notes summary; buttons: `["Update & Relaunch", "Release Notes", "Later"]`.
       - If not inside a `.app` bundle (dev build): sheet `"Update Available — Nesaia <new>"` noting this is a development build; buttons: `["Open Release Page", "Later"]`.
     - `Err(msg)`: sheet `"Unable to Check for Updates"` with friendly error description; buttons: `["Open Releases Page", "Close"]`.
- **Download, Verify, Stage & Swap flow (`Updater::install(state, info, target_app)`):**
  1. Show notice `"Downloading Nesaia <new>…"`.
  2. Background thread:
     - Create temp directory `<tmp>/nesaia-update-<pid>-<ts>`.
     - Download `SHA256SUMS.txt` and `Nesaia-<new>-macos-arm64.zip` via `/usr/bin/curl` (`--proto =https --proto-redir =https --tlsv1.2 --max-time 180`).
     - Compute SHA-256 of downloaded `.zip` via `/usr/bin/shasum -a 256` and compare against `find_sha256(&sums, &info.zip_name)`. Fail and clean temp dir on mismatch.
     - Extract zip via `/usr/bin/ditto -x -k <zip> <stage>/extract`.
     - Validate `<stage>/extract/Nesaia.app`:
       - Executable `Contents/MacOS/nesaia` exists.
       - `Info.plist` has `CFBundleIdentifier == "app.nesaia.browser"` and `CFBundleShortVersionString == info.version.to_string()`.
       - `/usr/bin/codesign --verify --deep --strict <extracted_app>` exits 0.
     - Best-effort `/usr/bin/xattr -dr com.apple.quarantine <extracted_app>`.
     - Check if `target_app`'s parent directory is writable (by creating & removing a temporary probe file).
     - **If writable:**
       - Move `<extracted_app>` onto the same filesystem as `target_app`: `<parent>/.Nesaia.app.new.<pid>` (via `ditto` if cross-device, then remove extracted copy). This guarantees the post-exit swap is atomic and cannot fail due to disk space or cross-volume copies after quitting.
       - Return `InstallReady::SwapAndRelaunch { target_app, staged_app, backup_app, stage_dir }`.
     - **If not writable:**
       - Keep `<stage>/extract/Nesaia.app` and return `InstallReady::ManualReveal { extracted_dir, release_url }`.
  3. Back on main thread:
     - On `SwapAndRelaunch`:
       - Spawn detached `/bin/sh` helper script (`stdin/stdout/stderr` null, `setsid` / detached process group) with positional arguments `(current_pid, target_app, staged_app, backup_app, stage_dir)`:
         - Waits up to 15 seconds for `current_pid` to exit (`kill -0 "$1"`).
         - Moves `target_app` to `backup_app`.
         - Moves `staged_app` to `target_app`. If that fails, restores `backup_app` to `target_app`.
         - Cleans up `backup_app` and `stage_dir`, then runs `/usr/bin/open "$2"`.
       - Calls `NSApplication::sharedApplication(mtm).terminate(None)` so `applicationWillTerminate:` saves all spaces, tabs, history, and shuts down private windows, DevTools, chat, and MCP cleanly.
     - On `ManualReveal`:
       - Shows sheet `"Nesaia <new> Downloaded"` explaining `/Applications` requires manual replacement, with buttons `["Reveal in Finder", "Open Release Page", "Close"]`.
     - On `Err`:
       - Cleans temp dir and shows sheet `"Update Failed"` with error detail and `["Open Release Page", "Close"]`.

## Testing Plan
1. `crates/core/src/updater.rs` unit tests:
   - `Version::parse` & ordering (`0.6.0 < 0.7.0`, `v0.10.0 > v0.9.9`, prereleases rejected, malformed rejected).
   - `parse_latest_release` (newer version with valid assets, up-to-date, draft/prerelease skipped, missing zip, missing `SHA256SUMS.txt`, untrusted host rejected).
   - `find_sha256` & `verify_sha256` (two-space, asterisk, `./` prefix, case-insensitive, wrong length rejected).
   - `format_release_notes` truncation and markdown cleanup.
2. `crates/app/src/updater.rs` unit tests:
   - Real swap script test using fake `Nesaia.app` directories inside a `tempfile::tempdir()` (verifying atomic replacement + cleanup without launching `open`, and rollback when staged path is missing).
   - Directory writability probe test.
3. End-to-end verification:
   - `scripts/check.sh` (fmt, clippy, workspace tests, real-WebKit smoke tests, cargo audit).
   - `scripts/package.sh` produces valid `dist/SHA256SUMS.txt` verified with `shasum -a 256 -c`.
