//! Panel Developer Tools bawaan (Elements, Console + REPL, Network) ala Chrome.
//!
//! Memakai `PanelView` terpisah (WKWebView non-persistent lokal) dengan bridge
//! JSON. Saat tertutup, tidak ada panel maupun timer polling yang berjalan.

use crate::layout;
use crate::state::AppState;
use block2::RcBlock;
use browser_core::devtools_scripts as ds;
use browser_core::engine::Page;
use browser_core::settings::DevToolsDock;
use browser_core::tabs::TabId;
use engine_webkit::{PanelView, WebKitPage};
use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2_app_kit::{NSPasteboard, NSPasteboardTypeString};
use objc2_foundation::{NSRunLoop, NSRunLoopCommonModes, NSString, NSTimer};
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::ptr::NonNull;
use std::rc::Rc;

const PANEL_HTML: &str = include_str!("devtools_panel.html");
/// Interval sinkronisasi delta console/network/picker saat DevTools terbuka.
const POLL_SECS: f64 = 0.25;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DevToolsTab {
    #[default]
    Elements,
    Console,
    Network,
}

impl DevToolsTab {
    fn as_str(self) -> &'static str {
        match self {
            Self::Elements => "elements",
            Self::Console => "console",
            Self::Network => "network",
        }
    }

    fn from_str(s: &str) -> Option<Self> {
        match s {
            "elements" => Some(Self::Elements),
            "console" => Some(Self::Console),
            "network" => Some(Self::Network),
            _ => None,
        }
    }
}

fn dock_str(dock: DevToolsDock) -> &'static str {
    match dock {
        DevToolsDock::Bottom => "bottom",
        DevToolsDock::Right => "right",
    }
}

pub struct DevTools {
    panel: RefCell<Option<PanelView>>,
    timer: RefCell<Option<Retained<NSTimer>>>,
    dock: Cell<DevToolsDock>,
    height: Cell<f64>,
    width: Cell<f64>,
    active_tab: Cell<DevToolsTab>,
    ready: Cell<bool>,
    pending_inspect: Cell<Option<(f64, f64)>>,
    pending_picker: Cell<bool>,
    tracked_tab: Cell<Option<u64>>,
    last_seq: Cell<u64>,
    last_clear_seq: Cell<u64>,
    resource_offset: Cell<usize>,
    poll_in_flight: Cell<bool>,
    preserve_console: Cell<bool>,
    preserve_network: Cell<bool>,
    picker_active: Cell<bool>,
    /// Naik setiap tab berganti, reset, atau panel ditutup agar callback JS lama dibuang.
    generation: Cell<u64>,
}

impl Default for DevTools {
    fn default() -> Self {
        Self {
            panel: RefCell::new(None),
            timer: RefCell::new(None),
            dock: Cell::new(DevToolsDock::Bottom),
            height: Cell::new(300.0),
            width: Cell::new(420.0),
            active_tab: Cell::new(DevToolsTab::Elements),
            ready: Cell::new(false),
            pending_inspect: Cell::new(None),
            pending_picker: Cell::new(false),
            tracked_tab: Cell::new(None),
            last_seq: Cell::new(0),
            last_clear_seq: Cell::new(0),
            resource_offset: Cell::new(0),
            poll_in_flight: Cell::new(false),
            preserve_console: Cell::new(false),
            preserve_network: Cell::new(false),
            picker_active: Cell::new(false),
            generation: Cell::new(0),
        }
    }
}

impl DevTools {
    pub fn init_from_settings(&self, dock: DevToolsDock, height: f64, width: f64) {
        self.dock.set(dock);
        self.height.set(height.max(layout::DEVTOOLS_HEIGHT_MIN));
        self.width.set(width.max(layout::DEVTOOLS_WIDTH_MIN));
    }

    pub fn is_open(&self) -> bool {
        self.panel.borrow().is_some()
    }

    pub fn dock(&self) -> DevToolsDock {
        self.dock.get()
    }

