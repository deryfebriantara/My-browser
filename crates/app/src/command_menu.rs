//! Koleksi perintah dari menu utama dan perintah dinamis untuk command bar (§8).

use objc2::rc::Retained;
use objc2::runtime::Sel;
use objc2::{MainThreadMarker, msg_send, sel};
use objc2_app_kit::{NSApplication, NSEventModifierFlags, NSMenu, NSMenuItem};
use std::collections::HashSet;

/// Batas kedalaman rekursi submenu agar aman dari siklus tak terduga.
const MAX_MENU_DEPTH: usize = 8;

/// Satu perintah yang dapat dijalankan dari command bar.
#[derive(Debug, Clone)]
pub struct MenuCommand {
    pub title: String,
    pub shortcut: String,
    pub kind: CommandAction,
}

/// Jenis aksi di balik `MenuCommand`.
#[derive(Debug, Clone)]
pub enum CommandAction {
    /// Item menu AppKit yang dijalankan ulang lewat responder chain.
    MenuItem(Retained<NSMenuItem>),
    /// Pindah ke Space dengan id tertentu.
    SwitchSpace(u64),
    NewSpace,
    RenameSpace,
    DeleteSpace,
    ToggleSidebar,
}

/// Kumpulkan semua perintah aktif dari menu utama plus perintah dinamis §8.
pub fn collect_commands(
    mtm: MainThreadMarker,
    spaces: &[(u64, String)],
    active_space_id: u64,
    is_private: bool,
) -> Vec<MenuCommand> {
    let app = NSApplication::sharedApplication(mtm);
    let mut from_menu = Vec::new();
    if let Some(main_menu) = app.mainMenu() {
        walk_menu(&app, &main_menu, 0, &mut from_menu);
    }
    merge_dynamic_commands(from_menu, spaces, active_space_id, is_private)
}

/// Jalankan item menu persis seperti saat pengguna mengkliknya di menu bar.
pub fn execute_menu_item(mtm: MainThreadMarker, item: &NSMenuItem) -> bool {
    let Some(action) = item.action() else { return false };
    let target = item.target();
    let app = NSApplication::sharedApplication(mtm);
    unsafe { app.sendAction_to_from(action, target.as_deref(), Some(item)) }
}

/// Format tombol pintas AppKit menjadi urutan simbol macOS (`⌃⌥⇧⌘` + tombol).
pub fn format_shortcut(key: &str, mods: NSEventModifierFlags) -> String {
    if key.is_empty() {
        return String::new();
    }

    let mut out = String::new();
    if mods.contains(NSEventModifierFlags::Control) {
        out.push('⌃');
    }
    if mods.contains(NSEventModifierFlags::Option) {
        out.push('⌥');
    }
    if mods.contains(NSEventModifierFlags::Shift) {
        out.push('⇧');
    }
    if mods.contains(NSEventModifierFlags::Command) {
        out.push('⌘');
    }

    match key {
        "\u{F700}" => out.push('↑'),
        "\u{F701}" => out.push('↓'),
        "\u{F702}" => out.push('←'),
        "\u{F703}" => out.push('→'),
        "\t" | "\u{0019}" => out.push('⇥'),
        "\u{0008}" | "\u{007F}" => out.push('⌫'),
        "\u{F728}" => out.push('⌦'),
        "\r" | "\n" | "\u{0003}" => out.push('↩'),
        "\u{001B}" => out.push('⎋'),
        " " => out.push('␣'),
        _ => {
            let mut chars = key.chars();
            if let (Some(ch), None) = (chars.next(), chars.next())
                && ('\u{F704}'..='\u{F70F}').contains(&ch)
            {
                let n = (ch as u32) - 0xF704 + 1;
                out.push('F');
                out.push_str(&n.to_string());
            } else {
                out.push_str(&key.to_ascii_uppercase());
            }
        }
    }
    out
}

