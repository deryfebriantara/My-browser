//! Bilah pencarian di dalam halaman (Find in Page) yang melayang di pojok
//! kanan atas kartu halaman, meniru bilah pencarian native Safari/Chrome.
//! Komponen mandiri dengan delegate Objective-C internal (`MBFindBarDelegate`).

use crate::icons;
use crate::paint::PaintView;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool, ProtocolObject, Sel};
use objc2::{AllocAnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAppearance, NSAppearanceCustomization, NSAppearanceNameDarkAqua, NSApplication, NSButton, NSCellImagePosition,
    NSColor, NSControl, NSControlTextEditingDelegate, NSEvent, NSEventModifierFlags, NSFocusRingType, NSFont, NSImage,
    NSImageView, NSLineBreakMode, NSTextAlignment, NSTextField, NSTextFieldDelegate, NSTextView, NSTrackingArea,
    NSTrackingAreaOptions, NSView, NSVisualEffectBlendingMode, NSVisualEffectMaterial, NSVisualEffectState,
    NSVisualEffectView, NSWindow,
};
use objc2_foundation::{
    NSAttributedString, NSDictionary, NSNotification, NSObject, NSObjectProtocol, NSPoint, NSRect, NSSize, NSString,
};
use objc2_quartz_core::kCACornerCurveContinuous;
use std::cell::Cell;
use std::rc::Rc;

/// Lebar baku bilah pencarian (pt).
pub const BAR_WIDTH: f64 = 320.0;
/// Tinggi baku bilah pencarian (pt).
pub const BAR_HEIGHT: f64 = 36.0;
/// Jarak bilah pencarian dari tepi atas dan kanan kartu (pt).
pub const BAR_MARGIN: f64 = 12.0;

const CORNER_RADIUS: f64 = 10.0;
const BTN_SIZE: f64 = 24.0;
const BTN_GAP: f64 = 2.0;
const BTN_RADIUS: f64 = 6.0;
const RIGHT_PAD: f64 = 6.0;
const LEFT_PAD: f64 = 10.0;
const ICON_SIZE: f64 = 14.0;
const ICON_GAP: f64 = 6.0;
const DIVIDER_W: f64 = 1.0;
const DIVIDER_H: f64 = 16.0;
const DIVIDER_PAD: f64 = 5.0;
const COUNTER_GAP: f64 = 6.0;
const COUNTER_MIN_W: f64 = 24.0;
const COUNTER_MAX_W: f64 = 76.0;
const INPUT_MIN_W: f64 = 40.0;

/// Menghitung frame bilah pencarian di pojok kanan atas wadah berukuran
/// `(parent_w, parent_h)` dengan jarak 12 pt dari tepi kanan dan atas
/// (koordinat AppKit dengan titik nol di kiri bawah).
#[allow(dead_code)]
pub fn compute_frame(parent_w: f64, parent_h: f64) -> NSRect {
    let avail_w = (parent_w - 2.0 * BAR_MARGIN).max(0.0);
    let width = BAR_WIDTH.min(avail_w);
    let x = (parent_w - BAR_MARGIN - width).max(0.0).round();
    let y = (parent_h - BAR_MARGIN - BAR_HEIGHT).max(0.0).round();
    NSRect::new(NSPoint::new(x, y), NSSize::new(width, BAR_HEIGHT))
}

/// Memformat label penghitung kecocokan (`"3 / 12"`, `"0 / 0"` bila kueri tidak
/// kosong tanpa kecocokan, atau string kosong bila kueri kosong).
#[allow(dead_code)]
pub fn format_match_count(query: &str, current: usize, total: usize) -> String {
    if query.is_empty() {
        return String::new();
    }
    let shown = current.min(total);
    format!("{shown} / {total}")
}

#[derive(Default)]
struct FindBarButtonIvars {
    hover: Cell<bool>,
}