    pub fn size_for(&self, dock: DevToolsDock) -> f64 {
        match dock {
            DevToolsDock::Bottom => self.height.get(),
            DevToolsDock::Right => self.width.get(),
        }
    }

    pub fn toggle(&self, state: &Rc<AppState>) {
        if self.is_open() {
            self.close(state);
        } else {
            self.open_tab(state, self.active_tab.get());
        }
    }

    pub fn open_tab(&self, state: &Rc<AppState>, tab: DevToolsTab) {
        self.active_tab.set(tab);
        if self.is_open() {
            self.send_json(&json!({ "type": "set_tab", "tab": tab.as_str() }));
            if let Some(panel) = self.panel.borrow().as_ref() {
                state.ui.window.makeFirstResponder(Some(&panel.view()));
            }
            return;
        }
        self.open(state);
    }

    /// Membuka DevTools di tab Elements dan langsung menyorot elemen pada titik klik `(x, y)`.
    pub fn open_inspect_at(&self, state: &Rc<AppState>, x: f64, y: f64) {
        self.active_tab.set(DevToolsTab::Elements);
        self.pending_inspect.set(Some((x, y)));
        if !self.is_open() {
            self.open(state);
        } else if self.ready.get() {
            self.run_pending_actions(state);
        }
    }

    /// Membuka DevTools jika belum terbuka lalu mengaktifkan/mematikan Element Picker.
    pub fn toggle_picker(&self, state: &Rc<AppState>) {
        if !self.is_open() {
            self.active_tab.set(DevToolsTab::Elements);
            self.pending_picker.set(true);
            self.open(state);
            return;
        }
        if !self.ready.get() {
            self.pending_picker.set(true);
            return;
        }
        let next = !self.picker_active.get();
        self.set_picker(state, next);
    }

    fn open(&self, state: &Rc<AppState>) {
        let Some(mtm) = MainThreadMarker::new() else { return };
        // Saat dock di kanan, tutup Ask Claude supaya kartu halaman tidak terjepit.
        if self.dock.get() == DevToolsDock::Right && state.chat.is_open() {
            state.chat.close_if_open(state);
        }
        self.ready.set(false);
        self.reset_cursors();
        let weak = Rc::downgrade(state);
        let panel = PanelView::new(
            mtm,
            PANEL_HTML,
            Box::new(move |text| {
                if let Some(state) = weak.upgrade() {
                    state.devtools.handle_message(&state, &text);
                }
            }),
        );
        let view = panel.view();
        *self.panel.borrow_mut() = Some(panel);
        let dock = self.dock.get();
        state.ui.set_devtools(Some(view), dock, self.size_for(dock));
        state.layout_sidebar();
        self.start_timer(state);
    }

    pub fn close(&self, state: &Rc<AppState>) {
        if !self.is_open() {
            return;
        }
        self.stop_timer();
        self.cleanup_active_page(state);
        self.bump_generation();
        self.ready.set(false);
        self.picker_active.set(false);
        self.pending_inspect.set(None);
        self.pending_picker.set(false);
        let panel = self.panel.borrow_mut().take();
        state.ui.set_devtools(None, self.dock.get(), self.size_for(self.dock.get()));
        state.layout_sidebar();
        drop(panel);
    }

    /// Dipanggil saat panel Ask Claude dibuka: jika DevTools sedang di-dock
    /// di kanan, pindahkan ke bawah atau tutup? Kita tutup agar slot kanan bersih.
    pub fn close_if_docked_right(&self, state: &Rc<AppState>) {
        if self.is_open() && self.dock.get() == DevToolsDock::Right {
            self.close(state);
        }
    }

    pub fn on_active_tab_changed(&self, state: &Rc<AppState>) {
        if !self.is_open() {
            return;
        }
        let active_id = state.active_tab_id();
        if self.tracked_tab.get() == active_id {
            return;
        }
        self.cleanup_tab_by_id(state, self.tracked_tab.get());
        self.tracked_tab.set(active_id);
        self.reset_cursors();
        self.picker_active.set(false);
        self.send_json(&json!({ "type": "set_picker", "active": false }));
        let has_page = self.active_page_available(state);
        self.send_json(&json!({
            "type": "reset",
            "has_page": has_page,
            "preserve_console": false,
            "preserve_network": false,
        }));
        if has_page && self.ready.get() {
            self.fetch_dom_root(state);
            self.poll_now(state);
        }
    }

