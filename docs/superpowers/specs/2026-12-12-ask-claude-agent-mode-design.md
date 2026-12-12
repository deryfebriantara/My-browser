# Ask Claude Agent Mode, Project Mode & Human-Like Browser Tools

Status: approved (2026-12-12).

## Goal

Upgrade Nesaia's built-in **Ask Claude** panel (`⌘J`) from a strictly read-only Q&A sidebar into a safe, opt-in browser and coding agent with three explicit permission tiers — **Read-Only** (default), **Control Mode**, and **Project Mode** — and expand the Nesaia MCP server from 26 to **32 tools** with 6 human-like browser actions (`hover`, `press_key`, `select_option`, `click_at`, `reload_ignoring_cache`, `set_zoom`).

## Non-Goals

- No auto-enabling Control Mode or Project Mode across app restarts; every browser launch starts in Read-Only mode with `Allow Claude to Interact` turned off.
- No persistence of `project_dir` across app restarts (folder selection is session-scoped via native `NSOpenPanel`).
- No arbitrary filesystem or shell access outside explicit Project Mode opt-in.
- No access to the password vault or filled password fields by any MCP tool or panel mode.
- No weakening of the Ask Claude panel's CSP (`default-src 'none'`) or external MCP client kernel-identity approval.

## Three Modes in the Ask Claude Panel

| Mode | Trigger | Browser Tools | Local Claude Code Tools | Working Directory |
|---|---|---|---|---|
| **Read-Only** (default) | Active at every launch | 13 `READ_ONLY_TOOLS` (`list_tabs`, `read_page`, `list_elements`, `scroll`, `screenshot`, `youtube`, `memory_usage`, `console_logs`, `network_log`, `wait_for`, `inspect_element`, `get_selection`, `search_history`) | None (`--tools ""`) | Default (no `--add-dir`) |
| **Control Mode** | 1-click toggle pill in panel header **or** `Claude > Allow Claude to Interact` | All 32 `ALL_BROWSER_TOOLS` | None (`--tools ""`) | Default (no `--add-dir`) |
| **Project Mode** | Control Mode ON **+** local folder picked via `NSOpenPanel` (`📁 Project`) | All 32 `ALL_BROWSER_TOOLS` | `Read`, `Edit`, `Write`, `Glob`, `Grep`, `Bash` | Chosen project directory (`--add-dir <dir>` + process `current_dir`) |

### Mode Synchronization & Lifecycle

1. **Single source of truth (`AppState::claude_interact`):**
   - Clicking the **Control Mode** pill (`Read-only` ↔ `Control ON`) in `chat_panel.html` sends `toggle_control` to `Chat`, which calls `state.toggle_claude_interact()`.
   - Toggling `Claude > Allow Claude to Interact` in the menu bar or clicking **Turn Off** on the sidebar's "Claude can interact" pill calls `Chat::sync_mode(state)`.
   - While Control Mode is ON, the page card displays the warm orange outline, the sidebar shows the **"Claude can interact"** pill with a **Turn Off** button, the window title carries the marker, and every interaction shows a brief notice banner over the page card.
2. **Project folder picker (`NSOpenPanel`):**
   - Clicking `📁 Project` in the panel header sends `pick_project`, opening a native macOS `NSOpenPanel` (`canChooseDirectories = true`, `canChooseFiles = false`, `allowsMultipleSelection = false`).
   - Selecting a folder stores `PathBuf` in `Chat::project_dir` and displays `📁 <folder-name>` with a `×` detach button (`clear_project`).
   - If Control Mode is OFF when a folder is selected, `launch_args` ignores `project_dir` (staying strictly Read-Only) and the UI indicates the folder activates once Control Mode is turned ON.
3. **Seamless process restart with `--resume`:**
   - Because Claude Code reads `--tools`, `--allowedTools`, `--add-dir`, `--append-system-prompt`, and working directory at process startup, changing Control Mode or attaching/detaching a project folder stops the running `claude` process while preserving `session_id` so the next message continues the same conversation via `--resume`.
   - If the user turns **Control Mode OFF** while Claude is mid-turn (`busy == true`), the `claude` process is killed immediately and the turn ends right away.

## 6 New Browser MCP Tools (32 Total)

All 6 additions are defined in `crates/core/src/control.rs` (`ControlRequest` with `#[serde(tag = "cmd", rename_all = "snake_case", deny_unknown_fields)]`), exposed in `crates/mcp/src/tools.rs` & `server.rs`, dispatched in `crates/app/src/control.rs`, and labelled in `browser_core::claude_chat::tool_label`:

| Tool | Parameters | `needs_interaction` | `is_read_only` | Behavior |
|---|---|---|---|---|
| `hover` | `element?: u32`, `selector?: string`, `tab_id?: u64` | **Yes** | No | Scrolls target (`[data-mb-ref="N"]` or CSS selector) into view and dispatches `pointerover`, `pointerenter`, `mouseover`, `mouseenter`, `mousemove` at element center to reveal hover menus/tooltips. |
| `press_key` | `key: string`, `modifiers?: string[]` (`meta`/`cmd`, `ctrl`/`control`, `alt`/`option`, `shift`), `element?: u32`, `tab_id?: u64` | **Yes** | No | Focuses target element (or active element / `document.body`), maps key/code/keyCode, dispatches `keydown`, `keypress` (printable/`Enter`), `keyup`, and triggers `form.requestSubmit()` for un-prevented `Enter` in inputs. |
| `select_option` | `element: u32`, `value?: string`, `label?: string`, `tab_id?: u64` | **Yes** | No | Selects `<select>` option by `value` or `label` (exact match, then case-insensitive trimmed) or toggles/sets `<input type="checkbox">` / `radio` `checked`, dispatching `input` and `change`. |
| `click_at` | `x: f64`, `y: f64`, `button?: "left"\|"middle"\|"right"`, `double?: bool`, `tab_id?: u64` | **Yes** | No | Validates finite viewport coordinates, resolves `document.elementFromPoint(x, y)`, focuses if focusable, dispatches pointer/mouse events (`dblclick` when `double`, `contextmenu` when `"right"`). |
| `reload_ignoring_cache` | `tab_id?: u64` | No | No | Hard-reloads the tab from origin (`WKWebView::reloadFromOrigin`, waking if asleep) via `Browser::reload_ignoring_cache_in`. |
| `set_zoom` | `factor?: f64` (`0.5`–`3.0`), `action?: "in"\|"out"\|"reset"`, `tab_id?: u64` | No | No | Sets or steps per-tab page zoom (`0.5`–`3.0`, clamped and persisted across tab sleep) via `Browser::set_zoom_in` / `zoom_in_tab` / `zoom_out_tab` / `zoom_reset_tab`. |

