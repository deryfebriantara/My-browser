//! Kartu halaman: wadah bersudut membulat dengan bayangan, berisi view
//! halaman, tampilan kosong, progress bar pemuatan di tepi atas, toast
//! pemberitahuan, dan garis tepi oranye selama Claude boleh berinteraksi.

use crate::actions::ActionTarget;
use crate::find_bar::FindBar;
use crate::icons;
use crate::layout::{CARD_RADIUS, Frame};
use crate::paint::{PaintView, SHADOW_MARGIN};
use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool};
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAnimatablePropertyContainer, NSAnimationContext, NSAutoresizingMaskOptions, NSButton, NSColor, NSColorSpace,
    NSEvent, NSFont, NSImageView, NSLineBreakMode, NSTextAlignment, NSTextField, NSView, NSWorkspace,
};
use objc2_foundation::{NSArray, NSPoint, NSRect, NSSize, NSString, NSTimer};
use objc2_quartz_core::{CAGradientLayer, CALayer, kCACornerCurveContinuous};
use std::cell::Cell;
use std::ptr::NonNull;
use std::rc::Rc;

const TOAST_SECS: f64 = 6.0;
const TOAST_HEIGHT: f64 = 30.0;
const PROGRESS_HEIGHT: f64 = 3.0;
const PROGRESS_MIN: f64 = 0.08;
const PROGRESS_MAX_LOADING: f64 = 0.98;

define_class!(
    /// Batang isi progress bar gradasi horizontal (murni GPU lewat
    /// `CAGradientLayer`, meneruskan klik ke halaman di bawahnya).
    #[unsafe(super(NSView, objc2_app_kit::NSResponder, objc2_foundation::NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "MBProgressFill"]
    struct ProgressFill;

    impl ProgressFill {
        #[unsafe(method_id(makeBackingLayer))]
        fn make_backing_layer(&self) -> Retained<CALayer> {
            Retained::into_super(CAGradientLayer::new())
        }

        #[unsafe(method(wantsUpdateLayer))]
        fn wants_update_layer(&self) -> Bool {
            Bool::YES
        }

        #[unsafe(method(updateLayer))]
        fn update_layer(&self) {
            self.apply_colors();
        }

        #[unsafe(method_id(hitTest:))]
        fn hit_test(&self, _point: NSPoint) -> Option<Retained<NSView>> {
            None
        }
    }
);

impl ProgressFill {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this: Retained<Self> = unsafe { msg_send![Self::alloc(mtm), initWithFrame: NSRect::ZERO] };
        this.setWantsLayer(true);
        this.apply_colors();
        this
    }

    fn apply_colors(&self) {
        let Some(layer) = self.layer() else { return };
        let Ok(gradient) = layer.downcast::<CAGradientLayer>() else { return };
        let accent = NSColor::controlAccentColor();
        if NSWorkspace::sharedWorkspace().accessibilityDisplayShouldIncreaseContrast() {
            unsafe { gradient.setColors(None) };
            gradient.setBackgroundColor(Some(&accent.CGColor()));
            return;
        }
        let srgb = accent.colorUsingColorSpace(&NSColorSpace::sRGBColorSpace()).unwrap_or_else(|| accent.clone());
        let tip = srgb.blendedColorWithFraction_ofColor(0.38, &NSColor::whiteColor()).unwrap_or_else(|| srgb.clone());
        let start_cg = srgb.CGColor();
        let mid_cg = srgb.blendedColorWithFraction_ofColor(0.14, &NSColor::whiteColor()).unwrap_or(srgb).CGColor();
        let tip_cg = tip.CGColor();
        let colors = [start_cg, mid_cg, tip_cg];
        // SAFETY: CGColor dijembatani gratis (toll-free) ke objek Objective-C.
        let objects: Vec<&AnyObject> =
            colors.iter().map(|c| unsafe { &*(Retained::as_ptr(c).cast::<AnyObject>()) }).collect();
        let array = NSArray::from_slice(&objects);
        unsafe { gradient.setColors(Some(&array)) };
        gradient.setStartPoint(NSPoint::new(0.0, 0.5));
        gradient.setEndPoint(NSPoint::new(1.0, 0.5));
    }
}