    pub fn on_page_navigated(&self, url: &str) {
        if !self.is_open() || !self.ready.get() {
            return;
        }
        self.reset_cursors();
        self.picker_active.set(false);
        self.send_json(&json!({ "type": "set_picker", "active": false }));
        self.send_json(&json!({
            "type": "reset",
            "has_page": true,
            "preserve_console": self.preserve_console.get(),
            "preserve_network": self.preserve_network.get(),
            "nav_url": url,
        }));
    }

    pub fn on_page_load_finished(&self, state: &Rc<AppState>) {
        if !self.is_open() || !self.ready.get() {
            return;
        }
        if self.active_page_available(state) {
            self.fetch_dom_root(state);
            self.poll_now(state);
        }
    }

    pub fn resize(&self, state: &Rc<AppState>, size: f64, done: bool) {
        let dock = self.dock.get();
        let clamped = match dock {
            DevToolsDock::Bottom => size.max(layout::DEVTOOLS_HEIGHT_MIN),
            DevToolsDock::Right => size.max(layout::DEVTOOLS_WIDTH_MIN),
        };
        match dock {
            DevToolsDock::Bottom => self.height.set(clamped),
            DevToolsDock::Right => self.width.set(clamped),
        }
        state.ui.set_devtools_size(clamped);
        state.layout_sidebar();
        if done {
            state.save_devtools_settings(dock, self.height.get(), self.width.get());
        }
    }

    fn toggle_dock(&self, state: &Rc<AppState>) {
        let next = match self.dock.get() {
            DevToolsDock::Bottom => DevToolsDock::Right,
            DevToolsDock::Right => DevToolsDock::Bottom,
        };
        if next == DevToolsDock::Right && state.chat.is_open() {
            state.chat.close_if_open(state);
        }
        self.dock.set(next);
        state.ui.set_devtools_dock(next, self.size_for(next));
        state.layout_sidebar();
        self.send_json(&json!({ "type": "set_dock", "dock": dock_str(next) }));
        state.save_devtools_settings(next, self.height.get(), self.width.get());
    }

    fn start_timer(&self, state: &Rc<AppState>) {
        self.stop_timer();
        let weak = Rc::downgrade(state);
        let block = RcBlock::new(move |_timer: NonNull<NSTimer>| {
            if let Some(state) = weak.upgrade() {
                state.devtools.poll_now(&state);
            }
        });
        let timer = unsafe { NSTimer::timerWithTimeInterval_repeats_block(POLL_SECS, true, &block) };
        unsafe { NSRunLoop::currentRunLoop().addTimer_forMode(&timer, NSRunLoopCommonModes) };
        *self.timer.borrow_mut() = Some(timer);
    }

    fn stop_timer(&self) {
        if let Some(timer) = self.timer.borrow_mut().take() {
            timer.invalidate();
        }
    }

    fn bump_generation(&self) -> u64 {
        let g = self.generation.get().wrapping_add(1);
        self.generation.set(g);
        g
    }

    fn reset_cursors(&self) {
        self.bump_generation();
        self.last_seq.set(0);
        self.last_clear_seq.set(0);
        self.resource_offset.set(0);
        self.poll_in_flight.set(false);
    }

    fn send_json(&self, val: &Value) {
        if let Some(panel) = self.panel.borrow().as_ref() {
            panel.send(&val.to_string());
        }
    }

    fn active_page_available(&self, state: &Rc<AppState>) -> bool {
        let browser = state.browser.borrow();
        browser.page(browser.tabs().active()).is_some()
    }

    fn with_active_page<R>(&self, state: &Rc<AppState>, f: impl FnOnce(&WebKitPage) -> R) -> Option<R> {
        let browser = state.browser.borrow();
        browser.page(browser.tabs().active()).map(f)
    }

