# Built-in Chrome-Style Developer Tools (Elements, Console, Network)

Status: approved (2026-12-11).

## Goal

Add a Chrome-inspired Developer Tools panel directly inside `my-browser` for inspecting DOM elements and styles, running JavaScript and viewing console logs, and inspecting network requests (headers, payload, preview, response, timing, Copy as cURL), while also enabling Safari Web Inspector (`WKWebView::setInspectable(true)`) for advanced debugging.

## Non-Goals

- No private Apple/WebKit SPIs (such as `_inspector` or undocumented `WKPreferences` keys).
- No JS step-debugger/breakpoints or raw HTTP wire-tap proxy inside `my-browser` (use Safari Web Inspector via `setInspectable(true)` for those).
- No persistence of captured network bodies or console logs to disk; all captured data lives strictly in RAM per document and is discarded on navigation (unless Preserve Log is toggled in the open DevTools session) or tab close.
- No weakening of Claude MCP privacy: `page_scripts::network_log` continues to omit request/response bodies and headers on non-local origins.

## Architecture Overview

Four clean layers matching `my-browser`'s existing crate boundaries:

1. **Core instrumentation & settings (`crates/core`):**
   - `dev_capture.js` (injected at `AtDocumentStart` in main frame): extends `window.__mbDev` to record structured console entries (`log`, `info`, `warn`, `error`, `debug`, `table`, `dir`, `clear`, `error`, `unhandledrejection`) and full `fetch` / `XMLHttpRequest` / `navigator.sendBeacon` metadata (method, URL, status, status text, request/response headers, request body/payload, response body, size, timing) in RAM across all origins with strict bounds (`MAX_LOGS = 300`, `MAX_NET = 200`, `MAX_BODY = 65_536`).
   - `page_scripts.rs`: updates `network_log` so MCP continues to expose `body` only on local origins (`d.local`), stripping `req_headers`, `req_body`, `res_headers`, and `body` for non-local sites.
   - `devtools_scripts.rs`: generates page-side JavaScript helpers for:
     - Incremental polling (`poll_updates(since_log_seq, since_net_seq, include_resources)`) returning only new/updated console & network entries plus `PerformanceResourceTiming` static assets.
     - Lazy DOM tree inspection via `window.__mbDevDom` (`WeakMap` node-to-ID registry — never mutates page DOM attributes): `dom_root()`, `dom_children(node_id)`, `dom_search(query)`, `dom_inspect_node(node_id)` (inline styles, matched same-origin CSS rules, computed styles, box model metrics, attributes, selector), `dom_inspect_at(x, y)` (for right-click Inspect Element), `dom_highlight(node_id | null)` (Chrome-style content/padding/margin overlay), `dom_start_picker()` / `dom_stop_picker()`, `dom_set_style(node_id, prop, value)`, `dom_set_attribute(node_id, name, value)`, `dom_set_text(node_id, text)`, `dom_delete_node(node_id)`, and `dom_outer_html(node_id)`.
     - Interactive Console REPL (`console_eval(code)`) executed via `Page::evaluate_async` with `$0` bound to the currently selected Elements node, `$()`/`$$()` fallback helpers, `await` support, and expandable value serialization.
   - `settings.rs`: adds `devtools_dock: DevToolsDock` (`Bottom` | `Right`, default `Bottom`), `devtools_height: f64` (default `300.0`), `devtools_width: f64` (default `420.0`), and `web_inspector_enabled: bool` (default `true`).
   - `engine.rs`: adds `PageEvent::InspectElementAt { x: f64, y: f64 }` and `Engine::set_inspectable(&self, enabled: bool)` (or passes `inspectable: bool` into `WebKitEngine::new`).

2. **WebKit engine (`crates/engine-webkit`):**
   - `page.rs`: introduces a minimal `WKWebView` subclass `MBWebView` overriding `willOpenMenu:withEvent:` to append a separator and **"Inspect Element"** `NSMenuItem` to the page's native context menu. Selecting it computes CSS viewport coordinates `(x, y)` relative to the top-left of the webview and emits `PageEvent::InspectElementAt { x, y }`.
   - `page.rs`: calls `webview.setInspectable(inspectable)` in both debug and release builds (controlled by `Settings::web_inspector_enabled`, default `true`).
   - Reuses `PanelView` (isolated non-persistent `WKWebView` with JSON bridge `mb` ↔ `window.mbReceive`) for rendering the DevTools UI.

