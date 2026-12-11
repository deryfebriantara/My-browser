//! Ikon SF Symbol terkonfigurasi, tombol ikon dengan latar hover membulat,
//! dan spinner cincin berbasis Core Animation (`CAShapeLayer`, murni GPU tanpa
//! bitmap per view).

use crate::actions::ActionTarget;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool, Sel};
use objc2::{AllocAnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, Message, define_class, msg_send};
use objc2_app_kit::{
    NSButton, NSCellImagePosition, NSColor, NSEvent, NSFont, NSFontWeight, NSImage, NSImageSymbolConfiguration,
    NSImageView, NSLineBreakMode, NSTextField, NSTrackingArea, NSTrackingAreaOptions, NSView, NSWorkspace,
};
use objc2_core_graphics::CGPath;
use objc2_foundation::{NSNumber, NSPoint, NSRect, NSSize, NSString};
use objc2_quartz_core::{CABasicAnimation, CAMediaTiming, CAShapeLayer, kCACornerCurveContinuous, kCALineCapRound};
use std::cell::{Cell, RefCell};

/// SF Symbol dengan ukuran poin dan ketebalan stroke yang konsisten.
pub fn symbol(name: &str, description: &str, size: f64, weight: NSFontWeight) -> Retained<NSImage> {
    let base = NSImage::imageWithSystemSymbolName_accessibilityDescription(
        &NSString::from_str(name),
        Some(&NSString::from_str(description)),
    )
    .expect("SF Symbol tersedia di macOS 11+");
    let config = NSImageSymbolConfiguration::configurationWithPointSize_weight(size, weight);
    base.imageWithSymbolConfiguration(&config).unwrap_or(base)
}

/// Seperti `symbol`, dengan nama cadangan bila simbol utama belum ada di versi
/// macOS yang dipakai.
pub fn symbol_fallback(
    primary: &str,
    fallback: &str,
    description: &str,
    size: f64,
    weight: NSFontWeight,
) -> Retained<NSImage> {
    let base = NSImage::imageWithSystemSymbolName_accessibilityDescription(
        &NSString::from_str(primary),
        Some(&NSString::from_str(description)),
    )
    .or_else(|| {
        NSImage::imageWithSystemSymbolName_accessibilityDescription(
            &NSString::from_str(fallback),
            Some(&NSString::from_str(description)),
        )
    })
    .expect("SF Symbol cadangan tersedia di macOS 11+");
    let config = NSImageSymbolConfiguration::configurationWithPointSize_weight(size, weight);
    base.imageWithSymbolConfiguration(&config).unwrap_or(base)
}

#[derive(Default)]
pub struct IconButtonIvars {
    hover: Cell<bool>,
    toggled: Cell<bool>,
    toggled_fill: RefCell<Option<Retained<NSColor>>>,
    radius: Cell<f64>,
    hover_alpha: Cell<f64>,
}

