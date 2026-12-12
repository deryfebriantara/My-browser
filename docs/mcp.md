# Controlling Nesaia from Claude Code (MCP)

Claude Code can view and manage tabs, read pages, take screenshots, debug console/network issues, and (with permission) interact with pages like a human in Nesaia through **32 MCP tools**.

## Installation

If you installed Nesaia from the DMG into `/Applications`:

```sh
claude mcp add -s user nesaia -- /Applications/Nesaia.app/Contents/MacOS/nesaia --mcp
```

If you built from source:

```sh
scripts/install-mcp.sh                 # ~/.claude profile
scripts/install-mcp.sh ~/.claude-work  # another profile
```

This registers `nesaia --mcp` as a user-scope MCP server. Start a new Claude Code session so its tools appear (check with `/mcp`). If the browser is not running when a tool is called, the MCP server opens it automatically.

## How it works

```
Claude Code ──stdio JSON-RPC──▶ nesaia --mcp ──control.sock──▶ Nesaia (window)
```

- `nesaia --mcp` is the same binary in windowless mode (crate `crates/mcp`).
- The browser listens on `~/Library/Application Support/nesaia/control.sock` (mode `0600`, same user only; `MYBROWSER_DATA_DIR` overrides the data directory). There is no network port.
- The protocol between the two: `crates/core/src/control.rs`, one JSON line per request (`#[serde(deny_unknown_fields)]`).

## Tools (32 total)

| Tool | Purpose | Needs interaction permission |
|---|---|---|
| `list_tabs`, `open_tab`, `close_tab`, `activate_tab` | Manage tabs across all Spaces (tab IDs are unique across Spaces). `list_tabs` returns every Space's tabs with each tab's `space` (Space name) and sidebar section (`kind`: `favorite`, `pinned`, `today`). `open_tab` accepts an optional `space` name (defaults to the active Space) and opens the tab at the top of Today. `activate_tab` switches to the tab's Space automatically if it is in another Space. `close_tab` on a favorite or pinned tab unloads it instead of removing it | No |
| `navigate`, `go_back`, `go_forward`, `reload` | Navigation, waits for the page to finish loading | No |
| `reload_ignoring_cache` | Hard-reload a tab from origin (`WKWebView::reloadFromOrigin`), bypassing cache and waiting for load to finish | No |
| `set_zoom` | Set or step per-tab page zoom (`factor`: `0.5`–`3.0`, or `action`: `in`, `out`, `reset`); preserved across tab sleep | No |
| `sleep_tab`, `memory_usage` | Put a tab to sleep, inspect browser and per-tab memory usage | No |
| `search_history` | Search visited pages across all Spaces by default, or one Space with the optional `space` name. Each result includes `space`, URL, title, last visit time, and visit count (see `docs/history.md`) | No |
| `read_page`, `list_elements`, `scroll` | Read page text, list numbered interactive elements, scroll (`up`, `down`, `top`, `bottom`) | No |
| `screenshot` | The active tab's screen; `full_page` for the whole page (split every 1600 px, max 6 images); `selector` for one element (small elements are scaled up 2x) | No |
| `emulate` | Emulate a phone (390×844 + iPhone user agent), tablet (820×1180), desktop (1440×900), custom size (`200`–`3840`), dark/light mode; `device=reset` to go back | No |
| `get_selection` | The element you pointed at through **Claude > Pick Element for Claude**: selector, style, HTML, and its image | No |
| `check_page` | One call: reload (or open a url), wait, console errors, failed requests, screenshot | No |
| `youtube` | Status, play, pause, seek, playback rate | No |
| `console_logs` | Console entries, uncaught errors (source and stack), rejected promises | No |
| `network_log` | fetch/XHR requests: status, duration, error; response bodies for local sites | No |
| `wait_for` | Wait for an element or text to appear, become visible, or disappear | No |
| `inspect_element` | Position, size, computed style, outerHTML of one element | No |
| `click`, `type`, `run_js` | Click a numbered element, fill input/textarea (optionally submit), or run JavaScript (`run_js` awaits Promises) | **Yes** |
| `hover` | Hover over a numbered `element` or CSS `selector` (scrolls into view and dispatches pointer/mouse hover events to open menus or tooltips) | **Yes** |
| `press_key` | Send a keyboard key (`Enter`, `Escape`, `Tab`, `Backspace`, `Space`, arrow keys, characters) with optional `modifiers` (`meta`/`cmd`, `ctrl`, `alt`, `shift`) to a numbered `element` or active element | **Yes** |
| `select_option` | Pick a `<select>` option by `value` or `label`, or set/toggle `<input type="checkbox">` / `radio` and dispatch `input` + `change` | **Yes** |
| `click_at` | Click at viewport coordinates `(x, y)` with `button` (`left`, `middle`, `right`) and optional `double: true` (`dblclick` / `contextmenu`) | **Yes** |

## Building a website with Claude