3. **Window layout & resize handle (`crates/app/src/layout.rs`, `paint.rs`, `window.rs`):**
   - `layout.rs`: extends `Frames` with `pub devtools: Option<Frame>` and accepts `devtools: Option<(DevToolsDock, f64)>`.
     - **Dock Bottom:** splits the central card area vertically into top `card` (min height `180 pt`) and bottom `devtools` (clamped `160..=window_h - 200`), separated by `INSET` (`8 pt`). Ask Claude `panel` on the right can remain open simultaneously.
     - **Dock Right:** places `devtools` on the right (clamped `280..=window_w - SIDEBAR_MIN - CARD_MIN`), with `card` on the left. Opening DevTools in Right mode closes Ask Claude (and opening Ask Claude switches/closes Right-docked DevTools) so the page card stays readable.
   - `paint.rs`: extends `DragHandle` with orientation (`horizontal` for sidebar/right-docked DevTools, `vertical` for bottom-docked DevTools using `resizeUpDownCursor()`).
   - `window.rs`: adds `devtools_card: Card` and `devtools_handle: DragHandle`, managed cleanly via `Ui::set_devtools(...)`, `Ui::set_devtools_dock(...)`, and `Ui::set_devtools_size(...)`.

4. **DevTools controller, UI, menus & lifecycle (`crates/app`):**
   - `devtools.rs` + `devtools_panel.html`:
     - Chrome-inspired native-feeling UI supporting macOS Dark & Light appearances via CSS `prefers-color-scheme`.
     - **Toolbar:** Element Picker toggle (`⌥⌘C`), tabs (`Elements`, `Console` with error/warn counters, `Network` with request count), Dock Bottom/Right toggle, Close button.
     - **Elements tab:** collapsible DOM tree, DOM search, breadcrumb bar, hover highlight synced to page, Styles pane (inline style live editor + property toggle + matched same-origin CSS rules + visual Box Model), Computed styles pane with filter, and node actions (Edit attribute, Copy selector, Copy outerHTML, Delete).
     - **Console tab:** level filters (`All`, `Errors`, `Warnings`, `Info`, `Logs`), text filter, Clear, Preserve Log, expandable object/array values, stack traces, and multi-line REPL prompt (`Enter` run, `Shift+Enter` newline, `↑`/`↓` history, `$0` bound to selected element).
     - **Network tab:** type filters (`All`, `Fetch/XHR`, `JS`, `CSS`, `Img`, `Font`, `Other`), text filter, Preserve Log, Clear, sortable/scrollable table (`Name`, `Status`, `Method`, `Type`, `Size`, `Time`), and split Detail Drawer (`Headers`, `Payload`, `Preview` JSON tree, `Response`, `Timing`, `Copy as cURL`, `Copy Response`).
   - `menu.rs` & `actions.rs`: adds a **Developer** submenu under **View** (or top-level **Developer** items in **View**):
     - `Toggle Developer Tools` (`⌥⌘I`)
     - `JavaScript Console` (`⌥⌘J`)
     - `Inspect Element` (`⌥⌘C`)
     - `Network Inspector` (`⌥⌘E`)
   - `state.rs`:
     - Routes `PageEvent::InspectElementAt { x, y }` to open DevTools on `Elements` and inspect the clicked node.
     - Syncs active tab switches, Space switches, and `LoadFinished` events to DevTools (auto-reset unless Preserve Log is enabled, shows empty state on blank tabs).
     - Runs a lightweight 250 ms polling timer strictly while the DevTools panel is open; stops the timer and removes any page highlight/picker overlay immediately when DevTools closes.

## Security & Privacy Considerations

- **No page-world `WKScriptMessageHandler`:** pages cannot send arbitrary messages to the browser host. DevTools pulls snapshots/deltas using `Page::evaluate` only while open.
- **No disk persistence:** captured network headers, payloads, response bodies, and console logs are never written to disk.
- **MCP privacy unchanged:** `page_scripts::network_log` continues to withhold `req_headers`, `req_body`, `res_headers`, and `body` for non-local hosts.
- **Zero overhead when closed:** no DevTools `PanelView` or timer exists until opened; closing destroys the `PanelView` (releasing its WebContent process).

## Verification Plan

1. **Unit tests (`crates/core`, `crates/app`):**
   - `settings.rs`: defaults and round-trip persistence for `devtools_dock`, `devtools_height`, `devtools_width`, `web_inspector_enabled`.
   - `layout.rs`: Bottom dock (with & without Ask Claude), Right dock, clamping on narrow/short windows, Hidden/Overlay sidebar compatibility.
   - `devtools_scripts.rs` & `page_scripts.rs`: escaping, parameter validation, and MCP `network_log` redaction of non-local bodies/headers.
2. **Real-WebKit integration tests (`crates/engine-webkit/tests/smoke.rs`):**
   - `dev_capture.js` captures console logs/errors and `fetch`/`XHR` headers, payload, and response body on a loaded HTML page.
   - `devtools_scripts` serializes DOM tree, resolves `dom_inspect_at(x, y)`, edits inline style live, and evaluates Console REPL with `$0`.
   - `WKWebView::isInspectable()` returns `true` when enabled.
3. **Workspace check (`scripts/check.sh`):**
   - `cargo fmt --all -- --check`
   - `cargo clippy --workspace --all-targets --locked -- -D warnings`
   - `cargo test --workspace --locked`
   - `cargo audit`
