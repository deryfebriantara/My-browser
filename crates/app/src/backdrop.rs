//! Latar jendela: gradasi tema Space di belakang sidebar dan kartu, sebagai
//! `CAGradientLayer` (digambar GPU, tanpa bitmap seukuran jendela). Area
//! kosongnya bisa diseret untuk memindahkan jendela.

use browser_core::theme::{Rgb, Theme};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{NSColor, NSView, NSWorkspace};
use objc2_foundation::{NSArray, NSPoint, NSRect, NSString};
use objc2_quartz_core::{
    CABasicAnimation, CAGradientLayer, CALayer, CAMediaTiming, CAMediaTimingFunction, CATransaction,
    kCAMediaTimingFunctionEaseInEaseOut,
};
use std::cell::Cell;

/// Durasi transisi gradasi saat berpindah Space (~200 ms, dilewati saat Reduce Motion).
const THEME_FADE_SECS: f64 = 0.20;

fn color(c: Rgb, alpha: f64) -> Retained<NSColor> {
    NSColor::colorWithSRGBRed_green_blue_alpha(
        f64::from(c[0]) / 255.0,
        f64::from(c[1]) / 255.0,
        f64::from(c[2]) / 255.0,
        alpha,
    )
}

/// Titik awal dan akhir gradasi (satuan 0–1, titik nol kiri bawah) untuk
/// sudut CSS (0 = ke atas, searah jarum jam).
fn endpoints(css_deg: f64) -> (NSPoint, NSPoint) {
    let rad = (90.0 - css_deg).to_radians();
    let (dx, dy) = (rad.cos() / 2.0, rad.sin() / 2.0);
    (NSPoint::new(0.5 - dx, 0.5 - dy), NSPoint::new(0.5 + dx, 0.5 + dy))
}

pub struct BackdropIvars {
    theme: Cell<&'static Theme>,
    /// Opasitas tint gradasi di atas kaca buram (1.0 saat Reduce Transparency).
    tint_alpha: Cell<f64>,
}

define_class!(
    #[unsafe(super(NSView, objc2_app_kit::NSResponder, objc2_foundation::NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "MBBackdrop"]
    #[ivars = BackdropIvars]
    pub struct Backdrop;

    impl Backdrop {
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
            self.apply_theme(false);
        }

        #[unsafe(method(mouseDownCanMoveWindow))]
        fn mouse_down_can_move_window(&self) -> Bool {
            Bool::YES
        }
    }
);

impl Backdrop {
    /// Latar jendela: tint transparan halus di atas `NSVisualEffectView` kaca buram.
    pub fn new(mtm: MainThreadMarker, theme: &'static Theme) -> Retained<Self> {
        Self::with_alpha(mtm, theme, 0.78)
    }

    /// Latar sidebar melayang (overlay) di atas halaman web: lebih pekat agar
    /// teks tetap tajam di atas situs berlatar terang.
    pub fn overlay(mtm: MainThreadMarker, theme: &'static Theme) -> Retained<Self> {
        Self::with_alpha(mtm, theme, 0.94)
    }

    fn with_alpha(mtm: MainThreadMarker, theme: &'static Theme, tint_alpha: f64) -> Retained<Self> {
        let this =
            Self::alloc(mtm).set_ivars(BackdropIvars { theme: Cell::new(theme), tint_alpha: Cell::new(tint_alpha) });
        let this: Retained<Self> = unsafe { msg_send![super(this), initWithFrame: NSRect::ZERO] };
        this.setWantsLayer(true);
        // Warna disetel langsung: AppKit tidak selalu memanggil updateLayer
        // untuk view dengan backing layer sendiri.
        this.apply_theme(false);
        this
    }

    /// Mengganti tema gradasi latar. Bila `animate` benar (dan Reduce Motion
    /// tidak aktif), gradasi berpindah halus selama ~200 ms.
    pub fn set_theme(&self, theme: &'static Theme, animate: bool) {
        let changed = self.ivars().theme.get().id != theme.id;
        self.ivars().theme.set(theme);
        self.apply_theme(animate && changed);
    }