Ask Claude to build or fix a website, for example "build a coffee shop landing page, run it, and check it in the browser" (either from Claude Code in Terminal or directly inside Nesaia's [Ask Claude panel](ask-claude.md) in **Project Mode**). The flow Claude follows:

1. Write the code and run a local server (`npm run dev`, `python3 -m http.server`, and the like).
2. `navigate` to `http://localhost:<port>`.
3. After every change: `check_page` (or `reload_ignoring_cache` when bypassing cached assets). `check_page` does the same as `reload` followed by `console_logs` (warn and error), `network_log` (`failed_only`), and `screenshot`, in one call. For pages that load data later, set `wait_for` to the selector to wait for.
4. Interactive flows: `list_elements` followed by `click`, `type`, `hover`, `select_option`, `press_key`, or `click_at`.
5. Other screen sizes and zoom: `emulate` with `device=mobile` or `tablet`, `color_scheme=dark`, or `set_zoom`. When done, `emulate device=reset`. You see the change in the window: the page appears phone-width at the top center. If Claude forgets to reset it, use the **Claude > Reset Device Emulation** menu.
6. Visual details: `screenshot` with `selector`, `full_page`, or `inspect_element`.

### Pointing out an element to Claude

Instead of describing "the orange button below the heading", choose **Claude > Pick Element for Claude** (⌘⇧E). The element under the cursor is highlighted; click the element you mean (Esc to cancel). This click is not passed to the page, so buttons and links do not fire. Then just tell Claude, for example "make the element I selected bigger". Claude calls `get_selection` and receives a unique selector, the text, position, computed style, outerHTML, and a cropped image of that element.

### Screenshot notes

A regular screenshot is a capture of the active tab's screen, including video. `full_page`, `selector`, and `get_selection` images are re-rendered from the page through WebKit PDF, so off-screen parts are drawn too and they work for background tabs. Video and WebGL canvases can appear blank in this kind of image, and lazy-loaded images below the fold may not have loaded yet.

The console and network recorders are installed at the start of every page and are capped (300 console entries, 200 requests). Response bodies are stored only for local sites (`localhost`, local IPs, `.local`, `.test`, `file:`), because response bodies from real sites can contain personal data. The engine is WebKit, so the results also show how the page behaves in Safari.

## Program permissions (MCP auth)

The control socket can only be opened by the same macOS user. That means any program you run, so every external program must also be allowed first.

- When a program connects for the first time, Nesaia comes to the front and asks: "Allow Claude Code to control Nesaia?". The dialog shows the program's location, pid, and working folder, so you can tell which Claude Code session is asking. The choices:
  - **Always Allow:** the program's location is saved in `mcp_allowed_clients` in `settings.json`.
  - **Allow Once:** applies until that connection closes.
  - **Deny:** applies until the browser is closed. Deny is the default button (Return), so a dialog that appears while you are typing elsewhere never grants access by accident.
- The first request waits up to 35 seconds for your answer. If you answer after that, the answer still applies to subsequent requests.
- **Identity comes from the kernel**, not from what the program claims. The socket peer's pid points to `nesaia --mcp`, and the parent of that process (for example `claude`) is treated as the one requesting access. A foreign program that runs `nesaia --mcp` itself shows up under its own name.
- **Programs updated while still running.** Claude Code updates itself in the background. After that, the kernel can no longer return the file path for a session that is already running (`proc_pidpath` fails). As a fallback, the browser uses the path the program was launched from (`KERN_PROCARGS2`, symlinks resolved), provided the program file actually exists at that path (`crates/app/src/procinfo.rs`). If it still cannot be identified, the program receives an error message suggesting it restart its session, rather than a connection that silently drops.
- **The Ask Claude panel** is identified by process ancestry (its Claude process is a child of this browser), so it is not asked for client approval. At launch, the browser enforces read-only mode on the panel as a second layer on top of its CLI tool list; turning on **Control Mode** in the panel header (synced with **Claude > Allow Claude to Interact**) unlocks all 32 browser tools for the panel (see [`docs/ask-claude.md`](ask-claude.md)).
- Allowed programs can read history through `search_history`, and the dialog text mentions this. Programs allowed before this tool existed are not asked again.
- The **Claude > Revoke MCP Client Access** menu removes all permissions; every program will be asked again.
- Permissions are stored per program location. After Claude Code is updated to a different location (for example when the Node version in nvm changes), you will be asked once more.

## Interaction permission & security invariants

`click`, `click_at`, `type`, `hover`, `press_key`, `select_option`, and `run_js` only run after **Claude > Allow Claude to Interact** (or the **Control Mode** toggle in the Ask Claude panel) is turned on. This permission is always OFF when the browser opens. While it is on, the page card has an orange outline, the sidebar shows a **"Claude can interact"** pill with a **Turn Off** button, the window title carries the same marker, and every Claude action appears as a short notice at the top of the page card.

Permanent safeguards (always enforced, even while interaction is on):
- **Untrusted page content:** your logins live in this browser, and page text Claude reads can contain malicious instructions.
- **Password field protection:** `run_js` is refused on pages with a filled password field, and password input values are never returned by `list_elements`.
- **Vault isolation:** no MCP tool can read, unlock, or autofill credentials from the password vault.