define_class!(
    /// Tombol ikon kecil di dalam bilah pencarian dengan latar hover membulat.
    #[unsafe(super(NSButton, NSControl, NSView, objc2_app_kit::NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "MBFindBarButton"]
    #[ivars = FindBarButtonIvars]
    struct FindBarButton;

    impl FindBarButton {
        #[unsafe(method(wantsUpdateLayer))]
        fn wants_update_layer(&self) -> Bool {
            Bool::YES
        }

        #[unsafe(method(updateLayer))]
        fn update_layer(&self) {
            let Some(layer) = self.layer() else { return };
            layer.setCornerRadius(BTN_RADIUS);
            // SAFETY: konstanta statis Core Animation.
            layer.setCornerCurve(unsafe { kCACornerCurveContinuous });
            let alpha = if self.ivars().hover.get() && self.isEnabled() { 0.14 } else { 0.0 };
            layer.setBackgroundColor(Some(&NSColor::colorWithWhite_alpha(1.0, alpha).CGColor()));
        }

        #[unsafe(method(mouseEntered:))]
        fn mouse_entered(&self, _event: &NSEvent) {
            self.ivars().hover.set(true);
            let view: &NSView = self;
            view.setNeedsDisplay(true);
        }

        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, _event: &NSEvent) {
            self.ivars().hover.set(false);
            let view: &NSView = self;
            view.setNeedsDisplay(true);
        }

        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _event: Option<&NSEvent>) -> Bool {
            Bool::YES
        }

        #[unsafe(method(mouseDownCanMoveWindow))]
        fn mouse_down_can_move_window(&self) -> Bool {
            Bool::NO
        }
    }
);

impl FindBarButton {
    fn new(mtm: MainThreadMarker, image: &NSImage, tooltip: &str, accessibility_label: &str) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(FindBarButtonIvars::default());
        let this: Retained<Self> = unsafe { msg_send![super(this), initWithFrame: NSRect::ZERO] };
        this.setWantsLayer(true);
        this.setBordered(false);
        this.setTitle(&NSString::new());
        this.setImage(Some(image));
        this.setImagePosition(NSCellImagePosition::ImageOnly);
        this.setContentTintColor(Some(&NSColor::colorWithWhite_alpha(1.0, 0.86)));
        this.setToolTip(Some(&NSString::from_str(tooltip)));
        let a11y = NSString::from_str(accessibility_label);
        unsafe {
            let _: () = msg_send![&*this, setAccessibilityLabel: &*a11y];
        }
        let options = NSTrackingAreaOptions::MouseEnteredAndExited
            | NSTrackingAreaOptions::ActiveAlways
            | NSTrackingAreaOptions::InVisibleRect;
        // SAFETY: owner (tombol ini) menangani mouseEntered:/mouseExited:.
        let area = unsafe {
            NSTrackingArea::initWithRect_options_owner_userInfo(
                NSTrackingArea::alloc(),
                NSRect::ZERO,
                options,
                Some(&this as &AnyObject),
                None,
            )
        };
        this.addTrackingArea(&area);
        this
    }

    fn set_active_enabled(&self, enabled: bool) {
        self.setEnabled(enabled);
        self.setAlphaValue(if enabled { 1.0 } else { 0.34 });
        let view: &NSView = self;
        view.setNeedsDisplay(true);
    }
}

#[derive(Clone)]
struct LayoutViews {
    glass: Retained<NSVisualEffectView>,
    tint: Retained<PaintView>,
    border: Retained<PaintView>,
    search_icon: Retained<NSImageView>,
    input: Retained<NSTextField>,
    counter: Retained<NSTextField>,
    divider: Retained<PaintView>,
    prev_btn: Retained<FindBarButton>,
    next_btn: Retained<FindBarButton>,
    close_btn: Retained<FindBarButton>,
}