/// Telusuri `NSMenu` secara rekursif dan kumpulkan item daun yang valid dan aktif.
fn walk_menu(app: &NSApplication, menu: &NSMenu, depth: usize, out: &mut Vec<MenuCommand>) {
    if depth >= MAX_MENU_DEPTH {
        return;
    }
    let autoenables = menu.autoenablesItems();
    for item in menu.itemArray() {
        if item.isSeparatorItem() || item.isHidden() || item.isAlternate() {
            continue;
        }
        if let Some(submenu) = item.submenu() {
            walk_menu(app, &submenu, depth + 1, out);
            continue;
        }
        let Some(action) = item.action() else { continue };
        // Validasi dulu sebelum membaca judul karena `validateMenuItem:` dapat
        // memperbarui teks item secara dinamis (mis. "Pin Tab" ↔ "Unpin Tab").
        if !is_item_enabled(app, &item, action, autoenables) {
            continue;
        }
        let title = item.title().to_string();
        if title.trim().is_empty() {
            continue;
        }
        let key = item.keyEquivalent().to_string();
        let mods = item.keyEquivalentModifierMask();
        out.push(MenuCommand { title, shortcut: format_shortcut(&key, mods), kind: CommandAction::MenuItem(item) });
    }
}

/// Cek apakah item menu aktif mengikuti aturan auto-enabling AppKit.
fn is_item_enabled(app: &NSApplication, item: &NSMenuItem, action: Sel, autoenables: bool) -> bool {
    if !autoenables {
        return item.isEnabled();
    }
    let target = if let Some(explicit) = item.target() {
        let responds: bool = unsafe { msg_send![&*explicit, respondsToSelector: action] };
        if !responds {
            return false;
        }
        explicit
    } else {
        let Some(resolved) = (unsafe { app.targetForAction_to_from(action, None, Some(item)) }) else {
            return false;
        };
        resolved
    };

    let has_validate_menu: bool = unsafe { msg_send![&*target, respondsToSelector: sel!(validateMenuItem:)] };
    if has_validate_menu {
        return unsafe { msg_send![&*target, validateMenuItem: item] };
    }
    let has_validate_ui: bool = unsafe { msg_send![&*target, respondsToSelector: sel!(validateUserInterfaceItem:)] };
    if has_validate_ui {
        return unsafe { msg_send![&*target, validateUserInterfaceItem: item] };
    }
    // Sesuai aturan auto-enabling AppKit: jika target merespons aksi tanpa validator,
    // item aktif (jangan pakai `item.isEnabled()` yang bisa menyimpan status lama).
    true
}

/// Normalisasi judul perintah untuk deduplikasi tanpa peka huruf besar/kecil.
fn normalize_title(title: &str) -> String {
    title.trim().to_ascii_lowercase()
}

/// Bangun daftar perintah dinamis §8 dari daftar Space aktif.
/// Pada jendela privat (`is_private = true`), perintah pengelolaan Space dilewati.
fn dynamic_commands(spaces: &[(u64, String)], active_space_id: u64, is_private: bool) -> Vec<MenuCommand> {
    let mut cmds = Vec::new();
    if !is_private {
        for (idx, (id, name)) in spaces.iter().enumerate() {
            if *id == active_space_id {
                continue;
            }
            let shortcut = if idx < 9 {
                format_shortcut(&(idx + 1).to_string(), NSEventModifierFlags::Control)
            } else {
                String::new()
            };
            cmds.push(MenuCommand {
                title: format!("Switch to Space {name}"),
                shortcut,
                kind: CommandAction::SwitchSpace(*id),
            });
        }

        cmds.push(MenuCommand {
            title: "New Space…".to_string(),
            shortcut: String::new(),
            kind: CommandAction::NewSpace,
        });
        cmds.push(MenuCommand {
            title: "Rename Space…".to_string(),
            shortcut: String::new(),
            kind: CommandAction::RenameSpace,
        });
        if spaces.len() > 1 {
            cmds.push(MenuCommand {
                title: "Delete Space…".to_string(),
                shortcut: String::new(),
                kind: CommandAction::DeleteSpace,
            });
        }
    }
    cmds.push(MenuCommand {
        title: "Toggle Sidebar".to_string(),
        shortcut: format_shortcut("s", NSEventModifierFlags::Command),
        kind: CommandAction::ToggleSidebar,
    });
    cmds
}