MCP wait semantics (`crates/mcp/src/server.rs`):
- `reload_ignoring_cache` → `Wait::Load`
- `click_at`, `press_key`, `select_option` → `Wait::Maybe`
- `hover`, `set_zoom` → `Wait::None`

## Two-Layer Security Enforcement

Page content, DOM text, console logs, and network responses are untrusted input that can carry prompt-injection payloads. Security is enforced independently at two layers so neither layer alone is a single point of failure:

### Layer 1: Claude CLI Launch Flags (`crates/core/src/claude_chat.rs`)
- Every launch includes `--strict-mcp-config`, `--permission-prompts none`, `--disable-slash-commands`, and `--setting-sources ""`, so Claude can never silently load external MCP servers, user settings, or unapproved tools.
- **Read-Only:** `--tools ""`, `--allowedTools` restricted to the 13 `mcp__nesaia__*` read-only tools, no `--add-dir`, `SYSTEM_PROMPT`.
- **Control Mode:** `--tools ""`, `--allowedTools` = 32 `mcp__nesaia__*` tools, no `--add-dir`, `CONTROL_SYSTEM_PROMPT` with explicit prompt-injection warning and no local filesystem/terminal access.
- **Project Mode:** `--tools "Read,Edit,Write,Glob,Grep,Bash"`, `--allowedTools` = 32 `mcp__nesaia__*` tools + 6 `PROJECT_LOCAL_TOOLS`, `--add-dir <project_dir>`, process `current_dir` set to `<project_dir>`, and `PROJECT_SYSTEM_PROMPT` with a strict prompt-injection warning against running local commands or leaking project secrets from web content.
- `launch_args` enforces that `project_dir` is ignored whenever `control_mode == false`.

### Layer 2: Rust Host Enforcement (`crates/app/src/control.rs`)
- The browser identifies the Ask Claude panel by kernel process ancestry (`ClientKind::Panel`).
- Whenever `state.claude_interact` is `false`, `ClientKind::Panel` is rejected on any request where `!request.is_read_only()` with an error instructing Claude to ask the user to enable Control Mode.
- Whenever `state.claude_interact` is `false`, any client (external MCP or panel) is rejected on `request.needs_interaction()` (`click`, `click_at`, `type`, `hover`, `press_key`, `select_option`, `run_js`).
- `ControlRequest` uses `#[serde(deny_unknown_fields)]`, rejecting malformed or unexpected parameters at deserialization.
- All JavaScript generated in `crates/core/src/page_scripts.rs` escapes string arguments via `js_string` and validates numeric coordinates, buttons, and modifiers.

## Permanent Security Invariants

These invariants hold across **all** modes (including Control Mode, Project Mode, and external MCP clients):

1. **`run_js` password-field guard:** `run_js` is refused on pages that contain a filled `<input type="password">` field, and `list_elements` never exposes password input values.
2. **Password vault isolation:** No MCP tool or panel capability can read, list, unlock, or autofill credentials from `crates/vault`.
3. **Instant user override:** The **Stop** button / `Esc` kills the active `claude` child process immediately; turning **Control Mode** OFF mid-turn kills the process and blocks further control commands immediately at `control.rs`.
4. **Locked-down panel webview:** `chat_panel.html` runs in an isolated non-persistent `PanelView` with CSP `default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; img-src data:` and opens answer links in regular browser tabs.
5. **No network body leakage:** `network_log` continues to expose response bodies only for local origins (`localhost`, local IPs, `.local`, `.test`, `file:`).

## Verification Plan

1. **Core unit tests (`nesaia-core`):** 3-mode `launch_args` isolation (including ignoring `project_dir` when `control_mode == false`), `tool_label` coverage for all 32 browser + 6 local tools, `ControlRequest` parsing/`needs_interaction`/`is_read_only`, `page_scripts` escaping and behavior, and per-tab `Browser` reload/zoom helpers.
2. **MCP unit tests (`nesaia-mcp`):** exact parity between `tools::list()` (32 tools) and `ALL_BROWSER_TOOLS`, valid `ControlRequest` mapping, and `wait_kind` classification.
3. **App tests (`nesaia`):** panel host enforcement, Control Mode bidirectional sync with `Allow Claude to Interact`, and Project Mode state transitions.
4. **Real-WebKit smoke test (`crates/engine-webkit/tests/smoke.rs`):** end-to-end verification of `hover`, `press_key`, `select_option` (dropdown + checkbox), and `click_at` (left, double, right, and non-finite error) in a live `WKWebView`.
5. **Full workspace gate (`scripts/check.sh`):** `rustfmt`, `clippy --workspace --all-targets -D warnings`, workspace tests, `cargo audit`, and release-build debug-hook absence check.
