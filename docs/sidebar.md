# Sidebar, Spaces, and page card

my-browser shows its tabs in a colored sidebar on the left, and the page in a rounded card next to it. There is no title bar or tab strip; the window buttons sit at the top of the sidebar.

From top to bottom, the sidebar holds:

1. **Top row:** the sidebar button (hide or keep open), back, forward, reload (stop while loading), and ✦ Ask Claude.
2. **"Claude can interact"** pill with a **Turn Off** button, only while Claude may click, type, and run JavaScript. The page card also gets an orange outline.
3. **Address display:** a non-editable, one-line display of the active tab's address. Clicking it (or pressing ⌘L) opens the floating **Command bar** in current-tab mode; pressing ⌘T or clicking **＋ New Tab** opens it in new-tab mode (see [Command bar](#command-bar)).
4. **Favorites:** a grid of site icons.
5. **Pinned** tabs.
6. **Today:** everyday tabs, newest at the top, under **＋ New Tab**.
7. **Space switcher:** pinned to the bottom, showing one pill per Space (theme dot, name, and ⌃1–⌃9 hint) plus a **＋** button to create a new Space. When the pills do not fit, inactive Spaces collapse to colored dots with the Space name in a tooltip.

The top row, address display, favorites grid, and Space switcher stay in place; Pinned and Today scroll together.

## Sections

| Section | Shown as | Closing it (⌘W, ✕, –) |
|---|---|---|
| Favorites | Icon tiles | **Unloads** the tab and resets it to its saved address |
| Pinned | Rows | **Unloads** the tab and resets it to its saved address |
| Today | Rows | Closes the tab (⇧⌘T reopens it) |

When a tab becomes a favorite or is pinned, its address is saved. Unloading releases the page and its memory, but the tab stays in the sidebar and opens at the saved address next time. **Set Current Page as Pinned URL** (right-click, or the File menu) saves the current address instead.

Unloading is different from [tab sleep](tab-sleep.md): a sleeping tab keeps its current page and scroll position and wakes up where it was.

Tabs opened from a page (links that open a new tab) go to the top of Today in the **same Space as the page that opened them**, so they keep the same logins. Reopening a closed Today tab with ⇧⌘T reopens it in its original Space (switching to that Space if needed) so a page never reopens with another Space's logins.

## Spaces

Spaces separate your browsing into distinct workspaces with separate logins. Two Spaces are ready out of the box:

- **Personal** uses WebKit's default website data store and receives your existing tabs, logins, and history when upgrading.
- **Work** gets its own isolated website data store and starts empty.

You can stay signed in to different accounts on the same site in Personal and Work at the same time.

| Data | Scope |
|---|---|
| Tabs (Favorites, Pinned, Today) | Per Space |
| History and history suggestions | Per Space (Open Tabs in the Command bar span all Spaces) |
| Website data (logins, cookies, cache, local storage) | Per Space |
| Color theme | Per Space |
| Password vault | Shared (one master password; ⌘\ offers saved accounts across Spaces) |
| Ad blocker, per-site exceptions, settings, downloads folder | Shared |
| Favicon cache | Shared (fetched without cookies) |

### Switching Spaces

Switch Spaces by clicking a pill in the Space switcher at the bottom of the sidebar, pressing **⌃1–⌃9** (the n-th Space), pressing **⌘⌥← / ⌘⌥→** (previous or next Space), choosing a Space from the **Spaces** menu, or picking **Switch to Space \<name\>** (or an open tab from another Space) in the Command bar.

Switching restores that Space's last active tab (or shows the empty state if it has no tabs), cross-fades the background gradient (skipped when **Reduce Motion** is on), and announces the Space name in VoiceOver.

> **Note on ⌃1–⌃9 and Mission Control:** macOS assigns ⌃1–⌃9 to Mission Control desktop switching when you have multiple Desktops. If macOS intercepts those shortcuts, **⌘⌥← / ⌘⌥→**, the **Spaces** menu, and clicking a Space pill still work (or you can change the Mission Control shortcuts in **System Settings > Keyboard > Keyboard Shortcuts > Mission Control**).

### Creating, editing, and deleting Spaces