/// Gabungkan perintah dari menu dan perintah dinamis sambil membuang duplikat judul.
fn merge_dynamic_commands(
    menu_commands: Vec<MenuCommand>,
    spaces: &[(u64, String)],
    active_space_id: u64,
    is_private: bool,
) -> Vec<MenuCommand> {
    let mut seen = HashSet::new();
    let mut result = Vec::with_capacity(menu_commands.len() + spaces.len() + 4);

    for cmd in menu_commands {
        let key = normalize_title(&cmd.title);
        if !key.is_empty() && seen.insert(key) {
            result.push(cmd);
        }
    }

    for cmd in dynamic_commands(spaces, active_space_id, is_private) {
        let key = normalize_title(&cmd.title);
        if !key.is_empty() && seen.insert(key) {
            result.push(cmd);
        }
    }

    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_shortcut_empty_key_ignores_modifiers() {
        assert_eq!(format_shortcut("", NSEventModifierFlags::empty()), "");
        assert_eq!(format_shortcut("", NSEventModifierFlags::Command), "");
        assert_eq!(format_shortcut("", NSEventModifierFlags::Control | NSEventModifierFlags::Shift), "");
    }

    #[test]
    fn format_shortcut_modifier_order_and_ascii() {
        let all = NSEventModifierFlags::Command
            | NSEventModifierFlags::Shift
            | NSEventModifierFlags::Option
            | NSEventModifierFlags::Control;
        assert_eq!(format_shortcut("t", NSEventModifierFlags::Command), "⌘T");
        assert_eq!(format_shortcut("t", NSEventModifierFlags::Command | NSEventModifierFlags::Shift), "⇧⌘T");
        assert_eq!(format_shortcut("f", NSEventModifierFlags::Control | NSEventModifierFlags::Command), "⌃⌘F");
        assert_eq!(format_shortcut("a", all), "⌃⌥⇧⌘A");
        assert_eq!(format_shortcut("\\", NSEventModifierFlags::Command), "⌘\\");
        assert_eq!(format_shortcut("[", NSEventModifierFlags::Command), "⌘[");
        assert_eq!(format_shortcut("1", NSEventModifierFlags::Control), "⌃1");
    }

    #[test]
    fn format_shortcut_special_keys_and_arrows() {
        let opt_cmd = NSEventModifierFlags::Option | NSEventModifierFlags::Command;
        let ctrl = NSEventModifierFlags::Control;
        let ctrl_shift = NSEventModifierFlags::Control | NSEventModifierFlags::Shift;

        assert_eq!(format_shortcut("\u{F700}", opt_cmd), "⌥⌘↑");
        assert_eq!(format_shortcut("\u{F701}", opt_cmd), "⌥⌘↓");
        assert_eq!(format_shortcut("\u{F702}", opt_cmd | NSEventModifierFlags::Function), "⌥⌘←");
        assert_eq!(format_shortcut("\u{F703}", opt_cmd), "⌥⌘→");
        assert_eq!(format_shortcut("\t", ctrl), "⌃⇥");
        assert_eq!(format_shortcut("\u{0019}", ctrl_shift), "⌃⇧⇥");
        assert_eq!(format_shortcut("\u{0008}", NSEventModifierFlags::Command), "⌘⌫");
        assert_eq!(format_shortcut("\u{007F}", NSEventModifierFlags::Command), "⌘⌫");
        assert_eq!(format_shortcut("\u{F728}", NSEventModifierFlags::empty()), "⌦");
        assert_eq!(format_shortcut("\r", NSEventModifierFlags::Command), "⌘↩");
        assert_eq!(format_shortcut("\n", NSEventModifierFlags::empty()), "↩");
        assert_eq!(format_shortcut("\u{0003}", NSEventModifierFlags::Command), "⌘↩");
        assert_eq!(format_shortcut("\u{001B}", NSEventModifierFlags::empty()), "⎋");
        assert_eq!(format_shortcut(" ", NSEventModifierFlags::Command), "⌘␣");
        assert_eq!(format_shortcut("\u{F704}", NSEventModifierFlags::empty()), "F1");
        assert_eq!(format_shortcut("\u{F70F}", NSEventModifierFlags::Command), "⌘F12");
    }

    #[test]
    fn dynamic_commands_single_space_omits_delete_and_active_switch() {
        let spaces = vec![(1, "Personal".to_string())];
        let cmds = dynamic_commands(&spaces, 1, false);
        let titles: Vec<&str> = cmds.iter().map(|c| c.title.as_str()).collect();
        assert_eq!(titles, vec!["New Space…", "Rename Space…", "Toggle Sidebar"]);
        assert_eq!(cmds[2].shortcut, "⌘S");
        assert!(matches!(cmds[0].kind, CommandAction::NewSpace));
        assert!(matches!(cmds[1].kind, CommandAction::RenameSpace));
        assert!(matches!(cmds[2].kind, CommandAction::ToggleSidebar));
    }

    #[test]
    fn dynamic_commands_private_window_omits_all_space_commands() {
        let spaces = vec![(1, "Private".to_string()), (2, "Extra".to_string())];
        let cmds = dynamic_commands(&spaces, 1, true);
        let titles: Vec<&str> = cmds.iter().map(|c| c.title.as_str()).collect();
        assert_eq!(titles, vec!["Toggle Sidebar"]);
        assert!(matches!(cmds[0].kind, CommandAction::ToggleSidebar));
    }

    #[test]
    fn dynamic_commands_multiple_spaces_includes_switch_and_delete() {
        let spaces = vec![(10, "Personal".to_string()), (20, "Work".to_string()), (30, "Research".to_string())];
        let cmds = dynamic_commands(&spaces, 10, false);
        let items: Vec<(&str, &str)> = cmds.iter().map(|c| (c.title.as_str(), c.shortcut.as_str())).collect();
        assert_eq!(
            items,
            vec![
                ("Switch to Space Work", "⌃2"),
                ("Switch to Space Research", "⌃3"),
                ("New Space…", ""),
                ("Rename Space…", ""),
                ("Delete Space…", ""),
                ("Toggle Sidebar", "⌘S"),
            ]
        );
        assert!(matches!(cmds[0].kind, CommandAction::SwitchSpace(20)));
        assert!(matches!(cmds[1].kind, CommandAction::SwitchSpace(30)));
        assert!(matches!(cmds[4].kind, CommandAction::DeleteSpace));
    }

    #[test]
    fn dynamic_commands_tenth_space_has_no_digit_shortcut() {
        let spaces: Vec<(u64, String)> = (1..=10).map(|i| (i, format!("S{i}"))).collect();
        let cmds = dynamic_commands(&spaces, 1, false);
        let ninth = cmds.iter().find(|c| c.title == "Switch to Space S9").unwrap();
        let tenth = cmds.iter().find(|c| c.title == "Switch to Space S10").unwrap();
        assert_eq!(ninth.shortcut, "⌃9");
        assert_eq!(tenth.shortcut, "");
    }

    #[test]
    fn merge_deduplicates_menu_and_dynamic_titles() {
        let menu_cmds = vec![
            MenuCommand {
                title: "Next Tab".to_string(),
                shortcut: "⌃⇥".to_string(),
                kind: CommandAction::ToggleSidebar,
            },
            MenuCommand {
                title: "Next Tab".to_string(),
                shortcut: "⇧⌘]".to_string(),
                kind: CommandAction::ToggleSidebar,
            },
            MenuCommand {
                title: "Hide Sidebar".to_string(),
                shortcut: "⌘S".to_string(),
                kind: CommandAction::ToggleSidebar,
            },
            MenuCommand { title: "New Space…".to_string(), shortcut: String::new(), kind: CommandAction::NewSpace },
            MenuCommand {
                title: "rename space…".to_string(),
                shortcut: String::new(),
                kind: CommandAction::RenameSpace,
            },
        ];
        let spaces = vec![(1, "Personal".to_string()), (2, "Work".to_string())];
        let merged = merge_dynamic_commands(menu_cmds, &spaces, 1, false);

        let items: Vec<(&str, &str)> = merged.iter().map(|c| (c.title.as_str(), c.shortcut.as_str())).collect();
        assert_eq!(
            items,
            vec![
                ("Next Tab", "⌃⇥"),
                ("Hide Sidebar", "⌘S"),
                ("New Space…", ""),
                ("rename space…", ""),
                ("Switch to Space Work", "⌃2"),
                ("Delete Space…", ""),
                ("Toggle Sidebar", "⌘S"),
            ]
        );
    }

    #[test]
    fn merge_does_not_duplicate_toggle_sidebar_if_already_present() {
        let menu_cmds = vec![MenuCommand {
            title: "Toggle Sidebar".to_string(),
            shortcut: "⌘S".to_string(),
            kind: CommandAction::ToggleSidebar,
        }];
        let spaces = vec![(1, "Personal".to_string())];
        let merged = merge_dynamic_commands(menu_cmds, &spaces, 1, false);
        let toggle_count = merged.iter().filter(|c| c.title.eq_ignore_ascii_case("Toggle Sidebar")).count();
        assert_eq!(toggle_count, 1);
    }
}