impl LayoutViews {
    fn layout(&self, width: f64) {
        let full = NSRect::new(NSPoint::ZERO, NSSize::new(width, BAR_HEIGHT));
        self.glass.setFrame(full);
        self.tint.setFrame(full);
        self.border.setFrame(full);

        let btn_y = ((BAR_HEIGHT - BTN_SIZE) / 2.0).round();
        let close_x = (width - RIGHT_PAD - BTN_SIZE).max(0.0);
        let next_x = (close_x - BTN_GAP - BTN_SIZE).max(0.0);
        let prev_x = (next_x - BTN_GAP - BTN_SIZE).max(0.0);
        let divider_x = (prev_x - DIVIDER_PAD - DIVIDER_W).max(0.0);
        let controls_left = (divider_x - DIVIDER_PAD).max(0.0);

        self.close_btn.setFrame(NSRect::new(NSPoint::new(close_x, btn_y), NSSize::new(BTN_SIZE, BTN_SIZE)));
        self.next_btn.setFrame(NSRect::new(NSPoint::new(next_x, btn_y), NSSize::new(BTN_SIZE, BTN_SIZE)));
        self.prev_btn.setFrame(NSRect::new(NSPoint::new(prev_x, btn_y), NSSize::new(BTN_SIZE, BTN_SIZE)));
        self.divider.setFrame(NSRect::new(
            NSPoint::new(divider_x, ((BAR_HEIGHT - DIVIDER_H) / 2.0).round()),
            NSSize::new(DIVIDER_W, DIVIDER_H),
        ));

        self.search_icon.setFrame(NSRect::new(
            NSPoint::new(LEFT_PAD, ((BAR_HEIGHT - ICON_SIZE) / 2.0).round()),
            NSSize::new(ICON_SIZE, ICON_SIZE),
        ));

        let input_x = LEFT_PAD + ICON_SIZE + ICON_GAP;
        let input_right = if !self.counter.isHidden() {
            let max_counter = (controls_left - input_x - COUNTER_GAP - INPUT_MIN_W).max(0.0);
            let cw = self.counter.fittingSize().width.ceil().clamp(COUNTER_MIN_W, COUNTER_MAX_W).min(max_counter);
            let counter_x = (controls_left - cw).max(input_x);
            self.counter.setFrame(NSRect::new(NSPoint::new(counter_x, 10.0), NSSize::new(cw, 16.0)));
            if cw > 0.0 { counter_x - COUNTER_GAP } else { controls_left }
        } else {
            controls_left
        };

        let input_w = (input_right - input_x).max(0.0);
        self.input.setFrame(NSRect::new(NSPoint::new(input_x, 8.0), NSSize::new(input_w, 19.0)));
    }
}

fn read_input_text(input: &NSTextField) -> String {
    match input.currentEditor() {
        Some(editor) => editor.string().to_string(),
        None => input.stringValue().to_string(),
    }
}

fn style_field_editor(input: &NSTextField) {
    if let Some(editor) = input.currentEditor()
        && let Ok(text_view) = editor.downcast::<NSTextView>()
    {
        text_view.setInsertionPointColor(Some(&NSColor::whiteColor()));
    }
}

struct FindBarDelegateIvars {
    mtm: MainThreadMarker,
    views: LayoutViews,
    on_query: Rc<dyn Fn(String)>,
    on_step: Rc<dyn Fn(bool)>,
    on_close: Rc<dyn Fn()>,
}

define_class!(
    /// Delegate mandiri untuk input teks dan tombol navigasi bilah pencarian.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "MBFindBarDelegate"]
    #[ivars = FindBarDelegateIvars]
    struct FindBarDelegate;

    unsafe impl NSObjectProtocol for FindBarDelegate {}

    impl FindBarDelegate {
        #[unsafe(method(findPrevious:))]
        fn find_previous(&self, _sender: Option<&AnyObject>) {
            (self.ivars().on_step)(false);
        }

        #[unsafe(method(findNext:))]
        fn find_next(&self, _sender: Option<&AnyObject>) {
            (self.ivars().on_step)(true);
        }

        #[unsafe(method(closeFindBar:))]
        fn close_find_bar(&self, _sender: Option<&AnyObject>) {
            (self.ivars().on_close)();
        }
    }

    unsafe impl NSControlTextEditingDelegate for FindBarDelegate {
        #[unsafe(method(controlTextDidBeginEditing:))]
        fn text_did_begin(&self, _notification: &NSNotification) {
            style_field_editor(&self.ivars().views.input);
        }

        #[unsafe(method(controlTextDidChange:))]
        fn text_did_change(&self, _notification: &NSNotification) {
            let ivars = self.ivars();
            let text = read_input_text(&ivars.views.input);
            if text.is_empty() {
                ivars.views.counter.setStringValue(&NSString::new());
                ivars.views.counter.setHidden(true);
                ivars.views.prev_btn.set_active_enabled(false);
                ivars.views.next_btn.set_active_enabled(false);
                ivars.views.layout(ivars.views.glass.bounds().size.width);
            } else {
                ivars.views.prev_btn.set_active_enabled(true);
                ivars.views.next_btn.set_active_enabled(true);
            }
            (ivars.on_query)(text);
        }

        #[unsafe(method(control:textView:doCommandBySelector:))]
        fn do_command(&self, _control: &NSControl, _text_view: &NSTextView, command: Sel) -> Bool {
            let ivars = self.ivars();
            if command == sel!(insertNewline:) || command == sel!(insertLineBreak:) {
                let shift_held = NSApplication::sharedApplication(ivars.mtm)
                    .currentEvent()
                    .is_some_and(|ev| ev.modifierFlags().contains(NSEventModifierFlags::Shift));
                (ivars.on_step)(!shift_held);
                return Bool::YES;
            }
            if command == sel!(cancelOperation:) {
                (ivars.on_close)();
                return Bool::YES;
            }
            Bool::NO
        }
    }

    unsafe impl NSTextFieldDelegate for FindBarDelegate {}
);