    fn cleanup_active_page(&self, state: &Rc<AppState>) {
        let _ = self.with_active_page(state, |p| p.run_script(&ds::dom_cleanup()));
    }

    fn cleanup_tab_by_id(&self, state: &Rc<AppState>, tab_id: Option<u64>) {
        let Some(id) = tab_id else { return };
        let browser = state.browser.borrow();
        if let Some(page) = browser.page(TabId(id)) {
            page.run_script(&ds::dom_cleanup());
        }
    }

    fn handle_message(&self, state: &Rc<AppState>, raw: &str) {
        let Ok(msg) = serde_json::from_str::<Value>(raw) else { return };
        let Some(kind) = msg.get("type").and_then(Value::as_str) else { return };
        match kind {
            "ready" => {
                self.ready.set(true);
                self.tracked_tab.set(state.active_tab_id());
                let has_page = self.active_page_available(state);
                self.send_json(&json!({
                    "type": "init",
                    "tab": self.active_tab.get().as_str(),
                    "dock": dock_str(self.dock.get()),
                    "has_page": has_page,
                    "preserve_console": self.preserve_console.get(),
                    "preserve_network": self.preserve_network.get(),
                }));
                if has_page {
                    self.fetch_dom_root(state);
                    self.poll_now(state);
                    self.run_pending_actions(state);
                }
            }
            "close" => self.close(state),
            "switch_tab" => {
                if let Some(tab) = msg.get("tab").and_then(Value::as_str).and_then(DevToolsTab::from_str) {
                    self.active_tab.set(tab);
                    if tab == DevToolsTab::Elements && self.active_page_available(state) {
                        self.fetch_dom_root(state);
                    }
                }
            }
            "toggle_dock" => self.toggle_dock(state),
            "reload_page" => state.reload_or_stop(),
            "toggle_picker" => self.set_picker(state, !self.picker_active.get()),
            "dom_root" => self.fetch_dom_root(state),
            "dom_children" => {
                if let Some(id) = msg.get("id").and_then(Value::as_u64) {
                    self.eval_to_panel(state, &ds::dom_children(id as u32), "dom_children");
                }
            }
            "dom_inspect" => {
                if let Some(id) = msg.get("id").and_then(Value::as_u64) {
                    self.eval_to_panel(state, &ds::dom_inspect_node(id as u32), "dom_detail");
                }
            }
            "dom_reveal" => {
                if let Some(id) = msg.get("id").and_then(Value::as_u64) {
                    self.eval_to_panel(state, &ds::dom_reveal(id as u32), "dom_reveal");
                }
            }
            "dom_search" => {
                if let Some(q) = msg.get("query").and_then(Value::as_str) {
                    self.eval_to_panel(state, &ds::dom_search(q), "dom_search");
                }
            }
            "dom_highlight" => {
                let id = msg.get("id").and_then(Value::as_u64).map(|n| n as u32);
                let _ = self.with_active_page(state, |p| p.run_script(&ds::dom_highlight(id)));
            }
            "dom_set_style" => {
                if let (Some(id), Some(prop), Some(value)) = (
                    msg.get("id").and_then(Value::as_u64),
                    msg.get("prop").and_then(Value::as_str),
                    msg.get("value").and_then(Value::as_str),
                ) {
                    self.eval_to_panel(state, &ds::dom_set_style(id as u32, prop, value), "dom_mutated");
                }
            }
            "dom_set_attr" => {
                if let (Some(id), Some(name)) =
                    (msg.get("id").and_then(Value::as_u64), msg.get("name").and_then(Value::as_str))
                {
                    let val = msg.get("value").and_then(Value::as_str);
                    self.eval_to_panel(state, &ds::dom_set_attribute(id as u32, name, val), "dom_mutated");
                }
            }
            "dom_set_text" => {
                if let (Some(id), Some(text)) =
                    (msg.get("id").and_then(Value::as_u64), msg.get("text").and_then(Value::as_str))
                {
                    self.eval_to_panel(state, &ds::dom_set_text(id as u32, text), "dom_mutated");
                }
            }
            "dom_delete" => {
                if let Some(id) = msg.get("id").and_then(Value::as_u64) {
                    let weak = Rc::downgrade(state);
                    let gen_id = self.generation.get();
                    let _ = self.with_active_page(state, |p| {
                        p.evaluate(
                            &ds::dom_delete_node(id as u32),
                            Box::new(move |_| {
                                if let Some(state) = weak.upgrade()
                                    && state.devtools.generation.get() == gen_id
                                {
                                    state.devtools.fetch_dom_root(&state);
                                }
                            }),
                        );
                    });
                }
            }
            "dom_copy_html" => {
                if let Some(id) = msg.get("id").and_then(Value::as_u64) {
                    let weak = Rc::downgrade(state);
                    let _ = self.with_active_page(state, |p| {
                        p.evaluate(
                            &ds::dom_outer_html(id as u32),
                            Box::new(move |res| {
                                let Some(state) = weak.upgrade() else { return };
                                if let Ok(raw) = res
                                    && let Ok(val) = serde_json::from_str::<Value>(&raw)
                                    && let Some(html) = val.get("html").and_then(Value::as_str)
                                {
                                    copy_to_pasteboard(html);
                                    state.devtools.send_json(&json!({ "type": "copied", "label": "outerHTML copied" }));
                                }
                            }),
                        );
                    });
                }
            }
            "console_clear" => {
                let _ = self.with_active_page(state, |p| p.run_script(&ds::clear_console()));
            }
            "network_clear" => {
                let _ = self.with_active_page(state, |p| p.run_script(&ds::clear_network()));
            }
            "set_preserve" => {
                let val = msg.get("value").and_then(Value::as_bool).unwrap_or(false);
                match msg.get("kind").and_then(Value::as_str) {
                    Some("console") => self.preserve_console.set(val),
                    Some("network") => self.preserve_network.set(val),
                    _ => {}
                }
            }
            "console_eval" => {
                if let Some(code) = msg.get("code").and_then(Value::as_str) {
                    self.run_console_eval(state, code);
                }
            }
            "copy_text" => {
                if let Some(text) = msg.get("text").and_then(Value::as_str) {
                    copy_to_pasteboard(text);
                }
            }
            _ => {}
        }
    }

