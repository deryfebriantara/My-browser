# Nesaia

> **Nesaia** (*Νησαίη*, the Greek sea-nymph navigator) — a lightweight, Arc-style web browser for macOS written in Rust (`objc2` + AppKit) on top of native WebKit (`WKWebView`), built for fast browsing and first-class Claude Code & MCP workflows. ~5 MB DMG, automatic tab sleep, isolated Spaces, floating Command Bar (`⌘T`), built-in Chrome-style DevTools, ad blocker, encrypted password vault, Ask Claude panel (Read-Only, Control, and Project modes), and a 32-tool native MCP server.

[![macOS 14+ (Apple Silicon)](https://img.shields.io/badge/macOS-14%2B%20Apple%20Silicon-black?logo=apple)](https://github.com/deryfebriantara/nesaia/releases/latest)
[![Rust 2024](https://img.shields.io/badge/Rust-2024-orange?logo=rust)](Cargo.toml)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)

![Nesaia overview: Arc-style sidebar with Favorites, Pinned, Today, and Spaces](docs/assets/overview.png)

> **Scope & status (v0.7):** macOS 14+ on Apple Silicon only (no Intel, Linux, or Windows). Browser extensions (`WKWebExtension`) are on the roadmap — today Nesaia ships with a built-in ad blocker and encrypted password manager to cover daily essentials. Claude integration is optional and tested with Claude Code `2.1.346`.

## Download

Get the latest DMG from [Releases](https://github.com/deryfebriantara/nesaia/releases/latest), open it, and drag **Nesaia** to **Applications**. Requires macOS 14 or later on Apple Silicon.

Every release DMG, zip, and `SHA256SUMS.txt` is built directly from source by GitHub Actions ([`.github/workflows/ci.yml`](.github/workflows/ci.yml)), including an automated check verifying that debug-only test hooks are stripped from release binaries. Because the app is ad-hoc signed and not yet notarized with an Apple Developer ID, macOS blocks the first launch:
- **macOS 15:** open it once, then click **Open Anyway** in **System Settings > Privacy & Security**.
- **macOS 14:** right-click the app, choose **Open**, then **Open** again.
- Or run `xattr -dr com.apple.quarantine /Applications/Nesaia.app`.
- Prefer not to bypass Gatekeeper? You can [build from source](#build-and-run) locally in a few commands.

Once installed, choose **Nesaia > Check for Updates…** (or search it in the Command Bar `⌘T`) to check GitHub Releases, verify the SHA-256 checksum, replace `Nesaia.app` atomically, and relaunch.

To connect Claude Code to an `/Applications/Nesaia.app` install via MCP (no repo clone required):

```sh
claude mcp add -s user nesaia -- /Applications/Nesaia.app/Contents/MacOS/nesaia --mcp
```

## Features

### Browsing
- **Sidebar and page card:** tabs in a colored sidebar with **Favorites** (icon tiles), **Pinned**, and **Today** sections, real favicons, and the page in a rounded card. Drag tabs between sections, right-click for tab actions, hide the sidebar with ⌘S (it slides in when the pointer rests on the left edge), and resize it by dragging its edge. Closing a pinned or favorite tab unloads it and keeps it in the sidebar (see [`docs/sidebar.md`](docs/sidebar.md)).
- **Spaces with separate logins:** **Personal** and **Work** out of the box, each with its own tabs, favorites, history, color theme, and website data store (separate logins, cookies, and cache). Switch Spaces from the switcher at the bottom of the sidebar, with ⌃1–9, or with ⌘⌥← / ⌘⌥→; create, rename, re-theme, or delete Spaces; and move tabs between Spaces with **Move to Space** (see [`docs/sidebar.md`](docs/sidebar.md)).
- Tabs with keyboard shortcuts (⌘T, ⌘W, ⇧⌘T, ⌘D, ⌘S, ⌘1–9, ⌃⇥, ⌃1–9, ⌘⌥←/→), session restore, back/forward, **Reload Ignoring Cache** (⇧⌘R), and **Clear Website Data** for the active Space.
- **Find in page and per-tab zoom:** floating Find bar (`⌘F`, next/previous with `⌘G` / `⇧⌘G`) with match highlights and count, plus per-tab page zoom (`⌘+` / `⌘-` / `⌘0`, 50%–300%) preserved across tab sleep.
- **Private windows (`⇧⌘N`):** separate windows with a dedicated dark theme, non-persistent website data storage (cookies, cache, and storage discarded when closed), and no history or session state saved to disk.
- **Tab sleep:** background tabs release their WebKit process after 30 minutes unseen, or when more than 5 tabs are awake. When macOS reports memory pressure, all eligible background tabs sleep immediately. Tabs playing media and tabs with unsent typed text (comments, forms, messages — including inside iframes) are kept awake. Scroll position, zoom level, and YouTube playback position are restored on wake.
- **History** (⌘Y) is kept per Space, with per-day grouping, search, and Clear History. URLs are normalized: tracking parameters and fragments are stripped, and reloads, tab wakes, and session restores are not counted as new visits.
- **Command bar (⌘T / ⌘L):** a floating, dark translucent bar centered over the page card (the sidebar address display is non-editable and opens it on click). `⌘T` (or **＋ New Tab**) opens in new-tab mode without creating a blank tab until you confirm; `⌘L` (or clicking the sidebar address display) opens in current-tab mode with the URL pre-selected (`⌘Enter` opens in a new tab). Includes inline completion and grouped sections for **Open Tabs** across Spaces (switching Spaces automatically), active Space **History**, and **Commands** (enabled menu items plus Space and sidebar actions). Nothing you type is sent to a search engine until you press Enter.
- **Ad blocker** compiled from EasyList and EasyPrivacy into WebKit content rules, with a per-site toggle. On YouTube, an isolated content script skips video ads automatically (muting, fast-forwarding, and clicking Skip) without triggering anti-adblock detection.
- **Built-in Developer Tools** (⌥⌘I, ⌥⌘J Console, ⌥⌘C Inspect Element, ⌥⌘E Network, or right-click **Inspect Element**): dockable Bottom/Right panel with interactive DOM tree, live Styles & Box Model editor, Console REPL (`$0`, `await`), Network inspector (Headers, Payload, Preview, Response, Timing, Copy as cURL), plus Safari Web Inspector support (`setInspectable`).
- Downloads go to `~/Downloads`.
- HTTP/3 is disabled by default, because QUIC can collapse on networks that throttle UDP (see [`docs/networking.md`](docs/networking.md)).

### Password manager
- Encrypted vault: Argon2id (256 MiB, 3 passes) protects a random vault key, and entries are encrypted with XChaCha20-Poly1305. The vault file is created with `0600` permissions.
- Offers to save passwords after you log in, including inside iframes. Fill with ⌘\ only when you ask; it never fills automatically. Matching is by exact per-frame origin.
- Capture and fill scripts run in an isolated WebKit content world that page scripts cannot see.
- Auto-locks after 10 minutes idle, on screen lock, and on sleep.
- Copied passwords are marked concealed and cleared from the clipboard after 30 seconds.
- CSV import (Chrome, Safari/Passwords, Firefox, Bitwarden) and CSV export, plus a password generator.

### Claude integration

![Ask Claude panel in Control Mode alongside the active page](docs/assets/ask-claude.png)

- **Ask Claude panel** (⌘J): chat alongside the page using your Claude Code subscription; no API key needed. Starts **Read-Only** by default (reads and screenshots pages without touching tabs or files), with a 1-click **Control Mode** toggle (synced with **Claude > Allow Claude to Interact**) for full browser control (navigate, fill forms, click, hover, keyboard, `run_js`, debug) and **Project Mode** (pick a local folder via `NSOpenPanel` to edit code and run commands alongside the browser). Sign-in happens in a browser tab.
- **MCP server** (`nesaia --mcp`) for Claude Code, with **32 tools**:
  - tabs, navigation, hard reload (`reload_ignoring_cache`), and per-tab zoom (`set_zoom`);
  - page text, element listing, and inspection;
  - human-like page interaction (`click`, `click_at`, `type`, `hover`, `press_key`, `select_option`, `run_js`);
  - screenshots (viewport, full page, single element);
  - device and dark-mode emulation;
  - console and network logs;
  - YouTube control;
  - memory usage;
  - history search;
  - a one-call `check_page` for web development.
- **Client approval:** every program that connects is identified from the kernel (peer PID and executable path) and must be approved once: Always Allow, Allow Once, or Deny.
- Page interaction (`click`, `click_at`, `type`, `hover`, `press_key`, `select_option`, `run_js`) additionally requires **Claude > Allow Claude to Interact** (or the **Control Mode** toggle in Ask Claude).
- **Pick Element for Claude** (⌘⇧E): point at an element on the page, then ask Claude about it.

### More screenshots

| Floating Command Bar (`⌘T` / `⌘L`) | Built-in Developer Tools (`⌥⌘I`) |
|---|---|
| ![Floating Command Bar searching open tabs](docs/assets/command-bar.png) | ![Built-in Chrome-style Developer Tools inspecting the DOM](docs/assets/devtools.png) |

### Memory
Measured via physical footprint (`ri_phys_footprint`, matching Activity Monitor's Memory column) on an Apple Silicon Mac with 16 GB RAM (full methodology, caveats, and YouTube baseline in [`docs/testing/measurements.md`](docs/testing/measurements.md)):

| Scenario | Physical footprint | Notes |
|---|---|---|
| App process (20 tabs, 19 sleeping) | ~29–32 MB | Median of 3 runs; 1 active `WebContent` process |
| Four tabs, before → after 3 tabs sleep | 399 MB → 123 MB | `WebContent` processes drop from 4 → 1 |
| Ad-heavy news page (`detik.com`), blocker off → on | 530 MB → 163 MB | Compiled WebKit content rules from cache |

Because Nesaia uses native AppKit and macOS's built-in WebKit rather than bundling Chromium/Electron, the packaged DMG stays around **~5 MB**.

## Requirements

- macOS 14 or later (developed on macOS 15)
- Rust (stable, via [rustup](https://rustup.rs))
- Xcode Command Line Tools: `xcode-select --install`
- Optional: [Claude Code](https://claude.com/claude-code) (tested with `2.1.346`), for the Ask Claude panel and the MCP server

## Build and run

```sh
scripts/update-filters.sh   # download EasyList/EasyPrivacy and compile the ad-block rules (first time and occasionally)
scripts/run.sh              # build a release bundle into dist/Nesaia.app and open it
```

`scripts/bundle.sh` only builds `dist/Nesaia.app`, which is ad-hoc signed. `scripts/package.sh` wraps it into a DMG, a zip, and `SHA256SUMS.txt` in `dist/`.

Releases are built by CI: bump `CFBundleShortVersionString` (and the `CFBundleVersion` build number) in `resources/Info.plist` and the workspace `version` in `Cargo.toml`, run `cargo update --workspace --offline`, commit, then push a matching tag (for example `git tag -a v0.2.0 -m v0.2.0 && git push origin v0.2.0`). The workflow checks, builds, and publishes the DMG and zip on the Releases page.

To register the MCP server from a local source build:

```sh
scripts/install-mcp.sh      # adds dist/Nesaia.app to Claude Code (user scope); start a new session afterwards
```

## Development

```sh
scripts/check.sh            # rustfmt, clippy -D warnings, all tests (including a real-WebKit smoke test), cargo audit
scripts/check.sh --quick    # format + clippy only
git config core.hooksPath .githooks   # run the quick check before every commit
```

| Crate | Purpose |
|---|---|
| `crates/core` | Browser logic without macOS dependencies: tabs and sidebar sections, tab sleep, history, suggestions, themes, favicon cache, `spaces.json`, settings, control protocol |
| `crates/engine-webkit` | `Engine`/`Page` implementation on `WKWebView` |
| `crates/app` | AppKit application: window, sidebar, page card, menus, command bar, favicons, panels, dialogs, control socket |
| `crates/mcp` | MCP server that relays tools to the browser's control socket |
| `crates/vault` | Encrypted password vault |
| `crates/memtool`, `crates/blocklist-gen` | Memory measurement and ad-block rule generator |

Settings live in `~/Library/Application Support/nesaia/settings.json` (existing `my-browser` data is migrated automatically on first launch). Quit the browser before editing that file. See [`docs/development.md`](docs/development.md) for testing conventions and debug-only test hooks.

### Documentation
- [`docs/sidebar.md`](docs/sidebar.md): sidebar, Spaces, command bar, sections, favicons, and where tabs are saved
- [`docs/tab-sleep.md`](docs/tab-sleep.md): tab sleep
- [`docs/history.md`](docs/history.md): history and address bar suggestions
- [`docs/password.md`](docs/password.md): password manager
- [`docs/ask-claude.md`](docs/ask-claude.md): Ask Claude panel
- [`docs/mcp.md`](docs/mcp.md): MCP server and client approval
- [`docs/networking.md`](docs/networking.md): why HTTP/3 is disabled
- [`docs/development.md`](docs/development.md): development, tests, and debug hooks
- [`docs/testing/manual-checklist.md`](docs/testing/manual-checklist.md): manual test checklist
- [`docs/testing/measurements.md`](docs/testing/measurements.md): memory measurements

[`docs/superpowers/`](docs/superpowers/) holds design specs and implementation plans: the original ones (Indonesian, historical), the [sidebar redesign spec](docs/superpowers/specs/2026-11-26-arc-style-redesign-design.md), the [DevTools spec](docs/superpowers/specs/2026-12-11-devtools-design.md), and the [Ask Claude Agent Mode spec](docs/superpowers/specs/2026-12-12-ask-claude-agent-mode-design.md).

## Roadmap

**Done** (sidebar redesign, see the [spec](docs/superpowers/specs/2026-11-26-arc-style-redesign-design.md))
- [x] Sidebar, page card, favorites, pinned tabs, favicons
- [x] Spaces (Work and Personal) with separate logins
- [x] Command bar (⌘T)

**Then**
- [x] Reload Ignoring Cache (⇧⌘R) and Clear Website Data
- [x] Find in page and zoom
- [x] Autofill and unsent-text protection inside iframes
- [x] Private window (no history, non-persistent storage)

**Later**
- [ ] Chrome/Safari web extensions via WebKit's `WKWebExtension` API (macOS 15.4+)
- [ ] Touch ID unlock for the password vault through the Secure Enclave (requires an Apple Developer certificate)
- [ ] Developer ID signing, notarization, and auto-update for distribution
- [ ] Passkeys
- [ ] Sync across devices

**Ideas**
- [x] Project mode for the Ask Claude panel (work with local files)
- [ ] Per-site settings (blocker, HTTP/3, permissions) in one place

## Security notes

- Page content is treated as untrusted input for Claude. Ask Claude starts **Read-Only** at every launch (enforced in both Claude CLI flags and the browser host), and external MCP clients need explicit approval.
- **Control Mode** (`Claude > Allow Claude to Interact`) and **Project Mode** (picking a local project folder) are off at every launch and require explicit user opt-in; turning Control Mode off stops an active turn immediately.
- `run_js` is refused on pages with a filled password field, and no tool exposes the password vault.
- Debug-only test hooks are compiled out of release builds.

## License

[MIT](LICENSE) © 2026 Dery Febriantara

The bundled ad-blocking rules are generated from [EasyList and EasyPrivacy](https://easylist.to) (GPLv3 / CC BY-SA 3.0); they are downloaded at build time and are not stored in this repository.
