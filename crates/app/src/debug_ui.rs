//! Pengait uji khusus build debug (`debug_ui` lewat socket kontrol): membuka,
//! mengetik, dan menekan tombol di command bar lewat field editor sungguhan,
//! mengirim aksi menu, dan membaca keadaan jendela. Tidak dikompilasi di build release.

use crate::state::AppState;
use browser_core::control::ControlResponse;
use browser_core::suggest::CommandBarMode;
use objc2::msg_send;
use objc2::runtime::Sel;
use objc2_app_kit::NSApplication;
use objc2_foundation::NSString;
use serde_json::{Value, json};
use std::ffi::CString;
use std::rc::Rc;

fn ok(data: Value) -> ControlResponse {
    ControlResponse::Ok(data)
}

fn err(message: &str) -> ControlResponse {
    ControlResponse::Error(message.into())
}

fn selector(name: Option<&str>) -> Option<Sel> {
    CString::new(name?).ok().map(|name| Sel::register(&name))
}

pub fn handle(state: &Rc<AppState>, action: &str, text: Option<&str>) -> ControlResponse {
    match action {
        "focus_address" => {
            state.ui.window.makeKeyAndOrderFront(None);
            state.focus_address();
            ok(command_bar_state(state))
        }
        // "new_tab" (bawaan) atau "current_tab".
        "command_bar_open" => {
            let mode = match text.unwrap_or("new_tab").trim() {
                "current_tab" => CommandBarMode::CurrentTab,
                _ => CommandBarMode::NewTab,
            };
            state.ui.window.makeKeyAndOrderFront(None);
            state.open_command_bar(mode);
            ok(command_bar_state(state))
        }
        // Satu insertText per huruf, seperti mengetik di keyboard.
        "command_bar_type" => {
            let Some(editor) = state.command_bar.input_editor() else {
                return err("command bar tidak sedang terbuka");
            };
            for ch in text.unwrap_or_default().chars() {
                let ch = NSString::from_str(&ch.to_string());
                let _: () = unsafe { msg_send![&*editor, insertText: &*ch] };
            }
            ok(command_bar_state(state))
        }
        // Selector field editor (mis. moveDown:, insertNewline:, cancelOperation:) atau "cmd_enter".
        "command_bar_key" => {
            if !state.command_bar.is_open() {
                return err("command bar tidak sedang terbuka");
            }
            if text == Some("cmd_enter") {
                state.command_bar.cmd_enter(state);
                return ok(command_bar_state(state));
            }
            let Some(editor) = state.command_bar.input_editor() else {
                return err("input command bar tidak sedang diedit");
            };
            let Some(sel) = selector(text) else { return err("selector tidak valid") };
            let _: () = unsafe { msg_send![&*editor, doCommandBySelector: sel] };
            ok(command_bar_state(state))
        }
        "command_bar_click_row" => {
            let Ok(index) = text.unwrap_or_default().parse::<usize>() else { return err("indeks baris tidak valid") };
            state.command_bar.row_clicked(state, index);
            ok(command_bar_state(state))
        }
        "command_bar_click_scrim" => {
            unsafe { state.ui.card.scrim_button().performClick(None) };
            ok(command_bar_state(state))
        }
        "command_bar_close" => {
            state.dismiss_command_bar();
            ok(command_bar_state(state))
        }
        "command_bar_state" => ok(command_bar_state(state)),
        // "<x>,<y>" (koordinat jendela): klik mouse sintetis lewat antrean event
        // aplikasi, jadi monitor event lokal ikut melihatnya. Kursor asli tidak bergerak.
        "click_at" => {
            let Some((x, y)) = text.unwrap_or_default().split_once(',') else { return err("format: <x>,<y>") };
            let (Ok(x), Ok(y)) = (x.trim().parse::<f64>(), y.trim().parse::<f64>()) else {
                return err("koordinat tidak valid");
            };
            let app = NSApplication::sharedApplication(state.mtm());
            let number = state.ui.window.windowNumber();
            let time = objc2_foundation::NSProcessInfo::processInfo().systemUptime();
            for kind in [objc2_app_kit::NSEventType::LeftMouseDown, objc2_app_kit::NSEventType::LeftMouseUp] {
                let event = objc2_app_kit::NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
                    kind,
                    objc2_foundation::NSPoint::new(x, y),
                    objc2_app_kit::NSEventModifierFlags::empty(),
                    time,
                    number,
                    None,
                    0,
                    1,
                    1.0,
                );
                if let Some(event) = event {
                    app.postEvent_atStart(&event, false);
                }
            }
            ok(json!({"posted": [x, y]}))
        }
        // Aksi menu milik my-browser, mis. showHistory:.
        "menu" => {
            let Some(sel) = selector(text) else { return err("selector tidak valid") };
            let app = NSApplication::sharedApplication(state.mtm());
            let sent = unsafe { app.sendAction_to_from(sel, Some(&state.ui.target), None) };
            ok(json!({"sent": sent}))
        }
        "windows" => {
            let app = NSApplication::sharedApplication(state.mtm());
            let windows: Vec<Value> = app
                .windows()
                .iter()
                .map(|w| {
                    json!({"title": w.title().to_string(), "visible": w.isVisible(), "key": w.isKeyWindow(), "number": w.windowNumber()})
                })
                .collect();
            ok(json!({"windows": windows}))
        }
        // Pesan seolah-olah dari tampilan jendela Riwayat.
        "history_message" => {
            state.history_window.handle(state, text.unwrap_or_default());
            ok(json!({}))
        }
        // Sheet (dialog) yang menempel dan yang masih terlihat.
        "sheets" => ok(sheets_state(state)),
        // Mengisi semua kolom yang bisa diedit di sheet (mis. master password).
        "sheet_fill" => {
            let app = NSApplication::sharedApplication(state.mtm());
            let mut filled = 0;
            for window in app.windows().iter() {
                let Some(sheet) = window.attachedSheet() else { continue };
                let Some(content) = sheet.contentView() else { continue };
                for field in views(&content).into_iter().filter_map(|v| v.downcast::<objc2_app_kit::NSTextField>().ok())
                {
                    if field.isEditable() {
                        field.setStringValue(&NSString::from_str(text.unwrap_or_default()));
                        filled += 1;
                    }
                }
            }
            ok(json!({"filled": filled}))
        }
        // Menekan tombol sheet lewat performClick (jalur yang sama dengan klik).
        "sheet_button" => {
            let title = text.unwrap_or_default();
            let app = NSApplication::sharedApplication(state.mtm());
            for window in app.windows().iter() {
                let Some(sheet) = window.attachedSheet() else { continue };
                let Some(content) = sheet.contentView() else { continue };
                if let Some(button) = views(&content).into_iter().find_map(|v| {
                    v.downcast::<objc2_app_kit::NSButton>().ok().filter(|b| b.title().to_string() == title)
                }) {
                    // SAFETY: main thread; sender boleh nil.
                    unsafe { button.performClick(None) };
                    return ok(json!({"clicked": title}));
                }
            }
            err("tombol sheet tidak ditemukan")
        }
        // Keluar lewat jalur normal (applicationWillTerminate menyimpan sesi dan riwayat).
        "quit" => {
            let app = NSApplication::sharedApplication(state.mtm());
            let block = block2::RcBlock::new(move || app.terminate(None));
            // SAFETY: dari main thread ke run loop main thread; balasan dikirim dulu.
            unsafe { objc2_foundation::NSRunLoop::mainRunLoop().performBlock(&block) };
            ok(json!({}))
        }
        // Host (dari tab dan riwayat) yang favicon-nya sudah ada di cache.
        "favicons" => {
            let cached: Vec<Value> = state
                .favicons
                .cached(state)
                .into_iter()
                .map(|(host, path)| json!({"host": host, "path": path.display().to_string()}))
                .collect();
            ok(json!({"cached": cached}))
        }
        "sidebar_state" => ok(sidebar_state(state)),
        // "<id>" mengklik baris; "<id>:close" mengklik tombol tutupnya (seperti
        // kursor di atas baris lalu klik), lewat performClick tombol sungguhan.
        "sidebar_click" => {
            let text = text.unwrap_or_default();
            let (id, part) = text.split_once(':').unwrap_or((text, ""));
            if id == "address" {
                unsafe { state.ui.sidebar.display_button().performClick(None) };
                return ok(json!({"clicked": text}));
            }
            if id == "toggle" {
                unsafe { state.ui.sidebar.toggle_button().performClick(None) };
                return ok(json!({"clicked": text}));
            }
            if id == "interact_off" {
                unsafe { state.ui.sidebar.interact_off_button().performClick(None) };
                return ok(json!({"clicked": text}));
            }
            if id == "new_space" {
                unsafe { state.ui.sidebar.new_space_button().performClick(None) };
                return ok(json!({"clicked": text}));
            }
            if id == "space" {
                let Ok(space_id) = part.parse::<u64>() else { return err("id space tidak valid") };
                let pill = state.ui.sidebar.space_pills().iter().find(|p| p.id == space_id).map(|p| p.view.clone());
                let Some(pill) = pill else { return err("pill space tidak ada di sidebar") };
                unsafe { pill.performClick(None) };
                return ok(json!({"clicked": text}));
            }
            let Ok(id) = id.parse::<u64>() else { return err("id tab tidak valid") };
            let target = state.ui.sidebar.rows().iter().find(|r| r.info.id.0 == id).map(|r| r.view.clone());
            let Some(row) = target else { return err("baris tab tidak ada di sidebar") };
            match part {
                "" => unsafe { row.performClick(None) },
                "close" => {
                    row.set_hover(true);
                    let Some(close) = row.close_button() else { return err("baris tanpa tombol tutup") };
                    unsafe { close.performClick(None) };
                }
                _ => return err("bagian baris tidak dikenal"),
            }
            ok(json!({"clicked": text}))
        }
        "switch_space" => {
            let target = text.unwrap_or_default().trim();
            if target.is_empty() {
                return err("butuh nama, indeks, atau id:<n> Space");
            }
            let switched = if let Some(raw_id) = target.strip_prefix("id:") {
                let Ok(id) = raw_id.parse::<u64>() else { return err("id space tidak valid") };
                if state.browser.borrow().space_by_id(id).is_none() {
                    return err("Space tidak ditemukan");
                }
                state.switch_space_by_id(id)
            } else if let Some(idx) = state.browser.borrow().find_space_by_name(target) {
                state.switch_space(idx)
            } else if let Ok(idx) = target.parse::<usize>() {
                if idx >= state.browser.borrow().spaces().len() {
                    return err("indeks Space di luar batas");
                }
                state.switch_space(idx)
            } else {
                return err("Space tidak ditemukan");
            };
            let mut out = sidebar_state(state);
            out["switched"] = json!(switched);
            ok(out)
        }
        "window_layout" => ok(window_layout(state)),
        // "<id>": menggambar ulang sidebar seolah kursor diam di tengah baris itu,
        // lalu melaporkan baris yang tombol tutupnya tampil.
        "sidebar_rerender_pointer" => {
            let Ok(id) = text.unwrap_or_default().parse::<u64>() else { return err("id tidak valid") };
            let found = state.ui.sidebar.rows().iter().find(|r| r.info.id.0 == id).map(|r| r.view.clone());
            let Some(row) = found else { return err("baris tidak ada") };
            let frame = row.convertRect_toView(row.bounds(), None);
            let point = objc2_foundation::NSPoint::new(
                frame.origin.x + frame.size.width / 2.0,
                frame.origin.y + frame.size.height / 2.0,
            );
            let (model, spaces, active_space_index) = {
                let b = state.browser.borrow();
                (
                    browser_core::sidebar::sidebar_model(b.tabs()),
                    b.spaces().into_iter().cloned().collect::<Vec<_>>(),
                    b.active_space_index(),
                )
            };
            state.ui.sidebar.render(
                &model,
                &spaces,
                active_space_index,
                &state.favicons,
                &state.ui.target,
                Some(point),
            );
            let visible: Vec<u64> =
                state.ui.sidebar.rows().iter().filter(|r| r.view.close_visible()).map(|r| r.info.id.0).collect();
            ok(json!({"close_visible": visible}))
        }
        // Kursor masuk ke pita tepi kiri (penangan yang sama dengan tracking area).
        "sidebar_hover_edge" => {
            state.edge_hover(true);
            ok(json!({}))
        }
        // Kursor keluar dari sidebar yang melayang.
        "sidebar_leave_overlay" => {
            state.edge_hover(false);
            state.sidebar_hover(false);
            ok(window_layout(state))
        }
        // "<lebar>": sama dengan menyeret pegangan lalu melepasnya di lebar itu.
        "sidebar_resize" => {
            let Ok(width) = text.unwrap_or_default().parse::<f64>() else { return err("lebar tidak valid") };
            let from = state.ui.sidebar_width();
            state.resize_sidebar(width - from, true);
            ok(window_layout(state))
        }
        // "<id>:<favorite|pinned|today>:<posisi>": sama dengan melepas tab
        // yang diseret di posisi itu (memanggil state.place_tab).
        // "<id>:<id_tujuan>": melepas tab di atas baris tujuan lewat jalur
        // geometri lepasan yang sebenarnya.
        "sidebar_drop_before" => {
            let Some((id, target)) = text.unwrap_or_default().split_once(':') else {
                return err("format: <id>:<id_tujuan>");
            };
            let (Ok(id), Ok(target)) = (id.parse::<u64>(), target.parse::<u64>()) else { return err("id tidak valid") };
            let Some(me) = state.me() else { return err("state hilang") };
            let dropped = state.ui.sidebar.debug_drop_before(&me, id, target);
            ok(json!({"dropped": dropped}))
        }
        "sidebar_drop" => {
            use browser_core::tabs::TabKind;
            let parts: Vec<&str> = text.unwrap_or_default().split(':').collect();
            let [id, kind, at] = parts[..] else { return err("format: <id>:<favorite|pinned|today>:<posisi>") };
            let (Ok(id), Ok(at)) = (id.parse::<u64>(), at.parse::<usize>()) else {
                return err("id atau posisi tidak valid");
            };
            let kind = match kind {
                "favorite" => TabKind::Favorite,
                "pinned" => TabKind::Pinned,
                "today" => TabKind::Today,
                _ => return err("bagian tidak dikenal"),
            };
            state.place_tab(id, kind, at);
            ok(json!({"dropped": id}))
        }
        // "<id>:<judul item>" atau "<id>:<submenu>:<item>": menjalankan item menu
        // konteks baris itu, seperti klik kanan lalu memilih item tersebut.
        "sidebar_menu" => {
            let text = text.unwrap_or_default();
            let Some((id, rest)) = text.split_once(':') else { return err("format: <id>:<judul item>") };
            let Ok(id) = id.parse::<u64>() else { return err("id tab tidak valid") };
            let row = state.ui.sidebar.rows().iter().find(|r| r.info.id.0 == id).map(|r| r.view.clone());
            let Some(row) = row else { return err("baris tab tidak ada di sidebar") };
            let Some(menu) = row.menu() else { return err("baris tanpa menu konteks") };
            let (title, sub_title) = match rest.split_once(':') {
                Some((parent, child)) => (parent, Some(child)),
                None => (rest, None),
            };
            let titles: Vec<String> = menu.itemArray().iter().map(|i| i.title().to_string()).collect();
            let Some(index) = titles.iter().position(|t| t == title) else {
                return err(&format!("item tidak ada; tersedia: {}", titles.join(", ")));
            };
            let Some(item) = menu.itemAtIndex(index as isize) else { return err("item menu tidak ada") };
            if !item.isEnabled() {
                return err("item menu nonaktif");
            }
            if let Some(sub_title) = sub_title {
                let Some(sub) = item.submenu() else { return err("item tidak punya submenu") };
                let sub_titles: Vec<String> = sub.itemArray().iter().map(|i| i.title().to_string()).collect();
                let Some(sub_idx) = sub_titles.iter().position(|t| t == sub_title) else {
                    return err(&format!("subitem tidak ada; tersedia: {}", sub_titles.join(", ")));
                };
                if !sub.itemAtIndex(sub_idx as isize).is_some_and(|i| i.isEnabled()) {
                    return err("subitem menu nonaktif");
                }
                sub.performActionForItemAtIndex(sub_idx as isize);
            } else {
                menu.performActionForItemAtIndex(index as isize);
            }
            ok(json!({"performed": rest}))
        }
        // "<lebar>x<tinggi>" mengubah ukuran area isi jendela (seperti menyeret pojoknya).
        "window_size" => {
            let Some((w, h)) = text.unwrap_or_default().split_once('x') else { return err("format: <lebar>x<tinggi>") };
            let (Ok(w), Ok(h)) = (w.parse::<f64>(), h.parse::<f64>()) else { return err("ukuran tidak valid") };
            state.ui.window.setContentSize(objc2_foundation::NSSize::new(w, h));
            ok(window_layout(state))
        }
        _ => err("aksi debug_ui tidak dikenal"),
    }
}