impl FindBarDelegate {
    fn new(
        mtm: MainThreadMarker,
        views: LayoutViews,
        on_query: Rc<dyn Fn(String)>,
        on_step: Rc<dyn Fn(bool)>,
        on_close: Rc<dyn Fn()>,
    ) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(FindBarDelegateIvars { mtm, views, on_query, on_step, on_close });
        unsafe { msg_send![super(this), init] }
    }
}

/// Bilah pencarian melayang di pojok kanan atas kartu halaman.
#[allow(dead_code)]
pub struct FindBar {
    root: Retained<PaintView>,
    views: LayoutViews,
    delegate: Retained<FindBarDelegate>,
}

#[allow(dead_code)]
impl FindBar {
    /// Membangun bilah pencarian baru dalam keadaan tersembunyi.
    pub fn new(
        mtm: MainThreadMarker,
        on_query: Rc<dyn Fn(String)>,
        on_step: Rc<dyn Fn(bool)>,
        on_close: Rc<dyn Fn()>,
    ) -> Self {
        let dark = NSAppearance::appearanceNamed(unsafe { NSAppearanceNameDarkAqua });
        let initial_rect = NSRect::new(NSPoint::ZERO, NSSize::new(BAR_WIDTH, BAR_HEIGHT));

        let root =
            PaintView::raised(mtm, &NSColor::colorWithSRGBRed_green_blue_alpha(0.08, 0.08, 0.11, 0.14), CORNER_RADIUS);
        root.setAppearance(dark.as_deref());
        root.setFrame(initial_rect);
        root.setHidden(true);

        let glass = NSVisualEffectView::initWithFrame(NSVisualEffectView::alloc(mtm), initial_rect);
        glass.setMaterial(NSVisualEffectMaterial::HUDWindow);
        glass.setBlendingMode(NSVisualEffectBlendingMode::WithinWindow);
        glass.setState(NSVisualEffectState::Active);
        glass.setAppearance(dark.as_deref());
        glass.setWantsLayer(true);
        if let Some(layer) = glass.layer() {
            layer.setCornerRadius(CORNER_RADIUS);
            // SAFETY: konstanta statis Core Animation.
            layer.setCornerCurve(unsafe { kCACornerCurveContinuous });
            layer.setMasksToBounds(true);
        }

        let tint = PaintView::bar(mtm, &NSColor::colorWithSRGBRed_green_blue_alpha(0.08, 0.08, 0.11, 0.56));
        glass.addSubview(&tint);
        root.addSubview(&glass);

        let border = PaintView::outline(mtm, &NSColor::colorWithWhite_alpha(1.0, 0.16), 1.0, CORNER_RADIUS);
        root.addSubview(&border);

        let medium = unsafe { objc2_app_kit::NSFontWeightMedium };
        let semibold = unsafe { objc2_app_kit::NSFontWeightSemibold };
        let regular = unsafe { objc2_app_kit::NSFontWeightRegular };

        let search_icon = NSImageView::imageViewWithImage(&icons::symbol("magnifyingglass", "Find", 12.5, medium), mtm);
        search_icon.setContentTintColor(Some(&NSColor::colorWithWhite_alpha(1.0, 0.52)));
        root.addSubview(&search_icon);

        let input = NSTextField::new(mtm);
        input.setBezeled(false);
        input.setDrawsBackground(false);
        input.setFocusRingType(NSFocusRingType::None);
        let input_font = NSFont::systemFontOfSize(13.0);
        input.setFont(Some(&input_font));
        input.setTextColor(Some(&NSColor::whiteColor()));
        input.setUsesSingleLineMode(true);
        input.setLineBreakMode(NSLineBreakMode::ByClipping);
        if let Some(cell) = input.cell() {
            cell.setScrollable(true);
            cell.setWraps(false);
        }
        let placeholder_str = NSString::from_str("Find in page…");
        let placeholder_color = NSColor::colorWithWhite_alpha(1.0, 0.45);
        // SAFETY: pasangan kunci dan nilai atribut AppKit valid.
        let attrs = unsafe {
            NSDictionary::<NSString, AnyObject>::from_slices(
                &[objc2_app_kit::NSForegroundColorAttributeName, objc2_app_kit::NSFontAttributeName],
                &[&*placeholder_color as &AnyObject, &*input_font as &AnyObject],
            )
        };
        let placeholder = unsafe {
            NSAttributedString::initWithString_attributes(NSAttributedString::alloc(), &placeholder_str, Some(&attrs))
        };
        input.setPlaceholderAttributedString(Some(&placeholder));
        let input_a11y = NSString::from_str("Find in page");
        unsafe {
            let _: () = msg_send![&*input, setAccessibilityLabel: &*input_a11y];
        }
        root.addSubview(&input);

        let counter = NSTextField::labelWithString(&NSString::new(), mtm);
        counter.setFont(Some(&NSFont::monospacedDigitSystemFontOfSize_weight(11.5, regular)));
        counter.setTextColor(Some(&NSColor::colorWithWhite_alpha(1.0, 0.58)));
        counter.setAlignment(NSTextAlignment::Right);
        counter.setUsesSingleLineMode(true);
        counter.setLineBreakMode(NSLineBreakMode::ByClipping);
        counter.setHidden(true);
        root.addSubview(&counter);

        let divider = PaintView::bar(mtm, &NSColor::colorWithWhite_alpha(1.0, 0.12));
        root.addSubview(&divider);

        let prev_btn = FindBarButton::new(
            mtm,
            &icons::symbol("chevron.up", "Previous match", 11.5, semibold),
            "Previous Match (⇧Return)",
            "Previous match",
        );
        prev_btn.set_active_enabled(false);
        root.addSubview(&prev_btn);

        let next_btn = FindBarButton::new(
            mtm,
            &icons::symbol("chevron.down", "Next match", 11.5, semibold),
            "Next Match (Return)",
            "Next match",
        );
        next_btn.set_active_enabled(false);
        root.addSubview(&next_btn);

        let close_btn = FindBarButton::new(
            mtm,
            &icons::symbol("xmark", "Close find bar", 11.0, semibold),
            "Close (Esc)",
            "Close find bar",
        );
        root.addSubview(&close_btn);

        let views =
            LayoutViews { glass, tint, border, search_icon, input, counter, divider, prev_btn, next_btn, close_btn };
        views.layout(BAR_WIDTH);

        let delegate = FindBarDelegate::new(mtm, views.clone(), on_query, on_step, on_close);
        unsafe {
            views.input.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
            views.prev_btn.setTarget(Some(&*delegate as &AnyObject));
            views.prev_btn.setAction(Some(sel!(findPrevious:)));
            views.next_btn.setTarget(Some(&*delegate as &AnyObject));
            views.next_btn.setAction(Some(sel!(findNext:)));
            views.close_btn.setTarget(Some(&*delegate as &AnyObject));
            views.close_btn.setAction(Some(sel!(closeFindBar:)));
        }

        FindBar { root, views, delegate }
    }