- **New Space:** click **＋** in the Space switcher or choose **Spaces > New Space…** to pick a name and theme. Every new Space gets its own isolated website data store; separate logins are always on.
- **Rename or re-theme:** right-click a Space pill (or use the **Spaces** menu) for **Rename…** and **Theme ▸**.
- **Delete Space:** right-click a Space pill (or use the **Spaces** menu) and choose **Delete Space…**. Deleting a Space closes its web views and permanently removes its tabs, history, and website data (logins, cookies, cache). Saved passwords in the vault are kept. If the deleted Space used the default website data store, that store's website data is cleared instead. The last remaining Space cannot be deleted.

### Moving a tab to another Space

Right-click a tab or tile and choose **Move to Space ▸ \<Space\>**. Moving a tab creates a new web view in the target Space's website data store, so the page **reloads with the target Space's logins and cookies**.

- A **Today** tab reopens at the top of Today in the target Space and the original tab is closed.
- A **Pinned** or **Favorite** tab moves as a slot: it keeps its section and saved address in the target Space and is removed from the source Space.

### Private windows

Press **⇧⌘N** (or choose **File > New Private Window**) to open a Private Window. Private windows use a dedicated dark slate theme and a non-persistent WebKit website data store shared across tabs in that window: cookies, cache, and site storage are isolated from normal Spaces and discarded when the window closes. Private windows do not record history, do not write favicons to the cache, and are never saved to `spaces.json`.

### Themes

Each Space chooses from 8 built-in gradient presets: **Midnight** (default for Personal), **Obsidian**, **Ocean** (default for Work), **Aurora**, **Forest**, **Ember**, **Cobalt**, and **Espresso**. Every preset's gradient stops meet WCAG 4.5:1 contrast for sidebar text and stay consistent across light and dark system appearance. When macOS **Increase Contrast** is enabled, the sidebar uses a darker solid background instead of the gradient.

## Moving tabs

- **Right-click** a row or tile: Pin Tab / Unpin Tab, Add to Favorites / Remove from Favorites, Set Current Page as Pinned URL, Move to Space ▸, Copy Link, Sleep Tab, Close Tab or Unload Tab.
- **⌘D** pins or unpins the current tab. On a favorite it moves the tab to Pinned and keeps its saved address.
- **Drag** a row or tile to reorder it, or to move it between Favorites, Pinned, and Today. A white line shows where it will land. While there are no pinned tabs yet, there is no Pinned section to drop onto: pin the first tab with ⌘D or the context menu.

## Command bar

The **Command bar** is a floating, dark translucent bar centered over the page card (with a translucent scrim dimming the page). It replaces the editable address field; the address pill in the sidebar is a non-editable display that opens the Command bar when clicked.

### Opening modes

- **New-tab mode (`⌘T`, ＋ New Tab, or the empty-state search pill):** opens with an empty input and no result rows. No blank tab is created until you confirm an action—pressing `Esc` or clicking the scrim closes the bar without creating a tab.
- **Current-tab mode (`⌘L` or clicking the sidebar address display):** opens with the active tab's URL pre-filled and fully selected (empty on a blank tab).

### Results

As you type, up to 10 results are grouped under section headers:

1. **Default action:** inline-completed URL, `Open <address>`, or `Search “…”`.
2. **Open Tabs** (up to 3): open tabs across all Spaces, active Space first, then other Spaces labeled with their Space name. Choosing a tab in another Space switches to that Space and activates it without reloading.
3. **History** (up to 5): pages from the active Space's history.
4. **Archived** (up to 2, when archiving is enabled): archived tabs in the active Space.
5. **Commands** (up to 3): every enabled item from the main menu bar plus dynamic Space and sidebar commands (`Switch to Space <name>`, `New Space…`, `Rename Space…`, `Delete Space…`, `Toggle Sidebar`), matched by word prefix with shortcut badges shown on the right.
6. **Search “…”** at the bottom when the default action is not already a search.

Nothing you type is sent to a search engine until you press `Enter`.

### Keyboard navigation

