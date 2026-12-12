//! Target aksi Objective-C untuk tombol, menu, address field, dan window.
//! Semua handler hanya meneruskan ke `AppState`.

use crate::state::{self, AppState, TabAction};
use browser_core::tabs::TabKind;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool, Sel};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSApplication, NSControl, NSControlStateValueOff, NSControlStateValueOn, NSControlTextEditingDelegate, NSMenuItem,
    NSMenuItemValidation, NSTextFieldDelegate, NSTextView, NSWindowDelegate,
};
use objc2_foundation::{NSNotification, NSNumber, NSObject, NSObjectProtocol, NSString};
use std::rc::{Rc, Weak};

pub struct TargetIvars {
    state: Weak<AppState>,
}

/// Apakah `item` berada di bawah `NSApplication::mainMenu()` (bukan menu konteks).
fn is_main_menu_item(mtm: MainThreadMarker, item: &NSMenuItem) -> bool {
    let Some(main_menu) = NSApplication::sharedApplication(mtm).mainMenu() else {
        return false;
    };
    let main_ptr = Retained::as_ptr(&main_menu);
    // SAFETY: pembacaan menu induk di main thread saat aksi/validasi menu berjalan.
    let mut current = unsafe { item.menu() };
    for _ in 0..16 {
        let Some(menu) = current else { return false };
        if std::ptr::eq(Retained::as_ptr(&menu), main_ptr) {
            return true;
        }
        // SAFETY: menu masih hidup selama iterasi di main thread.
        current = unsafe { menu.supermenu() };
    }
    false
}

/// Aturan izin aksi menu pada jendela privat dan tab kosong.
fn menu_action_allowed(action: Sel, is_private: bool, blank: bool) -> bool {
    if is_private
        && (action == sel!(showHistory:)
            || action == sel!(clearHistory:)
            || action == sel!(clearWebsiteData:)
            || action == sel!(newSpace:)
            || action == sel!(renameSpace:)
            || action == sel!(deleteSpace:)
            || action == sel!(nextSpace:)
            || action == sel!(previousSpace:)
            || action == sel!(switchSpace:))
    {
        return false;
    }
    if blank
        && (action == sel!(findInPage:)
            || action == sel!(findNext:)
            || action == sel!(findPrevious:)
            || action == sel!(reloadIgnoringCache:)
            || action == sel!(zoomIn:)
            || action == sel!(zoomOut:)
            || action == sel!(zoomReset:))
    {
        return false;
    }
    true
}

/// Tab dari tag pengirim (menu konteks baris); tag 0 (menu bar) berarti tab aktif.
fn tab_from(sender: Option<&AnyObject>) -> Option<u64> {
    let tag = tag_of(sender);
    (tag > 0).then_some(tag as u64)
}