fn views(root: &objc2_app_kit::NSView) -> Vec<objc2::rc::Retained<objc2_app_kit::NSView>> {
    let mut out = Vec::new();
    for sub in root.subviews().iter() {
        out.extend(views(&sub));
        out.push(sub);
    }
    out
}

fn sheet_json(sheet: &objc2_app_kit::NSWindow) -> Value {
    let all = sheet.contentView().map(|c| views(&c)).unwrap_or_default();
    let texts: Vec<String> = all
        .iter()
        .filter_map(|v| v.downcast_ref::<objc2_app_kit::NSTextField>())
        .filter(|f| !f.isEditable())
        .map(|f| f.stringValue().to_string())
        .filter(|t| !t.is_empty())
        .collect();
    let buttons: Vec<String> = all
        .iter()
        .filter_map(|v| v.downcast_ref::<objc2_app_kit::NSButton>())
        .map(|b| b.title().to_string())
        .filter(|t| !t.is_empty())
        .collect();
    json!({"visible": sheet.isVisible(), "texts": texts, "buttons": buttons})
}

fn sheets_state(state: &AppState) -> Value {
    let app = NSApplication::sharedApplication(state.mtm());
    let windows = app.windows();
    let attached: Vec<Value> = windows.iter().filter_map(|w| w.attachedSheet()).map(|s| sheet_json(&s)).collect();
    let visible_sheets: Vec<Value> =
        windows.iter().filter(|w| w.isSheet() && w.isVisible()).map(|s| sheet_json(&s)).collect();
    json!({"attached": attached, "visible_sheet_windows": visible_sheets})
}