- **↑ / ↓:** move the selection through the grouped list.
- **Tab:** accept the inline completion.
- **Enter:** activate the selected row (opens a new Today tab in new-tab mode, navigates the current tab in current-tab mode, switches directly for an Open Tab row, or runs a Command).
- **⌘Enter:** in current-tab mode, open the selected address, history entry, or search in a new Today tab instead of replacing the current tab.
- **Esc** (or clicking the dimmed scrim): close the Command bar immediately.

## Shortcuts

| Shortcut | Action |
|---|---|
| ⌘T | Open the Command bar in new-tab mode (creates no blank tab on Esc) |
| ⌘L | Open the Command bar in current-tab mode (current URL pre-selected) |
| ⌘Enter | Inside the Command bar (current-tab mode), open the result in a new tab |
| ↑ / ↓, Tab, Esc | Navigate Command bar results, accept inline completion, or dismiss |
| ⌘W | Close a Today tab, or unload a pinned or favorite tab |
| ⇧⌘T | Reopen the last closed Today tab in its original Space |
| ⇧⌘N | Open a Private Window (no history, non-persistent storage) |
| ⌘D | Pin or unpin the current tab |
| ⌘S | Hide or show the sidebar |
| ⌘R, ⇧⌘R | Reload page / Reload ignoring cache |
| ⌘F | Open Find in page (Esc closes and clears highlights) |
| ⌘G, ⇧⌘G | Find next / Find previous match |
| ⌘+, ⌘-, ⌘0 | Zoom in / Zoom out / Actual size (100%, per tab) |
| ⌘1–⌘8, ⌘9 | The n-th tab in the current Space's sidebar order; ⌘9 is the last |
| ⌃⇥, ⌃⇧⇥ | Next or previous tab in the current Space's sidebar order |
| ⌃1–⌃9 | Switch to Space n (if Mission Control takes these, use ⌘⌥← / ⌘⌥→) |
| ⌘⌥←, ⌘⌥→ | Previous or next Space |

Pages that handle ⌘S themselves (editors such as code-server) get the key first, as in other browsers.

## Hidden sidebar

⌘S, the sidebar button in the top row, or **View > Hide Sidebar** hides the sidebar and the window buttons; the page card fills the window. Rest the pointer on the left edge of the window for a moment and the sidebar slides in as a floating panel; move away and it hides again. The sidebar button in the floating panel keeps it open again. Because the Command bar floats over the page card, ⌘T and ⌘L work even while the sidebar is hidden; an empty Space also keeps the sidebar accessible. With **Reduce Motion** on, the sidebar appears without sliding.

Drag the right edge of the sidebar to change its width (200–360 pt). The width and whether the sidebar is hidden are kept in `settings.json` (`sidebar_width`, `sidebar_visible`).

## Favicons

Icons are fetched once per site, without cookies, and cached as 32 px PNG files in `favicons/` inside the data folder. They are refreshed after 7 days. A download stops after 10 seconds or 512 KB, and images larger than 1024 px are rejected. Sites without an icon, sites that only serve plain `http://` icons, and pages that are not web pages show a colored letter instead. The icons of sites that no longer appear in any Space's tabs or history are removed at launch, at quit, and after Clear History, so turning history off also keeps the icon cache to your open tabs.

## Where tabs and history are saved

Spaces, their tabs, sections, themes, saved addresses, and website data store references are stored in `spaces.json` (permissions `0600`) in the data folder.

- **History files:** the Space using the default website data store (**Personal**) keeps using `history.json` so older builds can still read it. Every other Space writes its history to `history-<space-id>.json` (also `0600`). See [`docs/history.md`](history.md).
- **Upgrading and downgrading:** on the first launch after upgrading from `session.json`, existing tabs are imported into **Personal**'s Today section and **Work** is created empty. `session.json` itself is left untouched, so an older build still opens with its old tabs. If `spaces.json` was written by a newer build, this build leaves it untouched and runs without saving tab state (a notice explains why).
- **Recovery from corrupt state:** if `spaces.json` cannot be read, it is set aside as `spaces.json.bad` and tabs fall back to `session.json`. To make sure logins are never orphaned, my-browser queries WebKit for existing identified website data stores and re-attaches any unreferenced store as an empty Space named **Recovered Space 1**, **Recovered Space 2**, and so on. Website data stores are never deleted automatically on parse errors—only when you explicitly delete a Space.