    fn run_pending_actions(&self, state: &Rc<AppState>) {
        if let Some((x, y)) = self.pending_inspect.take() {
            self.eval_to_panel(state, &ds::dom_inspect_at(x, y), "dom_reveal");
        }
        if self.pending_picker.replace(false) {
            self.set_picker(state, true);
        }
    }

    fn set_picker(&self, state: &Rc<AppState>, active: bool) {
        self.picker_active.set(active);
        self.send_json(&json!({ "type": "set_picker", "active": active }));
        let script = if active { ds::dom_start_picker() } else { ds::dom_stop_picker() };
        let _ = self.with_active_page(state, |p| p.run_script(&script));
        if active && let Some(view) = state.ui.shown_view() {
            state.ui.window.makeFirstResponder(Some(&view));
        }
    }

    fn fetch_dom_root(&self, state: &Rc<AppState>) {
        self.eval_to_panel(state, &ds::dom_root(), "dom_root");
    }

    fn eval_to_panel(&self, state: &Rc<AppState>, script: &str, msg_type: &'static str) {
        let weak = Rc::downgrade(state);
        let gen_id = self.generation.get();
        let _ = self.with_active_page(state, |p| {
            p.evaluate(
                script,
                Box::new(move |res| {
                    let Some(state) = weak.upgrade() else { return };
                    if state.devtools.generation.get() != gen_id {
                        return;
                    }
                    if let Ok(raw) = res
                        && let Ok(data) = serde_json::from_str::<Value>(&raw)
                    {
                        state.devtools.send_json(&json!({ "type": msg_type, "data": data }));
                    }
                }),
            );
        });
    }