fn command_bar_state(state: &AppState) -> Value {
    let (text, selection, editing) = state.command_bar.input_state();
    let mode = match state.command_bar.mode() {
        CommandBarMode::NewTab => "new_tab",
        CommandBarMode::CurrentTab => "current_tab",
    };
    let (rows, selected) = state.command_bar.rows();
    let rows: Vec<Value> = rows
        .iter()
        .map(|r| {
            json!({
                "section": format!("{:?}", r.section),
                "kind": format!("{:?}", r.kind),
                "title": r.title,
                "detail": r.detail,
                "url": r.url.as_ref().map(|u| u.as_str()),
                "fill": r.fill,
            })
        })
        .collect();
    json!({
        "open": state.command_bar.is_open(),
        "mode": mode,
        "text": text,
        "selection": selection,
        "editing": editing,
        "frame": state.command_bar.frame().map(rect_json),
        "scrim_visible": state.ui.card.scrim_visible(),
        "rows": rows,
        "selected": selected,
    })
}

fn rect_json(r: objc2_foundation::NSRect) -> Value {
    json!([r.origin.x, r.origin.y, r.size.width, r.size.height])
}

fn sidebar_state(state: &AppState) -> Value {
    use browser_core::tabs::TabKind;
    let rows = state.ui.sidebar.rows();
    let section = |kind: TabKind| -> Vec<Value> {
        rows.iter()
            .filter(|r| r.info.kind == kind)
            .map(|r| {
                let frame = r.view.convertRect_toView(r.view.bounds(), None);
                json!({
                    "id": r.info.id.0,
                    "title": r.info.title,
                    "url": r.info.url,
                    "active": r.info.active,
                    "asleep": r.info.asleep,
                    "loading": r.info.loading,
                    "playing": r.info.playing,
                    "icon": if r.favicon { "favicon" } else { "monogram" },
                    "frame": rect_json(frame),
                    "title_lines": r.view.title_lines(),
                })
            })
            .collect()
    };
    let (active_space, spaces) = {
        let b = state.browser.borrow();
        let active = b.space();
        let active_json = json!({
            "index": b.active_space_index(),
            "id": active.id,
            "name": active.name,
            "theme": active.theme,
        });
        let pills = state.ui.sidebar.space_pills();
        let list: Vec<Value> = b
            .spaces()
            .into_iter()
            .enumerate()
            .map(|(i, s)| {
                let pill = pills.iter().find(|p| p.id == s.id);
                let frame = pill.map(|p| rect_json(p.view.convertRect_toView(p.view.bounds(), None)));
                json!({
                    "index": i,
                    "id": s.id,
                    "name": s.name,
                    "theme": s.theme,
                    "active": i == b.active_space_index(),
                    "collapsed": pill.is_some_and(|p| p.collapsed),
                    "frame": frame,
                })
            })
            .collect();
        (active_json, list)
    };
    json!({
        "active_space": active_space,
        "spaces": spaces,
        "favorites": section(TabKind::Favorite),
        "pinned": section(TabKind::Pinned),
        "today": section(TabKind::Today),
        "interact_pill": state.ui.sidebar.interact_visible(),
    })
}