fn tag_of(sender: Option<&AnyObject>) -> isize {
    match sender {
        Some(s) => unsafe { msg_send![s, tag] },
        None => 0,
    }
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "MBActionTarget"]
    #[ivars = TargetIvars]
    pub struct ActionTarget;

    unsafe impl NSObjectProtocol for ActionTarget {}

    impl ActionTarget {
        #[unsafe(method(newTab:))]
        fn new_tab(&self, sender: Option<&AnyObject>) {
            self.with_sender(sender, |s| s.new_tab());
        }

        #[unsafe(method(newPrivateWindow:))]
        fn new_private_window(&self, sender: Option<&AnyObject>) {
            self.with_sender(sender, |s| s.open_private_window());
        }

        #[unsafe(method(closeActiveTab:))]
        fn close_active_tab(&self, sender: Option<&AnyObject>) {
            self.with_sender(sender, |s| s.close_active_tab());
        }

        #[unsafe(method(closeTabButton:))]
        fn close_tab_button(&self, sender: Option<&AnyObject>) {
            let id = tag_of(sender) as u64;
            self.with(|s| s.close_tab(id));
        }

        #[unsafe(method(togglePin:))]
        fn toggle_pin(&self, sender: Option<&AnyObject>) {
            let id = tab_from(sender);
            self.with_sender(sender, |s| s.tab_action(id, TabAction::TogglePin));
        }

        #[unsafe(method(toggleFavorite:))]
        fn toggle_favorite(&self, sender: Option<&AnyObject>) {
            let id = tab_from(sender);
            self.with_sender(sender, |s| s.tab_action(id, TabAction::ToggleFavorite));
        }

        #[unsafe(method(setPinnedURL:))]
        fn set_pinned_url(&self, sender: Option<&AnyObject>) {
            let id = tab_from(sender);
            self.with_sender(sender, |s| s.tab_action(id, TabAction::SetPinnedUrl));
        }

        #[unsafe(method(sleepTab:))]
        fn sleep_tab(&self, sender: Option<&AnyObject>) {
            let id = tab_from(sender);
            self.with_sender(sender, |s| s.tab_action(id, TabAction::Sleep));
        }

        #[unsafe(method(copyTabLink:))]
        fn copy_tab_link(&self, sender: Option<&AnyObject>) {
            let id = tab_from(sender);
            self.with_sender(sender, |s| s.tab_action(id, TabAction::CopyLink));
        }

        #[unsafe(method(copyActiveLink:))]
        fn copy_active_link(&self, sender: Option<&AnyObject>) {
            self.with_sender(sender, |s| s.copy_active_link());
        }

        #[unsafe(method(cycleTheme:))]
        fn cycle_theme(&self, sender: Option<&AnyObject>) {
            self.with_sender(sender, |s| s.cycle_theme());
        }

        #[unsafe(method(switchSpace:))]
        fn switch_space(&self, sender: Option<&AnyObject>) {
            let index = tag_of(sender) as usize;
            self.with_sender(sender, |s| {
                if !s.is_private() {
                    s.switch_space(index);
                }
            });
        }

        #[unsafe(method(switchSpaceById:))]
        fn switch_space_by_id(&self, sender: Option<&AnyObject>) {
            let id = tag_of(sender) as u64;
            self.with(|s| {
                if !s.is_private() {
                    s.switch_space_by_id(id);
                }
            });
        }

        #[unsafe(method(nextSpace:))]
        fn next_space(&self, sender: Option<&AnyObject>) {
            self.with_sender(sender, |s| {
                if !s.is_private() {
                    s.next_space();
                }
            });
        }

        #[unsafe(method(previousSpace:))]
        fn previous_space(&self, sender: Option<&AnyObject>) {
            self.with_sender(sender, |s| {
                if !s.is_private() {
                    s.prev_space();
                }
            });
        }

        #[unsafe(method(newSpace:))]
        fn new_space(&self, sender: Option<&AnyObject>) {
            self.with_sender(sender, |s| s.prompt_new_space());
        }

        #[unsafe(method(renameSpace:))]
        fn rename_space(&self, sender: Option<&AnyObject>) {
            let id = tab_from(sender);
            self.with_sender(sender, |s| s.prompt_rename_space(id));
        }

        #[unsafe(method(setSpaceTheme:))]
        fn set_space_theme(&self, sender: Option<&AnyObject>) {
            let Some(item) = sender.and_then(|s| s.downcast_ref::<NSMenuItem>()) else { return };
            let space_id = item.tag() as u64;
            let Some(obj) = item.representedObject() else { return };
            let Ok(theme_id) = obj.downcast::<NSString>() else { return };
            let theme = theme_id.to_string();
            self.with(|s| {
                s.set_space_theme(space_id, &theme);
            });
        }

        #[unsafe(method(deleteSpace:))]
        fn delete_space(&self, sender: Option<&AnyObject>) {
            let id = tab_from(sender);
            self.with_sender(sender, |s| s.prompt_delete_space(id));
        }

        #[unsafe(method(moveTabToSpace:))]
        fn move_tab_to_space(&self, sender: Option<&AnyObject>) {
            let Some(item) = sender.and_then(|s| s.downcast_ref::<NSMenuItem>()) else { return };
            let tab_id = item.tag() as u64;
            let Some(obj) = item.representedObject() else { return };
            let Ok(target_space) = obj.downcast::<NSNumber>() else { return };
            let target_space_id = target_space.unsignedLongLongValue();
            self.with(|s| s.move_tab_to_space(tab_id, target_space_id));
        }

        #[unsafe(method(toggleSidebar:))]
        fn toggle_sidebar(&self, sender: Option<&AnyObject>) {
            self.with_sender(sender, |s| s.toggle_sidebar());
        }

        #[unsafe(method(sidebarDragBegan:))]
        fn sidebar_drag_began(&self, _sender: Option<&AnyObject>) {
            self.with(|s| s.ui.sidebar.set_dragging(true));
        }

        #[unsafe(method(sidebarDragEnded:))]
        fn sidebar_drag_ended(&self, _sender: Option<&AnyObject>) {
            self.with(|s| s.ui.sidebar.set_dragging(false));
        }

        #[unsafe(method(selectTab:))]
        fn select_tab(&self, sender: Option<&AnyObject>) {
            let id = tag_of(sender) as u64;
            self.with(|s| s.select_tab(id));
        }

        #[unsafe(method(selectTabIndex:))]
        fn select_tab_index(&self, sender: Option<&AnyObject>) {
            let index = tag_of(sender) as usize;
            self.with_sender(sender, |s| s.select_tab_index(index));
        }

        #[unsafe(method(nextTab:))]
        fn next_tab(&self, sender: Option<&AnyObject>) {
            self.with_sender(sender, |s| s.next_tab());
        }

        #[unsafe(method(previousTab:))]
        fn previous_tab(&self, sender: Option<&AnyObject>) {
            self.with_sender(sender, |s| s.previous_tab());
        }

        #[unsafe(method(reopenClosedTab:))]
        fn reopen_closed_tab(&self, sender: Option<&AnyObject>) {
            self.with_sender(sender, |s| s.reopen_closed_tab());
        }

        #[unsafe(method(showHistory:))]
        fn show_history(&self, sender: Option<&AnyObject>) {
            self.with_sender(sender, |s| {
                if !s.is_private() {
                    s.history_window.open(s);
                }
            });
        }

        #[unsafe(method(clearHistory:))]
        fn clear_history(&self, sender: Option<&AnyObject>) {
            self.with_sender(sender, |s| {
                if !s.is_private() {
                    crate::history_window::clear_dialog(s);
                }
            });
        }

        #[unsafe(method(clearWebsiteData:))]
        fn clear_website_data(&self, sender: Option<&AnyObject>) {
            self.with_sender(sender, |s| s.prompt_clear_website_data());
        }

        /// Baris hasil command bar diklik (tag = indeks baris).
        #[unsafe(method(commandBarRowClicked:))]
        fn command_bar_row_clicked(&self, sender: Option<&AnyObject>) {
            let index = tag_of(sender) as usize;
            self.with(|s| s.command_bar.row_clicked(s, index));
        }

        /// Scrim diklik atau Esc pada jendela command bar.
        #[unsafe(method(dismissCommandBar:))]
        fn dismiss_command_bar(&self, _sender: Option<&AnyObject>) {
            self.with(|s| s.dismiss_command_bar());
        }

        /// ⌘Enter di jendela command bar.
        #[unsafe(method(commandBarCmdEnter:))]
        fn command_bar_cmd_enter(&self, _sender: Option<&AnyObject>) {
            self.with(|s| s.command_bar.cmd_enter(s));
        }

        #[unsafe(method(focusAddress:))]
        fn focus_address(&self, sender: Option<&AnyObject>) {
            self.with_sender(sender, |s| s.focus_address());
        }

        #[unsafe(method(findInPage:))]
        fn find_in_page(&self, sender: Option<&AnyObject>) {
            self.with_sender(sender, |s| s.open_find_bar());
        }

        #[unsafe(method(findNext:))]
        fn find_next(&self, sender: Option<&AnyObject>) {
            self.with_sender(sender, |s| s.find_step(true));
        }

        #[unsafe(method(findPrevious:))]
        fn find_previous(&self, sender: Option<&AnyObject>) {
            self.with_sender(sender, |s| s.find_step(false));
        }

        #[unsafe(method(reloadOrStop:))]
        fn reload_or_stop(&self, sender: Option<&AnyObject>) {
            self.with_sender(sender, |s| s.reload_or_stop());
        }

        #[unsafe(method(reloadPage:))]
        fn reload_page(&self, sender: Option<&AnyObject>) {
            self.with_sender(sender, |s| s.reload_or_stop());
        }

        #[unsafe(method(reloadIgnoringCache:))]
        fn reload_ignoring_cache(&self, sender: Option<&AnyObject>) {
            self.with_sender(sender, |s| s.reload_ignoring_cache());
        }

        #[unsafe(method(zoomIn:))]
        fn zoom_in(&self, sender: Option<&AnyObject>) {
            self.with_sender(sender, |s| s.zoom_in());
        }

        #[unsafe(method(zoomOut:))]
        fn zoom_out(&self, sender: Option<&AnyObject>) {
            self.with_sender(sender, |s| s.zoom_out());
        }

        #[unsafe(method(zoomReset:))]
        fn zoom_reset(&self, sender: Option<&AnyObject>) {
            self.with_sender(sender, |s| s.zoom_reset());
        }

        #[unsafe(method(goBack:))]
        fn go_back(&self, sender: Option<&AnyObject>) {
            self.with_sender(sender, |s| s.go_back());
        }

        #[unsafe(method(goForward:))]
        fn go_forward(&self, sender: Option<&AnyObject>) {
            self.with_sender(sender, |s| s.go_forward());
        }

        #[unsafe(method(toggleBlocker:))]
        fn toggle_blocker(&self, sender: Option<&AnyObject>) {
            self.with_sender(sender, |s| s.toggle_blocker());
        }

        #[unsafe(method(toggleDevTools:))]
        fn toggle_dev_tools(&self, sender: Option<&AnyObject>) {
            self.with_sender(sender, |s| s.devtools.toggle(s));
        }

        #[unsafe(method(openConsole:))]
        fn open_console(&self, sender: Option<&AnyObject>) {
            self.with_sender(sender, |s| s.devtools.open_tab(s, crate::devtools::DevToolsTab::Console));
        }

        #[unsafe(method(inspectElementPicker:))]
        fn inspect_element_picker(&self, sender: Option<&AnyObject>) {
            self.with_sender(sender, |s| s.devtools.toggle_picker(s));
        }

        #[unsafe(method(openNetwork:))]
        fn open_network(&self, sender: Option<&AnyObject>) {
            self.with_sender(sender, |s| s.devtools.open_tab(s, crate::devtools::DevToolsTab::Network));
        }

        #[unsafe(method(fillPassword:))]
        fn fill_password(&self, sender: Option<&AnyObject>) {
            self.with_sender(sender, |s| s.passwords.fill_active(s));
        }

        #[unsafe(method(openPasswordManager:))]
        fn open_password_manager(&self, sender: Option<&AnyObject>) {
            self.with_sender(sender, |s| s.password_manager.open(s));
        }

        #[unsafe(method(copyGeneratedPassword:))]
        fn copy_generated_password(&self, sender: Option<&AnyObject>) {
            self.with_sender(sender, |s| s.passwords.copy_generated(s));
        }

        #[unsafe(method(lockPasswords:))]
        fn lock_passwords(&self, sender: Option<&AnyObject>) {
            self.with_sender(sender, |s| s.passwords.lock(s, true));
        }

        #[unsafe(method(revokeMcpClients:))]
        fn revoke_mcp_clients(&self, sender: Option<&AnyObject>) {
            self.with_sender(sender, |s| s.mcp_access.revoke_all(s));
        }

        #[unsafe(method(toggleChat:))]
        fn toggle_chat(&self, sender: Option<&AnyObject>) {
            self.with_sender(sender, |s| s.chat.toggle(s));
        }

        #[unsafe(method(pickElement:))]
        fn pick_element(&self, sender: Option<&AnyObject>) {
            self.with_sender(sender, |s| s.start_pick());
        }

        #[unsafe(method(resetEmulation:))]
        fn reset_emulation(&self, sender: Option<&AnyObject>) {
            self.with_sender(sender, |s| s.reset_emulation());
        }

        #[unsafe(method(toggleClaudeInteract:))]
        fn toggle_claude_interact(&self, sender: Option<&AnyObject>) {
            self.with_sender(sender, |s| s.toggle_claude_interact());
        }

        #[unsafe(method(checkForUpdates:))]
        fn check_for_updates(&self, sender: Option<&AnyObject>) {
            self.with_sender(sender, |s| s.check_for_updates());
        }
    }

    unsafe impl NSMenuItemValidation for ActionTarget {
        /// Validasi item menu terhadap jendela aktif (termasuk jendela privat) dan tab aktif.
        #[unsafe(method(validateMenuItem:))]
        fn validate_menu_item(&self, item: &NSMenuItem) -> Bool {
            let Some(state) = self.resolve_menu_item_state(item) else { return Bool::NO };
            let Some(action) = item.action() else { return Bool::YES };
            let is_private = state.is_private();
            let blank = state.active_tab_is_blank();

            if action == sel!(switchSpace:) {
                let idx = item.tag() as usize;
                if is_private {
                    item.setTitle(&NSString::from_str(&format!("Space {}", idx + 1)));
                    item.setState(NSControlStateValueOff);
                    return Bool::NO;
                }
                let b = state.browser.borrow();
                let spaces = b.spaces();
                if let Some(space) = spaces.get(idx) {
                    item.setTitle(&NSString::from_str(&format!("Space {}: {}", idx + 1, space.name)));
                    item.setState(if idx == b.active_space_index() {
                        NSControlStateValueOn
                    } else {
                        NSControlStateValueOff
                    });
                    return Bool::YES;
                }
                item.setTitle(&NSString::from_str(&format!("Space {}", idx + 1)));
                item.setState(NSControlStateValueOff);
                return Bool::NO;
            }
            if !menu_action_allowed(action, is_private, blank) {
                return Bool::NO;
            }
            if action == sel!(checkForUpdates:) {
                return Bool::new(!crate::updater::is_busy());
            }
            if action == sel!(findNext:) || action == sel!(findPrevious:) {
                return Bool::new(!state.find_query().is_empty());
            }
            if action == sel!(toggleClaudeInteract:) {
                let on = state.claude_interact.get();
                item.setState(if on { NSControlStateValueOn } else { NSControlStateValueOff });
                return Bool::YES;
            }
            if action == sel!(clearHistory:) {
                return Bool::new(!state.browser.borrow().history().is_empty());
            }
            if action == sel!(lockPasswords:) {
                return Bool::new(state.passwords.is_unlocked());
            }
            if action == sel!(toggleChat:) {
                let open = state.chat.is_open();
                item.setState(if open { NSControlStateValueOn } else { NSControlStateValueOff });
                return Bool::YES;
            }
            if action == sel!(toggleDevTools:) {
                let open = state.devtools.is_open();
                item.setState(if open { NSControlStateValueOn } else { NSControlStateValueOff });
                return Bool::YES;
            }
            for (kind_action, on, off) in [
                (sel!(togglePin:), "Unpin Tab", "Pin Tab"),
                (sel!(toggleFavorite:), "Remove from Favorites", "Add to Favorites"),
            ] {
                if action == kind_action {
                    let Some((kind, tab_blank)) = state.active_tab_kind() else { return Bool::NO };
                    let current = if kind_action == sel!(togglePin:) { TabKind::Pinned } else { TabKind::Favorite };
                    item.setTitle(&NSString::from_str(if kind == current { on } else { off }));
                    return Bool::new(!tab_blank);
                }
            }
            if action == sel!(toggleSidebar:) {
                let docked = state.ui.sidebar_mode() == crate::layout::SidebarMode::Docked;
                item.setTitle(&NSString::from_str(if docked { "Hide Sidebar" } else { "Show Sidebar" }));
                return Bool::YES;
            }
            if action == sel!(setPinnedURL:) {
                return Bool::new(state.active_saved_differs());
            }
            if action == sel!(resetEmulation:) {
                return Bool::new(state.active_emulated());
            }
            if action == sel!(deleteSpace:) || action == sel!(nextSpace:) || action == sel!(previousSpace:) {
                return Bool::new(state.browser.borrow().spaces().len() > 1);
            }
            if action != sel!(toggleBlocker:) {
                return Bool::YES;
            }
            let blocker = state.blocker_menu_state();
            item.setState(if blocker == Some(true) { NSControlStateValueOn } else { NSControlStateValueOff });
            Bool::new(blocker.is_some())
        }
    }

    unsafe impl NSControlTextEditingDelegate for ActionTarget {
        /// Panah, Enter, ⌘Enter, Escape, Tab, dan hapus di command bar.
        #[unsafe(method(control:textView:doCommandBySelector:))]
        fn do_command(&self, control: &NSControl, _text_view: &NSTextView, command: Sel) -> Bool {
            let Some(state) = self.ivars().state.upgrade() else { return Bool::NO };
            if !state.command_bar.is_input(control) {
                return Bool::NO;
            }
            Bool::new(state.command_bar.command(&state, command))
        }

        #[unsafe(method(controlTextDidBeginEditing:))]
        fn text_did_begin(&self, notification: &NSNotification) {
            self.with_command_bar_input(notification, |s| s.command_bar.style_editor());
        }

        #[unsafe(method(controlTextDidChange:))]
        fn text_did_change(&self, notification: &NSNotification) {
            self.with_command_bar_input(notification, |s| s.command_bar.text_did_change(s));
        }
    }

    unsafe impl NSTextFieldDelegate for ActionTarget {}

    unsafe impl NSWindowDelegate for ActionTarget {
        #[unsafe(method(windowDidResize:))]
        fn window_did_resize(&self, notification: &NSNotification) {
            self.with_main_window(notification, |s| {
                s.ui.relayout();
                s.layout_sidebar();
                s.command_bar.reposition(s);
            });
        }

        #[unsafe(method(windowDidResignKey:))]
        fn window_did_resign_key(&self, notification: &NSNotification) {
            self.with_command_bar_window(notification, |s| s.command_bar.dismiss_on_resign_key(s));
        }

        #[unsafe(method(windowWillClose:))]
        fn window_will_close(&self, notification: &NSNotification) {
            self.with_main_window(notification, |s| {
                if s.is_private() {
                    state::close_private_window(s);
                } else {
                    s.command_bar.close_if_open(s);
                }
            });
            let window = notification.object().map_or(std::ptr::null(), |o| Retained::as_ptr(&o).cast());
            self.with(|s| {
                s.password_manager.window_will_close(s, window);
                s.history_window.window_will_close(s, window);
            });
        }
    }
);

