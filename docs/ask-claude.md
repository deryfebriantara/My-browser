# Ask Claude: chat and agent beside the page

A chat panel on the right side of the window for asking about the page you have open, controlling the browser like a human, or working on a local codebase alongside the live preview. Answers come from Claude Code on your Mac, so they use your existing Claude subscription quota with no API key.

## How to use

- Open the panel with the ✦ button at the top right of the sidebar, the **Claude > Ask Claude** menu, or ⌘J. Close it the same way.
- Type a question or task and press Enter (Shift+Enter for a new line). The **Stop** button or Esc kills the active turn immediately.
- **New** starts a new conversation.
- Every prompt automatically carries the title and URL of the active tab, so "this page" always means the tab you are looking at.
- To ask about or modify one element: pick the element first with **Claude > Pick Element for Claude** (⌘⇧E), then ask "explain the element I picked" or "fix the spacing on the element I picked".

## Three modes

Ask Claude supports three explicit permission levels, controlled directly from the panel header:

### 1. Read-Only (default at every launch)
- **Can:** use Nesaia's 13 read-only browser tools (`list_tabs`, `read_page`, `list_elements`, `scroll`, `screenshot`, `youtube`, `memory_usage`, `console_logs`, `network_log`, `wait_for`, `inspect_element`, `get_selection`, `search_history`).
- **Cannot:** open or close tabs, navigate, click, hover, press keys, select options, type, run JavaScript, change zoom, touch local files, or run terminal commands.

### 2. Control Mode (1-click toggle)
- Click the **Read-only** pill in the panel header to switch to **Control ON** (warm orange indicator). This toggle is synchronized bidirectionally with **Claude > Allow Claude to Interact** and the sidebar's **"Claude can interact"** pill.
- **Can:** use all **32 Nesaia browser MCP tools** — navigation (`open_tab`, `navigate`, `go_back`, `go_forward`, `reload`, `reload_ignoring_cache`, `close_tab`, `activate_tab`), inspection (`read_page`, `list_elements`, `screenshot`, `inspect_element`, `console_logs`, `network_log`, `check_page`, `get_selection`, `wait_for`, `search_history`), viewport/zoom (`emulate`, `set_zoom`, `scroll`), and human-like page interaction (`click`, `click_at`, `type`, `hover`, `press_key`, `select_option`, `run_js`).
- **Cannot:** read or edit local files or run terminal commands (`--tools ""`, no `--add-dir`).
- While Control Mode is ON, the page card has an orange outline, the window title carries the interaction marker, the sidebar shows **"Claude can interact"** with a **Turn Off** button, and every interaction displays a short notice at the top of the page card.
- Turning Control Mode OFF mid-turn kills the active Claude process immediately and re-locks the browser host to read-only.

### 3. Project Mode (local folder picker)
- Click **📁 Project** in the panel header to pick a local folder through macOS's native folder picker (`NSOpenPanel`). The header displays `📁 <folder-name>` with a `×` button to detach it.
- When **Control Mode is ON** and a project folder is attached, Claude gets all **32 Nesaia browser tools** plus Claude Code's local developer tools (**`Read`**, **`Edit`**, **`Write`**, **`Glob`**, **`Grep`**, **`Bash`**) scoped to the chosen folder (`--add-dir <folder>` and process working directory set to that folder).
- This lets you stay in one window to debug a web app: Claude can read console/network errors, inspect the picked element, edit files in your project, run build/test commands, and verify the live result with `check_page`.
- If Control Mode is OFF while a folder is attached, the folder stays queued (indicated in the tooltip) and local tools remain disabled until you turn Control Mode ON.
- Switching between Read-Only, Control Mode, and Project Mode restarts the background `claude` process with the updated flags while preserving the conversation session via `--resume`.

## Security invariants

Page text, DOM nodes, console logs, and network responses come from untrusted websites and can contain prompt-injection attempts. Nesaia enforces boundaries at **two independent layers**:

1. **Claude CLI flags:** every launch passes `--strict-mcp-config`, `--permission-prompts none`, `--disable-slash-commands`, and `--setting-sources ""`, restricts `--tools` and `--allowedTools` strictly to the active mode, and appends mode-specific prompt-injection warnings.
2. **Browser host (`crates/app/src/control.rs`):** Nesaia identifies the panel process from kernel process ancestry (`ClientKind::Panel`). Whenever Control Mode (`Allow Claude to Interact`) is OFF, the host rejects every non-read-only command regardless of what the CLI requests.