    /// Menerapkan gradasi tema ke layer (atau warna polos saat Increase Contrast).
    fn apply_theme(&self, animate: bool) {
        let Some(layer) = self.layer() else { return };
        let Ok(gradient) = layer.downcast::<CAGradientLayer>() else { return };
        let theme = self.ivars().theme.get();
        let workspace = NSWorkspace::sharedWorkspace();
        let should_animate = animate && !workspace.accessibilityDisplayShouldReduceMotion();

        CATransaction::begin();
        CATransaction::setDisableActions(true);
        if workspace.accessibilityDisplayShouldIncreaseContrast() {
            let new_bg = color(theme.stops[0], 1.0).CGColor();
            if should_animate && let Some(old_bg) = gradient.backgroundColor() {
                let anim = CABasicAnimation::animationWithKeyPath(Some(&NSString::from_str("backgroundColor")));
                // SAFETY: CGColor dijembatani gratis (toll-free) ke AnyObject.
                unsafe {
                    let from: &AnyObject = &*(Retained::as_ptr(&old_bg).cast::<AnyObject>());
                    let to: &AnyObject = &*(Retained::as_ptr(&new_bg).cast::<AnyObject>());
                    anim.setFromValue(Some(from));
                    anim.setToValue(Some(to));
                }
                anim.setDuration(THEME_FADE_SECS);
                let timing = CAMediaTimingFunction::functionWithName(unsafe { kCAMediaTimingFunctionEaseInEaseOut });
                anim.setTimingFunction(Some(&timing));
                gradient.addAnimation_forKey(&anim, Some(&NSString::from_str("mbThemeFade")));
            }
            unsafe { gradient.setColors(None) };
            gradient.setBackgroundColor(Some(&new_bg));
            CATransaction::commit();
            return;
        }
        let alpha =
            if workspace.accessibilityDisplayShouldReduceTransparency() { 1.0 } else { self.ivars().tint_alpha.get() };
        let cg: Vec<_> = theme.stops.iter().map(|c| color(*c, alpha).CGColor()).collect();
        // SAFETY: CGColor dijembatani gratis (toll-free) ke objek Objective-C.
        let objects: Vec<&AnyObject> =
            cg.iter().map(|c| unsafe { &*(Retained::as_ptr(c).cast::<AnyObject>()) }).collect();
        let array = NSArray::from_slice(&objects);
        if should_animate && let Some(old_colors) = gradient.colors() {
            let anim = CABasicAnimation::animationWithKeyPath(Some(&NSString::from_str("colors")));
            unsafe {
                anim.setFromValue(Some(&*old_colors));
                anim.setToValue(Some(&*array));
            }
            anim.setDuration(THEME_FADE_SECS);
            let timing = CAMediaTimingFunction::functionWithName(unsafe { kCAMediaTimingFunctionEaseInEaseOut });
            anim.setTimingFunction(Some(&timing));
            gradient.addAnimation_forKey(&anim, Some(&NSString::from_str("mbThemeFade")));
        }
        gradient.setBackgroundColor(None);
        unsafe { gradient.setColors(Some(&array)) };
        let (start, end) = endpoints(theme.angle_deg);
        gradient.setStartPoint(start);
        gradient.setEndPoint(end);
        CATransaction::commit();
    }

    /// Kelas layer dan jumlah warna gradasinya (untuk pengujian).
    #[cfg(debug_assertions)]
    pub fn layer_info(&self) -> String {
        let Some(layer) = self.layer() else { return "tanpa layer".into() };
        let class = layer.class().name().to_string_lossy().to_string();
        let colors = layer.downcast::<CAGradientLayer>().ok().and_then(|g| g.colors()).map_or(0, |c| c.count());
        format!("{class} colors={colors} frame={:?}", self.frame())
    }

    #[cfg(debug_assertions)]
    pub fn theme(&self) -> &'static Theme {
        self.ivars().theme.get()
    }
}