impl ActionTarget {
    pub fn new(mtm: MainThreadMarker, state: Weak<AppState>) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(TargetIvars { state });
        unsafe { msg_send![super(this), init] }
    }

    fn with(&self, f: impl FnOnce(&Rc<AppState>)) {
        if let Some(state) = self.ivars().state.upgrade() {
            f(&state);
        }
    }

    fn resolve_menu_item_state(&self, item: &NSMenuItem) -> Option<Rc<AppState>> {
        let mtm = MainThreadMarker::from(self);
        if is_main_menu_item(mtm, item)
            && let Some(active) = state::active_window_state(mtm)
        {
            return Some(active);
        }
        self.ivars().state.upgrade()
    }

    fn resolve_state(&self, sender: Option<&AnyObject>) -> Option<Rc<AppState>> {
        if let Some(item) = sender.and_then(|s| s.downcast_ref::<NSMenuItem>()) {
            return self.resolve_menu_item_state(item);
        }
        self.ivars().state.upgrade()
    }

    /// Menjalankan aksi pada `AppState` pemilik `keyWindow` bila pengirimnya
    /// berasal dari `mainMenu`, atau pada jendela sendiri untuk tombol/menu konteks.
    fn with_sender(&self, sender: Option<&AnyObject>, f: impl FnOnce(&Rc<AppState>)) {
        if let Some(state) = self.resolve_state(sender) {
            f(&state);
        }
    }

    /// Seperti `with`, hanya untuk notifikasi dari input command bar.
    fn with_command_bar_input(&self, notification: &NSNotification, f: impl FnOnce(&Rc<AppState>)) {
        self.with(|s| {
            if notification.object().is_some_and(|o| s.command_bar.is_input(&o)) {
                f(s);
            }
        });
    }

    /// Seperti `with`, hanya untuk notifikasi dari jendela command bar.
    fn with_command_bar_window(&self, notification: &NSNotification, f: impl FnOnce(&Rc<AppState>)) {
        self.with(|s| {
            if notification.object().is_some_and(|o| s.command_bar.is_window(&o)) {
                f(s);
            }
        });
    }

    /// Seperti `with`, hanya untuk notifikasi dari jendela utama.
    fn with_main_window(&self, notification: &NSNotification, f: impl FnOnce(&Rc<AppState>)) {
        self.with(|s| {
            if notification
                .object()
                .is_some_and(|o| std::ptr::eq(Retained::as_ptr(&o).cast::<u8>(), Retained::as_ptr(&s.ui.window).cast()))
            {
                f(s);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_window_disables_history_and_space_actions() {
        for action in [
            sel!(showHistory:),
            sel!(clearHistory:),
            sel!(clearWebsiteData:),
            sel!(newSpace:),
            sel!(renameSpace:),
            sel!(deleteSpace:),
            sel!(nextSpace:),
            sel!(previousSpace:),
            sel!(switchSpace:),
        ] {
            assert!(!menu_action_allowed(action, true, false), "{action:?} harus nonaktif di jendela privat");
            assert!(menu_action_allowed(action, false, false), "{action:?} harus boleh di jendela biasa");
        }
        assert!(menu_action_allowed(sel!(newPrivateWindow:), true, true));
        assert!(menu_action_allowed(sel!(findInPage:), true, false));
        assert!(menu_action_allowed(sel!(zoomIn:), true, false));
    }

    #[test]
    fn blank_tab_disables_find_zoom_and_reload_ignoring_cache() {
        for action in [
            sel!(findInPage:),
            sel!(findNext:),
            sel!(findPrevious:),
            sel!(reloadIgnoringCache:),
            sel!(zoomIn:),
            sel!(zoomOut:),
            sel!(zoomReset:),
        ] {
            assert!(!menu_action_allowed(action, false, true), "{action:?} harus nonaktif pada tab kosong");
            assert!(menu_action_allowed(action, false, false), "{action:?} harus aktif pada tab berisi halaman");
        }
    }
}