define_class!(
    /// Tombol penutup scrim: menerima klik pertama saat command bar aktif dan
    /// mencegah klik tembus ke halaman atau menyeret jendela.
    #[unsafe(super(NSButton, objc2_app_kit::NSControl, NSView, objc2_app_kit::NSResponder, objc2_foundation::NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "MBScrimButton"]
    struct ScrimButton;

    impl ScrimButton {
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

pub struct Card {
    /// Wadah terluar (lebih besar dari kartu sebesar `SHADOW_MARGIN`); klik di
    /// luar kartu diteruskan ke view di bawahnya.
    pub view: Retained<PaintView>,
    /// Induk view halaman.
    pub content: Retained<NSView>,
    clip: Retained<NSView>,
    shadow: Retained<PaintView>,
    empty: Retained<PaintView>,
    empty_badge: Retained<PaintView>,
    empty_title: Retained<NSTextField>,
    empty_search: Retained<PaintView>,
    empty_search_btn: Retained<NSButton>,
    empty_search_label: Retained<NSTextField>,
    empty_keycap: Retained<PaintView>,
    progress_track: Retained<PaintView>,
    progress_fill: Retained<ProgressFill>,
    progress_shown: Cell<bool>,
    progress_value: Cell<f64>,
    progress_gen: Rc<Cell<u64>>,
    toast: Retained<PaintView>,
    toast_label: Retained<NSTextField>,
    toast_gen: Rc<Cell<u64>>,
    find_bar: Option<FindBar>,
    scrim: Retained<PaintView>,
    scrim_btn: Retained<ScrimButton>,
    outline: Retained<PaintView>,
}

fn label(mtm: MainThreadMarker, text: &str, font: &NSFont, color: &NSColor) -> Retained<NSTextField> {
    let field = NSTextField::labelWithString(&NSString::from_str(text), mtm);
    field.setFont(Some(font));
    field.setTextColor(Some(color));
    field.setAlignment(NSTextAlignment::Center);
    field.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
    field
}

impl Card {
    pub fn build(mtm: MainThreadMarker, target: Option<&ActionTarget>, find_bar: Option<FindBar>) -> Card {
        let view = PaintView::container(mtm, false, true);
        // Layer bayangan seukuran kartu, di bawah kartu.
        let shadow = PaintView::shadow(mtm, CARD_RADIUS);
        view.addSubview(&shadow);

        let clip = NSView::initWithFrame(NSView::alloc(mtm), NSRect::ZERO);
        clip.setWantsLayer(true);
        if let Some(layer) = clip.layer() {
            layer.setCornerRadius(CARD_RADIUS);
            // SAFETY: konstanta statis Core Animation.
            layer.setCornerCurve(unsafe { kCACornerCurveContinuous });
            layer.setMasksToBounds(true);
            layer.setBorderWidth(1.0);
            layer.setBorderColor(Some(&NSColor::colorWithWhite_alpha(1.0, 0.14).CGColor()));
        }
        clip.setAutoresizingMask(
            NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable,
        );
        view.addSubview(&clip);

        let content = NSView::initWithFrame(NSView::alloc(mtm), NSRect::ZERO);
        content.setAutoresizingMask(
            NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable,
        );
        clip.addSubview(&content);

        // Tampilan kosong: lencana emblem, nama Space, dan kolom cari interaktif (⌘T).
        let empty = PaintView::fill(mtm, &NSColor::windowBackgroundColor(), 0.0);
        empty.setAutoresizingMask(
            NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable,
        );
        let empty_badge = PaintView::pill(
            mtm,
            &NSColor::controlAccentColor().colorWithAlphaComponent(0.14),
            &NSColor::controlAccentColor().colorWithAlphaComponent(0.24),
            28.0,
        );
        let empty_icon = NSImageView::imageViewWithImage(
            &icons::symbol_fallback("moon.stars.fill", "sparkles", "Nesaia", 24.0, unsafe {
                objc2_app_kit::NSFontWeightMedium
            }),
            mtm,
        );
        empty_icon.setContentTintColor(Some(&NSColor::controlAccentColor()));
        empty_icon.setFrame(NSRect::new(NSPoint::new(14.0, 14.0), NSSize::new(28.0, 28.0)));
        empty_badge.addSubview(&empty_icon);

        let empty_title = label(
            mtm,
            "",
            &NSFont::systemFontOfSize_weight(26.0, unsafe { objc2_app_kit::NSFontWeightSemibold }),
            &NSColor::labelColor(),
        );

        let empty_search = PaintView::pill(
            mtm,
            &NSColor::labelColor().colorWithAlphaComponent(0.05),
            &NSColor::separatorColor(),
            12.0,
        );
        let search_icon = NSImageView::imageViewWithImage(
            &icons::symbol("magnifyingglass", "Search", 13.5, unsafe { objc2_app_kit::NSFontWeightMedium }),
            mtm,
        );
        search_icon.setContentTintColor(Some(&NSColor::secondaryLabelColor()));
        search_icon.setFrame(NSRect::new(NSPoint::new(14.0, 12.0), NSSize::new(16.0, 16.0)));
        empty_search.addSubview(&search_icon);

        let empty_search_label = NSTextField::labelWithString(&NSString::from_str("Search or enter address"), mtm);
        empty_search_label.setFont(Some(&NSFont::systemFontOfSize(13.5)));
        empty_search_label.setTextColor(Some(&NSColor::secondaryLabelColor()));
        empty_search_label.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
        empty_search.addSubview(&empty_search_label);

        let empty_keycap =
            PaintView::pill(mtm, &NSColor::labelColor().colorWithAlphaComponent(0.06), &NSColor::separatorColor(), 6.0);
        let keycap_text = label(
            mtm,
            "⌘T",
            &NSFont::systemFontOfSize_weight(11.0, unsafe { objc2_app_kit::NSFontWeightMedium }),
            &NSColor::secondaryLabelColor(),
        );
        keycap_text.setFrame(NSRect::new(NSPoint::new(0.0, 3.0), NSSize::new(32.0, 15.0)));
        empty_keycap.addSubview(&keycap_text);
        empty_search.addSubview(&empty_keycap);

        let empty_search_btn = unsafe {
            NSButton::buttonWithTitle_target_action(
                &NSString::new(),
                target.map(|t| t as &AnyObject),
                target.map(|_| sel!(newTab:)),
                mtm,
            )
        };
        empty_search_btn.setTransparent(true);
        empty_search_btn.setBordered(false);
        empty_search.addSubview(&empty_search_btn);

        empty.addSubview(&empty_badge);
        empty.addSubview(&empty_title);
        empty.addSubview(&empty_search);
        empty.setHidden(true);
        clip.addSubview(&empty);

        // Progress bar pemuatan di tepi atas kartu (di atas konten, terpotong sudut kartu).
        let progress_track = PaintView::bar(mtm, &NSColor::colorWithWhite_alpha(0.5, 0.14));
        let progress_fill = ProgressFill::new(mtm);
        progress_track.addSubview(&progress_fill);
        progress_track.setHidden(true);
        clip.addSubview(&progress_track);

        let toast = PaintView::pill(
            mtm,
            &NSColor::colorWithSRGBRed_green_blue_alpha(0.08, 0.08, 0.10, 0.90),
            &NSColor::colorWithWhite_alpha(1.0, 0.16),
            TOAST_HEIGHT / 2.0,
        );
        let toast_label = label(mtm, "", &NSFont::systemFontOfSize(12.0), &NSColor::whiteColor());
        toast.addSubview(&toast_label);
        toast.setAutoresizingMask(
            NSAutoresizingMaskOptions::ViewMinXMargin
                | NSAutoresizingMaskOptions::ViewMaxXMargin
                | NSAutoresizingMaskOptions::ViewMinYMargin,
        );
        toast.setHidden(true);
        clip.addSubview(&toast);

        if let Some(ref bar) = find_bar {
            clip.addSubview(&bar.view());
        }

        // Scrim hitam transparan yang meredupkan kartu selama command bar terbuka;
        // klik pada scrim menutup command bar.
        let scrim = PaintView::fill(mtm, &NSColor::colorWithWhite_alpha(0.0, 0.42), 0.0);
        let scrim_btn: Retained<ScrimButton> =
            unsafe { msg_send![ScrimButton::alloc(mtm), initWithFrame: NSRect::ZERO] };
        scrim_btn.setTransparent(true);
        scrim_btn.setBordered(false);
        scrim_btn.setTitle(&NSString::new());
        unsafe {
            scrim_btn.setTarget(target.map(|t| t as &AnyObject));
            scrim_btn.setAction(target.map(|_| sel!(dismissCommandBar:)));
            let label = NSString::from_str("Dismiss command bar");
            let _: () = msg_send![&*scrim_btn, setAccessibilityLabel: &*label];
        }
        scrim.addSubview(&scrim_btn);
        scrim.setHidden(true);
        clip.addSubview(&scrim);

        let outline = PaintView::outline(mtm, &NSColor::systemOrangeColor(), 2.0, CARD_RADIUS);
        outline.setHidden(true);
        view.addSubview(&outline);

        Card {
            view,
            content,
            clip,
            shadow,
            empty,
            empty_badge,
            empty_title,
            empty_search,
            empty_search_btn,
            empty_search_label,
            empty_keycap,
            progress_track,
            progress_fill,
            progress_shown: Cell::new(false),
            progress_value: Cell::new(0.0),
            progress_gen: Rc::new(Cell::new(0)),
            toast,
            toast_label,
            toast_gen: Rc::new(Cell::new(0)),
            find_bar,
            scrim,
            scrim_btn,
            outline,
        }
    }

    pub fn find_bar(&self) -> Option<&FindBar> {
        self.find_bar.as_ref()
    }

    /// `f` adalah frame kartu (tanpa bayangan) dalam koordinat induk.
    pub fn set_frame(&self, f: Frame) {
        let m = SHADOW_MARGIN;
        self.view.setFrame(NSRect::new(NSPoint::new(f.x - m, f.y - m), NSSize::new(f.w + 2.0 * m, f.h + 2.0 * m)));
        let inner = NSRect::new(NSPoint::new(m, m), NSSize::new(f.w, f.h));
        self.clip.setFrame(inner);
        self.outline.setFrame(inner);
        self.shadow.setFrame(inner);
        self.content.setFrame(NSRect::new(NSPoint::new(0.0, 0.0), inner.size));
        self.empty.setFrame(NSRect::new(NSPoint::new(0.0, 0.0), inner.size));
        self.scrim.setFrame(NSRect::new(NSPoint::ZERO, inner.size));
        self.scrim_btn.setFrame(NSRect::new(NSPoint::ZERO, inner.size));
        // Lencana emblem, nama Space, dan kolom cari interaktif di tengah kartu.
        let (cx, cy) = (f.w / 2.0, f.h / 2.0);
        let width = (f.w - 40.0).max(0.0);
        self.empty_badge.setFrame(NSRect::new(NSPoint::new((cx - 28.0).round(), cy + 56.0), NSSize::new(56.0, 56.0)));
        self.empty_title.setFrame(NSRect::new(NSPoint::new(cx - width / 2.0, cy + 12.0), NSSize::new(width, 34.0)));
        let bar_w = width.min(360.0);
        let bar_h = 40.0;
        self.empty_search
            .setFrame(NSRect::new(NSPoint::new((cx - bar_w / 2.0).round(), cy - 44.0), NSSize::new(bar_w, bar_h)));
        self.empty_search_label
            .setFrame(NSRect::new(NSPoint::new(38.0, 10.0), NSSize::new((bar_w - 86.0).max(0.0), 19.0)));
        self.empty_keycap.setFrame(NSRect::new(NSPoint::new((bar_w - 42.0).max(0.0), 9.0), NSSize::new(32.0, 22.0)));
        self.empty_search_btn.setFrame(NSRect::new(NSPoint::ZERO, NSSize::new(bar_w, bar_h)));
        self.place_progress();
        self.place_toast();
        if let Some(ref find_bar) = self.find_bar {
            find_bar.layout_in(self.content.bounds());
        }
    }

    fn place_progress(&self) {
        let area = self.clip.bounds().size;
        let track = NSRect::new(
            NSPoint::new(0.0, (area.height - PROGRESS_HEIGHT).max(0.0)),
            NSSize::new(area.width, PROGRESS_HEIGHT),
        );
        self.progress_track.setFrame(track);
        let fill_w = (area.width * self.progress_value.get()).round();
        self.progress_fill.setFrame(NSRect::new(NSPoint::ZERO, NSSize::new(fill_w, PROGRESS_HEIGHT)));
    }

    /// Memperbarui progress bar di tepi atas kartu. `animate = false` dipakai
    /// saat berpindah tab supaya bar langsung mengikuti tab baru tanpa kedip.
    pub fn set_progress(&self, loading: bool, progress: f64, animate: bool) {
        let reduce_motion = NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion();
        let area_w = self.clip.bounds().size.width;
        if loading {
            let generation = self.progress_gen.get().wrapping_add(1);
            self.progress_gen.set(generation);
            let value = progress.clamp(PROGRESS_MIN, PROGRESS_MAX_LOADING);
            let prev = self.progress_value.get();
            let was_shown = self.progress_shown.get();
            self.progress_shown.set(true);
            self.progress_value.set(value);
            self.progress_track.setHidden(false);
            self.progress_track.setAlphaValue(1.0);
            let target = NSRect::new(NSPoint::ZERO, NSSize::new((area_w * value).round(), PROGRESS_HEIGHT));
            if animate && !reduce_motion && was_shown && value >= prev {
                let fill = self.progress_fill.clone();
                let block = RcBlock::new(move |context: NonNull<NSAnimationContext>| {
                    // SAFETY: AppKit memberi konteks animasi selama blok berjalan.
                    unsafe { context.as_ref() }.setDuration(0.14);
                    fill.animator().setFrame(target);
                });
                NSAnimationContext::runAnimationGroup(&block);
            } else {
                self.place_progress();
            }
            return;
        }

        let was_shown = self.progress_shown.replace(false);
        let generation = self.progress_gen.get().wrapping_add(1);
        self.progress_gen.set(generation);
        if !was_shown || !animate || reduce_motion {
            self.progress_value.set(0.0);
            self.progress_track.setHidden(true);
            self.progress_track.setAlphaValue(1.0);
            self.place_progress();
            return;
        }

        // Selesaikan ke 100%, lalu pudarkan halus.
        self.progress_value.set(1.0);
        let fill = self.progress_fill.clone();
        let track = self.progress_track.clone();
        let current = self.progress_gen.clone();
        let full = NSRect::new(NSPoint::ZERO, NSSize::new(area_w, PROGRESS_HEIGHT));
        let sweep = RcBlock::new(move |context: NonNull<NSAnimationContext>| {
            // SAFETY: konteks animasi valid selama blok berjalan.
            let ctx = unsafe { context.as_ref() };
            ctx.setDuration(0.12);
            let track_fade = track.clone();
            let fill_reset = fill.clone();
            let gen_check = current.clone();
            let after_sweep = RcBlock::new(move || {
                if gen_check.get() != generation {
                    return;
                }
                let track_end = track_fade.clone();
                let fill_end = fill_reset.clone();
                let gen_end = gen_check.clone();
                let fade = RcBlock::new(move |context: NonNull<NSAnimationContext>| {
                    let ctx = unsafe { context.as_ref() };
                    ctx.setDuration(0.18);
                    let track_hide = track_end.clone();
                    let fill_hide = fill_end.clone();
                    let gen_hide = gen_end.clone();
                    let done = RcBlock::new(move || {
                        if gen_hide.get() == generation {
                            track_hide.setHidden(true);
                            track_hide.setAlphaValue(1.0);
                            fill_hide.setFrame(NSRect::new(NSPoint::ZERO, NSSize::new(0.0, PROGRESS_HEIGHT)));
                        }
                    });
                    ctx.setCompletionHandler(Some(&done));
                    track_end.animator().setAlphaValue(0.0);
                });
                NSAnimationContext::runAnimationGroup(&fade);
            });
            ctx.setCompletionHandler(Some(&after_sweep));
            fill.animator().setFrame(full);
        });
        NSAnimationContext::runAnimationGroup(&sweep);
    }

    #[cfg(debug_assertions)]
    pub fn progress_state(&self) -> (bool, f64) {
        (self.progress_shown.get() && !self.progress_track.isHidden(), self.progress_value.get())
    }

    /// Frame kartu (tanpa bayangan) dalam koordinat jendela.
    pub fn frame_in_window(&self) -> NSRect {
        self.clip.convertRect_toView(self.clip.bounds(), None)
    }

    /// Menampilkan atau menyembunyikan scrim redup di atas kartu halaman (§8).
    pub fn set_scrim(&self, visible: bool) {
        self.scrim.setHidden(!visible);
    }

    #[cfg(debug_assertions)]
    pub fn scrim_visible(&self) -> bool {
        !self.scrim.isHidden()
    }

    #[cfg(debug_assertions)]
    pub fn scrim_button(&self) -> Retained<NSButton> {
        Retained::into_super(self.scrim_btn.clone())
    }

    pub fn show_empty(&self, space_name: Option<&str>) {
        match space_name {
            Some(name) => {
                self.empty_title.setStringValue(&NSString::from_str(name));
                self.empty.setHidden(false);
            }
            None => self.empty.setHidden(true),
        }
    }

    #[cfg(debug_assertions)]
    pub fn empty_visible(&self) -> bool {
        !self.empty.isHidden()
    }

    pub fn show_toast(&self, text: &str) {
        self.show_toast_for(text, TOAST_SECS);
    }

    pub fn show_toast_for(&self, text: &str, secs: f64) {
        let generation = self.toast_gen.get() + 1;
        self.toast_gen.set(generation);
        self.toast_label.setStringValue(&NSString::from_str(text));
        self.toast.setToolTip(Some(&NSString::from_str(text)));
        self.toast.setHidden(false);
        self.place_toast();
        let toast = self.toast.clone();
        let current = self.toast_gen.clone();
        let hide = RcBlock::new(move |_timer: NonNull<NSTimer>| {
            if current.get() == generation {
                toast.setHidden(true);
            }
        });
        let _ = unsafe { NSTimer::scheduledTimerWithTimeInterval_repeats_block(secs, false, &hide) };
    }

    /// Teks toast yang sedang tampil.
    #[cfg(debug_assertions)]
    pub fn toast_text(&self) -> Option<String> {
        (!self.toast.isHidden()).then(|| self.toast_label.stringValue().to_string())
    }

    fn place_toast(&self) {
        let area = self.clip.bounds().size;
        let text = self.toast_label.fittingSize().width;
        let width = (text + 30.0).min((area.width - 24.0).max(0.0));
        self.toast.setFrame(NSRect::new(
            NSPoint::new(((area.width - width) / 2.0).round(), area.height - 14.0 - TOAST_HEIGHT),
            NSSize::new(width, TOAST_HEIGHT),
        ));
        self.toast_label.setFrame(NSRect::new(NSPoint::new(15.0, 7.0), NSSize::new((width - 30.0).max(0.0), 16.0)));
    }

    pub fn set_outline(&self, on: bool) {
        self.outline.setHidden(!on);
    }

    #[cfg(debug_assertions)]
    pub fn outline_visible(&self) -> bool {
        !self.outline.isHidden()
    }
}