fn window_layout(state: &AppState) -> Value {
    use crate::layout::SidebarMode;
    let (sidebar, card, panel) = state.ui.frames_in_window();
    let mode = match state.ui.sidebar_mode() {
        SidebarMode::Docked => "docked",
        SidebarMode::Hidden => "hidden",
        SidebarMode::Overlay => "overlay",
    };
    let (progress_visible, progress) = state.ui.card.progress_state();
    json!({
        "mode": mode,
        "sidebar": rect_json(sidebar),
        "card": rect_json(card),
        "panel": panel.map(rect_json),
        "traffic_lights_hidden": state.ui.traffic_lights_hidden(),
        "outline": state.ui.card.outline_visible(),
        "toast": state.ui.card.toast_text(),
        "empty_state": state.ui.card.empty_visible(),
        "progress_visible": progress_visible,
        "progress": progress,
        "theme": state.ui.theme_id(),
        "lights_center": state.ui.traffic_light_center(),
        "movable_by_background": state.ui.window.isMovableByWindowBackground(),
        "command_bar_open": state.command_bar.is_open(),
        "scrim_visible": state.ui.card.scrim_visible(),
        "back_frame": rect_json(state.ui.sidebar.back.convertRect_toView(state.ui.sidebar.back.bounds(), None)),
        "display_frame": rect_json(state.ui.sidebar.display_frame_in_window()),
        "backdrop": state.ui.backdrop_info(),
    })
}