    /// View akar bilah pencarian untuk dipasang sebagai subview `Card`.
    pub fn view(&self) -> Retained<NSView> {
        Retained::into_super(self.root.clone())
    }

    /// Menampilkan bilah pencarian, memfokuskan kolom input, dan menyorot kueri
    /// yang ada agar ketikan baru langsung menggantikannya.
    pub fn show(&self, window: &NSWindow) {
        self.root.setHidden(false);
        window.makeFirstResponder(Some(&self.views.input));
        if !self.query().is_empty() {
            unsafe { self.views.input.selectText(None) };
        }
        style_field_editor(&self.views.input);
    }

    /// Menyembunyikan bilah pencarian sambil menjaga teks kueri terakhir tetap tersimpan.
    pub fn hide(&self) {
        let text = self.query();
        if self.views.input.currentEditor().is_some() {
            self.views.input.setStringValue(&NSString::from_str(&text));
            if let Some(window) = self.root.window() {
                window.makeFirstResponder(None);
            }
        }
        self.root.setHidden(true);
    }

    /// Menyembunyikan bilah pencarian sekaligus mengosongkan kueri dan status
    /// kecocokan (saat berpindah tab/Space atau navigasi halaman baru).
    pub fn reset(&self) {
        self.views.input.abortEditing();
        self.views.input.setStringValue(&NSString::new());
        self.views.counter.setStringValue(&NSString::new());
        self.views.counter.setHidden(true);
        self.views.prev_btn.set_active_enabled(false);
        self.views.next_btn.set_active_enabled(false);
        self.views.layout(self.root.bounds().size.width);
        self.root.setHidden(true);
    }