define_class!(
    /// Tombol ikon (atau ikon + label) tanpa bingkai dengan latar hover pill
    /// berbasis layer dan redup otomatis saat nonaktif.
    #[unsafe(super(NSButton, objc2_app_kit::NSControl, NSView, objc2_app_kit::NSResponder, objc2_foundation::NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "MBIconButton"]
    #[ivars = IconButtonIvars]
    pub struct IconButton;

    impl IconButton {
        #[unsafe(method(wantsUpdateLayer))]
        fn wants_update_layer(&self) -> Bool {
            Bool::YES
        }

        #[unsafe(method(updateLayer))]
        fn update_layer(&self) {
            let Some(layer) = self.layer() else { return };
            let ivars = self.ivars();
            let radius = ivars.radius.get();
            layer.setCornerRadius(radius);
            if radius > 0.0 {
                // SAFETY: konstanta statis Core Animation.
                layer.setCornerCurve(unsafe { kCACornerCurveContinuous });
            }
            if ivars.toggled.get() {
                let fill = ivars
                    .toggled_fill
                    .borrow()
                    .clone()
                    .unwrap_or_else(|| NSColor::colorWithWhite_alpha(1.0, 0.22));
                layer.setBackgroundColor(Some(&fill.CGColor()));
                layer.setBorderWidth(1.0);
                layer.setBorderColor(Some(&NSColor::colorWithWhite_alpha(1.0, 0.20).CGColor()));
            } else {
                let alpha = if ivars.hover.get() && self.isEnabled() { ivars.hover_alpha.get() } else { 0.0 };
                layer.setBackgroundColor(Some(&NSColor::colorWithWhite_alpha(1.0, alpha).CGColor()));
                layer.setBorderWidth(0.0);
            }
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

        /// Klik di subview (ikon/label baris aksi) diteruskan ke tombol ini sendiri.
        #[unsafe(method_id(hitTest:))]
        fn hit_test(&self, point: NSPoint) -> Option<Retained<NSView>> {
            let hit: Option<Retained<NSView>> = unsafe { msg_send![super(self), hitTest: point] };
            hit.map(|_| Retained::into_super(Retained::into_super(Retained::into_super(self.retain()))))
        }
    }
);

impl IconButton {
    fn base(
        mtm: MainThreadMarker,
        radius: f64,
        hover_alpha: f64,
        target: &ActionTarget,
        action: Sel,
    ) -> Retained<Self> {
        let ivars = IconButtonIvars::default();
        ivars.radius.set(radius);
        ivars.hover_alpha.set(hover_alpha);
        let this = Self::alloc(mtm).set_ivars(ivars);
        let this: Retained<Self> = unsafe { msg_send![super(this), initWithFrame: NSRect::ZERO] };
        this.setWantsLayer(true);
        this.setBordered(false);
        unsafe {
            this.setTarget(Some(target as &AnyObject));
            this.setAction(Some(action));
        }
        let options = NSTrackingAreaOptions::MouseEnteredAndExited
            | NSTrackingAreaOptions::ActiveAlways
            | NSTrackingAreaOptions::InVisibleRect;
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

    /// Tombol ikon persegi kecil untuk baris atas sidebar.
    pub fn toolbar(mtm: MainThreadMarker, image: &NSImage, target: &ActionTarget, action: Sel) -> Retained<Self> {
        let this = Self::base(mtm, 6.5, 0.14, target, action);
        this.setTitle(&NSString::new());
        this.setImage(Some(image));
        this.setImagePosition(NSCellImagePosition::ImageOnly);
        this.setContentTintColor(Some(&NSColor::colorWithWhite_alpha(1.0, 0.88)));
        this
    }

    /// Tombol baris bergaya sidebar (ikon sejajar favicon tab di x=8, label di
    /// x=32) dengan latar hover pill membulat.
    pub fn action_row(
        mtm: MainThreadMarker,
        title: &str,
        image: &NSImage,
        width: f64,
        target: &ActionTarget,
        action: Sel,
    ) -> Retained<Self> {
        let this = Self::base(mtm, 8.5, 0.10, target, action);
        this.setTitle(&NSString::new());
        let icon = NSImageView::imageViewWithImage(image, mtm);
        icon.setContentTintColor(Some(&NSColor::colorWithWhite_alpha(1.0, 0.80)));
        icon.setFrame(NSRect::new(NSPoint::new(8.0, 7.0), NSSize::new(16.0, 16.0)));
        this.addSubview(&icon);

        let label = NSTextField::labelWithString(&NSString::from_str(title), mtm);
        label.setFont(Some(&NSFont::systemFontOfSize_weight(13.0, unsafe { objc2_app_kit::NSFontWeightMedium })));
        label.setTextColor(Some(&NSColor::colorWithWhite_alpha(1.0, 0.82)));
        label.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
        label.setUsesSingleLineMode(true);
        label.setFrame(NSRect::new(NSPoint::new(32.0, 6.0), NSSize::new((width - 40.0).max(0.0), 17.0)));
        this.addSubview(&label);
        this
    }

    /// Menyetel status aktif/nonaktif dengan kontras optik yang jelas.
    pub fn set_active_enabled(&self, enabled: bool) {
        self.setEnabled(enabled);
        self.setAlphaValue(if enabled { 1.0 } else { 0.34 });
        let view: &NSView = self;
        view.setNeedsDisplay(true);
    }

    /// Menandai tombol sedang aktif (mis. panel Ask Claude terbuka) dengan pill lembut.
    pub fn set_toggled(&self, on: bool, fill: Option<&NSColor>) {
        self.ivars().toggled.set(on);
        *self.ivars().toggled_fill.borrow_mut() = fill.map(|c| c.retain());
        let view: &NSView = self;
        view.setNeedsDisplay(true);
    }

    /// Pill kecil bergaya footer (kontainer klik dengan hover, isi ditambah pemanggil).
    pub fn pill_container(mtm: MainThreadMarker, target: &ActionTarget, action: Sel) -> Retained<Self> {
        let this = Self::base(mtm, 7.5, 0.14, target, action);
        this.setTitle(&NSString::new());
        this
    }
}

define_class!(
    /// Spinner cincin melingkar berbasis `CAShapeLayer` (murni GPU, tidak
    /// menerima klik, menghormati Reduce Motion).
    #[unsafe(super(NSView, objc2_app_kit::NSResponder, objc2_foundation::NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "MBSpinnerView"]
    pub struct SpinnerView;

    impl SpinnerView {
        #[unsafe(method_id(hitTest:))]
        fn hit_test(&self, _point: NSPoint) -> Option<Retained<NSView>> {
            None
        }
    }
);

impl SpinnerView {
    pub fn new(mtm: MainThreadMarker, frame: NSRect) -> Retained<Self> {
        let this: Retained<Self> = unsafe { msg_send![Self::alloc(mtm), initWithFrame: frame] };
        this.setWantsLayer(true);
        if let Some(root) = this.layer() {
            let bounds = NSRect::new(NSPoint::ZERO, frame.size);
            let center = NSPoint::new(frame.size.width / 2.0, frame.size.height / 2.0);
            let stroke = 1.8;
            let inset = stroke / 2.0 + 0.5;
            let oval = NSRect::new(
                NSPoint::new(inset, inset),
                NSSize::new((frame.size.width - 2.0 * inset).max(2.0), (frame.size.height - 2.0 * inset).max(2.0)),
            );
            // SAFETY: tanpa transformasi (null).
            let path = unsafe { CGPath::with_ellipse_in_rect(oval, std::ptr::null()) };

            let track = CAShapeLayer::new();
            track.setBounds(bounds);
            track.setPosition(center);
            track.setPath(Some(&path));
            track.setFillColor(None);
            track.setStrokeColor(Some(&NSColor::colorWithWhite_alpha(1.0, 0.22).CGColor()));
            track.setLineWidth(stroke);
            root.addSublayer(&track);

            let arc = CAShapeLayer::new();
            arc.setBounds(bounds);
            arc.setPosition(center);
            arc.setPath(Some(&path));
            arc.setFillColor(None);
            arc.setStrokeColor(Some(&NSColor::colorWithWhite_alpha(1.0, 0.92).CGColor()));
            arc.setLineWidth(stroke);
            arc.setStrokeStart(0.0);
            arc.setStrokeEnd(0.72);
            // SAFETY: konstanta statis Core Animation.
            arc.setLineCap(unsafe { kCALineCapRound });
            if !NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion() {
                let spin = CABasicAnimation::animationWithKeyPath(Some(&NSString::from_str("transform.rotation.z")));
                let from = NSNumber::new_f64(0.0);
                let to = NSNumber::new_f64(-std::f64::consts::TAU);
                unsafe {
                    spin.setFromValue(Some(from.as_ref()));
                    spin.setToValue(Some(to.as_ref()));
                }
                spin.setDuration(0.85);
                spin.setRepeatCount(f32::INFINITY);
                spin.setRemovedOnCompletion(false);
                arc.addAnimation_forKey(&spin, Some(&NSString::from_str("mbSpin")));
            }
            root.addSublayer(&arc);
        }
        this
    }
}