Permanent invariants in **all** modes:
- **Starts Read-Only at every launch:** Control Mode is always OFF when Nesaia opens, and Project Mode folders are not persisted across launches.
- **`run_js` password guard:** `run_js` is refused on any page containing a filled password field, and `list_elements` never returns password input values.
- **Password vault isolation:** no MCP tool or panel mode can access or unlock the encrypted password vault.
- **Instant Stop:** clicking **Stop**, pressing Esc, or turning Control Mode OFF kills the `claude` process immediately.
- **Locked-down panel:** `chat_panel.html` loads nothing from the network (CSP `default-src 'none'`), and links in answers open in a normal browser tab.

## Account and sign-in

- The bar below the panel title shows the account in use: email, plan (for example Max or Pro), and Claude Code profile. If there are several profiles (`~/.claude`, `~/.claude-work`, and so on), choose one there. Switching profiles starts a new conversation, because Claude Code stores sessions per profile.
- If that profile is not signed in, the panel shows a **Sign In to Claude** card. The options are **Sign In with Claude Subscription**, or **Use API Console (Pay per Use)**, which is billed per use.
  - The sign-in page opens in a **Nesaia tab**, not in Safari or Chrome. Sign in and approve there; the panel continues on its own and the sign-in tab closes automatically.
  - If the sign-in page shows a code, paste it into the "Does the sign-in page show a code?" field.
- **Sign Out** signs that profile out of Claude Code. Claude Code in Terminal using the same profile is signed out as well, so the panel asks for confirmation before it does this.

How it works: the panel runs `claude auth login` for the selected profile. The CLI opens the sign-in page with the `open` command. For that sign-in process only, `open` is replaced through PATH with a small script that hands the URL to Nesaia. After approval, the page redirects to localhost, where the CLI is waiting. Account status is read from `claude auth status --json`.

## Memory

The Claude Code process (about 270 MB) only starts when the first message is sent, and is stopped when the panel closes. The chat history is still shown when the panel is opened again, and the conversation continues with `claude --resume`. While the panel is closed, no Claude process runs. The history is cleared when the browser quits.

## Settings (`settings.json`)

| Key | Default | Purpose |
|---|---|---|
| `claude_config_dir` | `~/.claude` | Claude Code profile (`CLAUDE_CONFIG_DIR`), for example `~/.claude-work` |
| `claude_path` | detected automatically | Location of the `claude` binary. Searched for in `~/.local/bin`, `~/.claude/local`, Homebrew, then nvm (latest Node version) |
| `claude_model` | Claude Code's default model | For example `sonnet` for faster answers |

File location: `~/Library/Application Support/nesaia/settings.json` (migrated automatically from `my-browser`). Quit the browser before editing.

## If "Not logged in" or "Failed to authenticate" appears

That profile has no login yet, or the login has expired. The panel checks the status again and shows the sign-in card. To do it by hand: run `CLAUDE_CONFIG_DIR=~/.claude claude` in Terminal (adjust the profile), then type `/login`. The panel always sets `CLAUDE_CONFIG_DIR` on purpose, because without that variable Claude Code reads the default login, which can differ from the profile you use in Terminal.

## How it works

```
panel (local WKWebView) ─JSON message─▶ Nesaia ──stdin/stdout stream-json──▶ claude -p
                                                                               │
                                          nesaia --mcp ◀── 13 or 32 tools ─────┘
                                          (+ Read/Edit/Write/Glob/Grep/Bash in Project Mode)
```

- `crates/core/src/claude_chat.rs`: 3-mode CLI arguments (`READ_ONLY_TOOLS`, `ALL_BROWSER_TOOLS`, `PROJECT_LOCAL_TOOLS`), tab context, event translator, tool labels.
- `crates/engine-webkit/src/panel.rs`: isolated panel webview (no blocker, no stored data, cannot navigate away).
- `crates/app/src/chat.rs`: Claude process lifecycle, `project_dir` (`NSOpenPanel`), mode sync, session resumption, messages to and from the panel.
- `crates/app/src/control.rs`: host-side enforcement (`ClientKind::Panel`, `claude_interact`) and tool dispatch.
- `crates/app/src/chat_account.rs`: account status, sign-in (`claude auth login` with the `open` replacement), sign-out, profile switching.
- `crates/app/src/chat_panel.html`: panel UI (Control Mode pill, Project folder picker, dynamic empty-state suggestions, safe Markdown renderer).

For testing, debug builds have a `MYBROWSER_CHAT_SELFTEST=<file>` hook: each time the panel opens, the next line of that file is sent, and the transcript is written to `<file>.out`. Lines that start with `!` are sent as panel messages, for example `!{"t":"login","method":"claudeai"}`.