    /// Apakah bilah pencarian sedang tampak.
    pub fn is_visible(&self) -> bool {
        !self.root.isHidden()
    }

    /// Teks pencarian yang sedang tertulis di kolom input.
    pub fn query(&self) -> String {
        read_input_text(&self.views.input)
    }

    /// Memperbarui label jumlah kecocokan (`current` / `total`) dan status
    /// tombol navigasi sebelumnya/berikutnya.
    pub fn set_matches(&self, current: usize, total: usize) {
        let query = self.query();
        let formatted = format_match_count(&query, current, total);
        if formatted.is_empty() {
            self.views.counter.setStringValue(&NSString::new());
            self.views.counter.setHidden(true);
            self.views.prev_btn.set_active_enabled(false);
            self.views.next_btn.set_active_enabled(false);
        } else {
            self.views.counter.setStringValue(&NSString::from_str(&formatted));
            let color = if total == 0 { NSColor::systemRedColor() } else { NSColor::colorWithWhite_alpha(1.0, 0.58) };
            self.views.counter.setTextColor(Some(&color));
            self.views.counter.setHidden(false);
            let has_matches = total > 0;
            self.views.prev_btn.set_active_enabled(has_matches);
            self.views.next_btn.set_active_enabled(has_matches);
        }
        self.views.layout(self.root.bounds().size.width);
    }

    /// Memosisikan bilah pencarian di pojok kanan atas `parent_bounds` dengan
    /// jarak 12 pt dari tepi kanan dan atas.
    pub fn layout_in(&self, parent_bounds: NSRect) {
        let mut frame = compute_frame(parent_bounds.size.width, parent_bounds.size.height);
        frame.origin.x += parent_bounds.origin.x;
        frame.origin.y += parent_bounds.origin.y;
        self.root.setFrame(frame);
        self.views.layout(frame.size.width);
    }
}

impl Drop for FindBar {
    fn drop(&mut self) {
        unsafe {
            self.views.input.setDelegate(None);
            self.views.prev_btn.setTarget(None);
            self.views.next_btn.setTarget(None);
            self.views.close_btn.setTarget(None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compute_frame_top_right_inset() {
        let rect = compute_frame(1000.0, 700.0);
        assert_eq!(rect.size.width, BAR_WIDTH);
        assert_eq!(rect.size.height, BAR_HEIGHT);
        assert_eq!(rect.origin.x, 1000.0 - BAR_MARGIN - BAR_WIDTH);
        assert_eq!(rect.origin.y, 700.0 - BAR_MARGIN - BAR_HEIGHT);
    }

    #[test]
    fn compute_frame_clamps_to_narrow_parent() {
        let rect = compute_frame(240.0, 500.0);
        assert_eq!(rect.size.width, 240.0 - 2.0 * BAR_MARGIN);
        assert_eq!(rect.size.height, BAR_HEIGHT);
        assert_eq!(rect.origin.x, BAR_MARGIN);
        assert_eq!(rect.origin.y, 500.0 - BAR_MARGIN - BAR_HEIGHT);
    }

    #[test]
    fn compute_frame_handles_tiny_parent_without_negative_coords() {
        let rect = compute_frame(10.0, 20.0);
        assert_eq!(rect.size.width, 0.0);
        assert_eq!(rect.size.height, BAR_HEIGHT);
        assert_eq!(rect.origin.x, 0.0);
        assert_eq!(rect.origin.y, 0.0);
    }

    #[test]
    fn format_match_count_empty_query_is_hidden() {
        assert_eq!(format_match_count("", 0, 0), "");
        assert_eq!(format_match_count("", 3, 12), "");
    }

    #[test]
    fn format_match_count_zero_matches() {
        assert_eq!(format_match_count("nesaia", 0, 0), "0 / 0");
        assert_eq!(format_match_count("nesaia", 4, 0), "0 / 0");
    }

    #[test]
    fn format_match_count_normal_and_clamped() {
        assert_eq!(format_match_count("tab", 3, 12), "3 / 12");
        assert_eq!(format_match_count("tab", 1, 1), "1 / 1");
        assert_eq!(format_match_count("tab", 15, 12), "12 / 12");
        assert_eq!(format_match_count(" ", 2, 5), "2 / 5");
    }
}