    fn run_console_eval(&self, state: &Rc<AppState>, code: &str) {
        let weak = Rc::downgrade(state);
        let gen_id = self.generation.get();
        let _ = self.with_active_page(state, |p| {
            p.evaluate_async(
                &ds::console_eval(code),
                Box::new(move |res| {
                    let Some(state) = weak.upgrade() else { return };
                    if state.devtools.generation.get() != gen_id {
                        return;
                    }
                    match res {
                        Ok(raw) => {
                            if let Ok(mut val) = serde_json::from_str::<Value>(&raw) {
                                val["type"] = json!("eval_result");
                                state.devtools.send_json(&val);
                            }
                        }
                        Err(err) => {
                            state.devtools.send_json(&json!({
                                "type": "eval_result",
                                "ok": false,
                                "error": err,
                            }));
                        }
                    }
                    state.devtools.poll_now(&state);
                }),
            );
        });
    }

    fn poll_now(&self, state: &Rc<AppState>) {
        if !self.is_open() || !self.ready.get() || self.poll_in_flight.get() {
            return;
        }
        let gen_id = self.generation.get();
        let since = self.last_seq.get();
        let res_off = self.resource_offset.get();
        let tab_id = self.tracked_tab.get().unwrap_or(0);
        let weak = Rc::downgrade(state);
        let launched = self.with_active_page(state, |p| {
            self.poll_in_flight.set(true);
            p.evaluate(
                &ds::poll_updates(since, res_off),
                Box::new(move |res| {
                    let Some(state) = weak.upgrade() else { return };
                    state.devtools.poll_in_flight.set(false);
                    if state.devtools.generation.get() != gen_id {
                        return;
                    }
                    let Ok(raw) = res else { return };
                    let Ok(val) = serde_json::from_str::<Value>(&raw) else { return };
                    let seq = val.get("seq").and_then(Value::as_u64).unwrap_or(since);
                    let clear_seq = val.get("clear_seq").and_then(Value::as_u64).unwrap_or(0);
                    let cleared = clear_seq > state.devtools.last_clear_seq.get();
                    if cleared {
                        state.devtools.last_clear_seq.set(clear_seq);
                    }
                    if seq > since {
                        state.devtools.last_seq.set(seq);
                    }
                    if let Some(rc) = val.get("resource_count").and_then(Value::as_u64) {
                        state.devtools.resource_offset.set(rc as usize);
                    }
                    let picker = val.get("picker_active").and_then(Value::as_bool).unwrap_or(false);
                    let picker_changed = picker != state.devtools.picker_active.get();
                    if picker_changed {
                        state.devtools.picker_active.set(picker);
                    }
                    let has_logs = val.get("logs").and_then(Value::as_array).is_some_and(|a| !a.is_empty());
                    let has_net = val.get("net").and_then(Value::as_array).is_some_and(|a| !a.is_empty());
                    let has_res = val.get("resources").and_then(Value::as_array).is_some_and(|a| !a.is_empty());
                    let has_picked = val.get("picked").is_some_and(|v| !v.is_null());
                    if cleared || has_logs || has_net || has_res || has_picked || picker_changed {
                        state.devtools.send_json(&json!({
                            "type": "poll",
                            "tab_id": tab_id,
                            "cleared": cleared,
                            "picker_active": picker,
                            "logs": val.get("logs").cloned().unwrap_or_else(|| json!([])),
                            "net": val.get("net").cloned().unwrap_or_else(|| json!([])),
                            "resources": val.get("resources").cloned().unwrap_or_else(|| json!([])),
                            "picked": val.get("picked").cloned().unwrap_or(Value::Null),
                        }));
                    }
                }),
            );
        });
        if launched.is_none() {
            self.poll_in_flight.set(false);
        }
    }
}

fn copy_to_pasteboard(text: &str) {
    let pb = NSPasteboard::generalPasteboard();
    pb.clearContents();
    // SAFETY: konstanta NSPasteboardTypeString dari AppKit.
    pb.setString_forType(&NSString::from_str(text), unsafe { NSPasteboardTypeString });
}
