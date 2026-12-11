//! Sheet di jendela utama untuk pengelola password: kolom rahasia (master
//! password), konfirmasi, dan pilihan akun. Hanya satu sheet sekaligus;
//! balasan lewat closure di main thread.

use block2::RcBlock;
use browser_core::theme::{self, Rgb};
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAlert, NSAlertFirstButtonReturn, NSButton, NSColor, NSFont, NSLineBreakMode, NSModalResponse, NSPopUpButton,
    NSSecureTextField, NSTextAlignment, NSTextField, NSView, NSWindow,
};
use objc2_foundation::{NSObject, NSObjectProtocol, NSPoint, NSRect, NSRunLoop, NSSize, NSString};
use objc2_quartz_core::kCACornerCurveContinuous;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use zeroize::Zeroizing;

const FIELD_W: f64 = 280.0;
const ROW_H: f64 = 30.0;

thread_local! {
    static OPEN: Cell<bool> = const { Cell::new(false) };
}

/// Sebuah sheet sedang tampil; sheet baru tidak bisa dibuka.
pub fn is_open() -> bool {
    OPEN.with(|o| o.get())
}

fn alert(mtm: MainThreadMarker, title: &str, info: &str, buttons: &[&str]) -> Retained<NSAlert> {
    let alert = NSAlert::new(mtm);
    alert.setMessageText(&NSString::from_str(title));
    alert.setInformativeText(&NSString::from_str(info));
    for title in buttons {
        alert.addButtonWithTitle(&NSString::from_str(title));
    }
    alert
}

/// Uji otomatis, hanya di build debug: `MYBROWSER_DIALOG_SELFTEST` berisi
/// teks untuk kolom rahasia (mis. master password). Setiap dialog dijawab
/// otomatis dengan tombol ke-`MYBROWSER_DIALOG_CHOICE` (bawaan 0), dan
/// judulnya dicatat ke stderr.
#[cfg(debug_assertions)]
fn selftest(alert: &NSAlert) -> Option<String> {
    let master = std::env::var("MYBROWSER_DIALOG_SELFTEST").ok()?;
    eprintln!(
        "[selftest] dialog: {} | {}",
        alert.messageText(),
        alert.informativeText().to_string().replace('\n', " ")
    );
    Some(master)
}

/// Menampilkan sheet; `done` menerima indeks tombol (0 = pertama).
fn present(window: &NSWindow, alert: &NSAlert, done: impl FnOnce(usize) + 'static) -> bool {
    if is_open() {
        return false;
    }
    #[cfg(debug_assertions)]
    if selftest(alert).is_some() {
        let choice = std::env::var("MYBROWSER_DIALOG_CHOICE").ok().and_then(|c| c.parse().ok()).unwrap_or(0);
        let done = std::cell::Cell::new(Some(done));
        let block = RcBlock::new(move || {
            if let Some(done) = done.take() {
                done(choice);
            }
        });
        unsafe { objc2_foundation::NSRunLoop::mainRunLoop().performBlock(&block) };
        return true;
    }
    OPEN.with(|o| o.set(true));
    let done = RefCell::new(Some(done));
    let sheet = alert.window();
    let block = RcBlock::new(move |response: NSModalResponse| {
        // Sheet ini ditutup dulu, dan langkah berikutnya dijalankan di putaran
        // run loop berikutnya. Kalau langkah berikutnya membuka sheet lain
        // langsung dari dalam handler ini (mis. Save lalu master password),
        // sheet baru menempel di jendela tetapi tidak terlihat, sehingga
        // jendela terkunci tanpa dialog yang bisa ditutup.
        sheet.orderOut(None);
        OPEN.with(|o| o.set(false));
        let Some(done) = done.borrow_mut().take() else { return };
        let index = (response - NSAlertFirstButtonReturn).max(0) as usize;
        let next = Cell::new(Some(done));
        let later = RcBlock::new(move || {
            if let Some(done) = next.take() {
                done(index);
            }
        });
        // SAFETY: dari main thread ke run loop main thread.
        unsafe { NSRunLoop::mainRunLoop().performBlock(&later) };
    });
    alert.beginSheetModalForWindow_completionHandler(window, Some(&block));
    true
}

/// Sheet dengan tombol-tombol. `false` kalau sheet lain masih terbuka.
pub fn confirm(
    window: &NSWindow,
    title: &str,
    info: &str,
    buttons: &[&str],
    done: impl FnOnce(usize) + 'static,
) -> bool {
    let Some(mtm) = MainThreadMarker::new() else { return false };
    present(window, &alert(mtm, title, info, buttons), done)
}

/// Sheet dengan kolom rahasia (NSSecureTextField: selama kolom aktif,
/// ketikan tidak bisa dibaca aplikasi lain). `done` menerima isi kolom kalau
/// tombol pertama dipilih, `None` kalau batal.
pub fn ask_secrets(
    window: &NSWindow,
    title: &str,
    info: &str,
    placeholders: &[&str],
    confirm: &str,
    done: impl FnOnce(Option<Vec<Zeroizing<String>>>) + 'static,
) -> bool {
    let Some(mtm) = MainThreadMarker::new() else { return false };
    let alert = alert(mtm, title, info, &[confirm, "Cancel"]);
    let height = ROW_H * placeholders.len() as f64;
    let accessory =
        NSView::initWithFrame(NSView::alloc(mtm), NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(FIELD_W, height)));
    let fields: Vec<Retained<NSSecureTextField>> = placeholders
        .iter()
        .enumerate()
        .map(|(i, placeholder)| {
            let y = height - ROW_H * (i as f64 + 1.0) + 4.0;
            let field = NSSecureTextField::initWithFrame(
                NSSecureTextField::alloc(mtm),
                NSRect::new(NSPoint::new(0.0, y), NSSize::new(FIELD_W, 24.0)),
            );
            field.setPlaceholderString(Some(&NSString::from_str(placeholder)));
            accessory.addSubview(&field);
            field
        })
        .collect();
    alert.setAccessoryView(Some(&accessory));
    alert.layout();
    if let Some(first) = fields.first() {
        alert.window().setInitialFirstResponder(Some(first));
    }
    #[cfg(debug_assertions)]
    if let Ok(master) = std::env::var("MYBROWSER_DIALOG_SELFTEST") {
        for field in &fields {
            field.setStringValue(&NSString::from_str(&master));
        }
    }
    present(window, &alert, move |button| {
        let values =
            (button == 0).then(|| fields.iter().map(|f| Zeroizing::new(f.stringValue().to_string())).collect());
        for field in &fields {
            field.setStringValue(&NSString::from_str(""));
        }
        done(values);
    })
}

/// Sheet dengan daftar pilihan. `done` menerima indeks pilihan, atau `None`.
pub fn choose(
    window: &NSWindow,
    title: &str,
    info: &str,
    options: &[String],
    confirm: &str,
    done: impl FnOnce(Option<usize>) + 'static,
) -> bool {
    let Some(mtm) = MainThreadMarker::new() else { return false };
    let alert = alert(mtm, title, info, &[confirm, "Cancel"]);
    let popup = NSPopUpButton::initWithFrame_pullsDown(
        NSPopUpButton::alloc(mtm),
        NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(FIELD_W, 26.0)),
        false,
    );
    for option in options {
        popup.addItemWithTitle(&NSString::from_str(option));
    }
    alert.setAccessoryView(Some(&popup));
    present(window, &alert, move |button| {
        let index = popup.indexOfSelectedItem();
        done((button == 0 && index >= 0).then_some(index as usize));
    })
}

fn rgb_color(c: Rgb, alpha: f64) -> Retained<NSColor> {
    NSColor::colorWithSRGBRed_green_blue_alpha(
        f64::from(c[0]) / 255.0,
        f64::from(c[1]) / 255.0,
        f64::from(c[2]) / 255.0,
        alpha,
    )
}

struct SwatchTargetIvars {
    selected: Rc<Cell<usize>>,
    buttons: RefCell<Vec<Retained<NSButton>>>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "MBSwatchPickerTarget"]
    #[ivars = SwatchTargetIvars]
    struct SwatchPickerTarget;

    unsafe impl NSObjectProtocol for SwatchPickerTarget {}

    impl SwatchPickerTarget {
        #[unsafe(method(pickSwatch:))]
        fn pick_swatch(&self, sender: Option<&AnyObject>) {
            let idx: isize = match sender {
                Some(s) => unsafe { msg_send![s, tag] },
                None => return,
            };
            if idx >= 0 {
                self.ivars().selected.set(idx as usize);
                self.update_selection();
            }
        }
    }
);

impl SwatchPickerTarget {
    fn new(mtm: MainThreadMarker, selected: Rc<Cell<usize>>) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(SwatchTargetIvars { selected, buttons: RefCell::default() });
        unsafe { msg_send![super(this), init] }
    }

    fn update_selection(&self) {
        let chosen = self.ivars().selected.get();
        for (i, button) in self.ivars().buttons.borrow().iter().enumerate() {
            if let Some(layer) = button.layer() {
                if i == chosen {
                    layer.setBorderWidth(2.0);
                    layer.setBorderColor(Some(&NSColor::whiteColor().CGColor()));
                } else {
                    layer.setBorderWidth(1.0);
                    layer.setBorderColor(Some(&NSColor::colorWithWhite_alpha(1.0, 0.28).CGColor()));
                }
            }
        }
    }
}

/// Sheet "New Space…": kolom nama + kisi 8 pilihan tema.
pub fn new_space(
    window: &NSWindow,
    default_theme: &str,
    done: impl FnOnce(Option<(String, String)>) + 'static,
) -> bool {
    let Some(mtm) = MainThreadMarker::new() else { return false };
    let alert =
        alert(mtm, "New Space", "Each Space has its own tabs, history, and website logins.", &["Create", "Cancel"]);
    let height = 126.0;
    let accessory =
        NSView::initWithFrame(NSView::alloc(mtm), NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(FIELD_W, height)));

    let name_field = NSTextField::initWithFrame(
        NSTextField::alloc(mtm),
        NSRect::new(NSPoint::new(0.0, 98.0), NSSize::new(FIELD_W, 24.0)),
    );
    name_field.setPlaceholderString(Some(&NSString::from_str("Space name")));
    accessory.addSubview(&name_field);

    let theme_lbl = NSTextField::labelWithString(&NSString::from_str("Theme"), mtm);
    theme_lbl.setFont(Some(&NSFont::systemFontOfSize_weight(11.5, unsafe { objc2_app_kit::NSFontWeightMedium })));
    theme_lbl.setTextColor(Some(&NSColor::secondaryLabelColor()));
    theme_lbl.setFrame(NSRect::new(NSPoint::new(0.0, 74.0), NSSize::new(FIELD_W, 16.0)));
    accessory.addSubview(&theme_lbl);

    let initial_idx = theme::PRESETS.iter().position(|t| t.id == default_theme).unwrap_or(0);
    let selected = Rc::new(Cell::new(initial_idx));
    let picker = SwatchPickerTarget::new(mtm, selected.clone());

    let cols = 4usize;
    let gap = 8.0;
    let swatch_w = (FIELD_W - gap * (cols as f64 - 1.0)) / cols as f64;
    let swatch_h = 30.0;
    let mut buttons = Vec::with_capacity(theme::PRESETS.len());
    for (i, preset) in theme::PRESETS.iter().enumerate() {
        let row = i / cols;
        let col = i % cols;
        let x = col as f64 * (swatch_w + gap);
        // Baris 0 di atas (y = 38), baris 1 di bawah (y = 0).
        let y = if row == 0 { swatch_h + gap } else { 0.0 };
        let btn = unsafe {
            NSButton::buttonWithTitle_target_action(
                &NSString::new(),
                Some(&*picker as &AnyObject),
                Some(sel!(pickSwatch:)),
                mtm,
            )
        };
        btn.setBordered(false);
        btn.setTag(i as isize);
        btn.setFrame(NSRect::new(NSPoint::new(x, y), NSSize::new(swatch_w, swatch_h)));
        btn.setWantsLayer(true);
        if let Some(layer) = btn.layer() {
            layer.setCornerRadius(7.0);
            // SAFETY: konstanta statis Core Animation.
            layer.setCornerCurve(unsafe { kCACornerCurveContinuous });
            layer.setBackgroundColor(Some(&rgb_color(preset.stops[1], 1.0).CGColor()));
        }
        btn.setToolTip(Some(&NSString::from_str(preset.name)));

        let dot =
            NSView::initWithFrame(NSView::alloc(mtm), NSRect::new(NSPoint::new(6.0, 11.0), NSSize::new(8.0, 8.0)));
        dot.setWantsLayer(true);
        if let Some(layer) = dot.layer() {
            layer.setCornerRadius(4.0);
            layer.setBackgroundColor(Some(&rgb_color(preset.dot, 1.0).CGColor()));
        }
        btn.addSubview(&dot);

        let lbl = NSTextField::labelWithString(&NSString::from_str(preset.name), mtm);
        lbl.setFont(Some(&NSFont::systemFontOfSize_weight(10.5, unsafe { objc2_app_kit::NSFontWeightMedium })));
        lbl.setTextColor(Some(&NSColor::whiteColor()));
        lbl.setAlignment(NSTextAlignment::Left);
        lbl.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
        lbl.setUsesSingleLineMode(true);
        lbl.setFrame(NSRect::new(NSPoint::new(17.0, 8.0), NSSize::new((swatch_w - 20.0).max(0.0), 14.0)));
        btn.addSubview(&lbl);

        accessory.addSubview(&btn);
        buttons.push(btn);
    }
    *picker.ivars().buttons.borrow_mut() = buttons;
    picker.update_selection();

    alert.setAccessoryView(Some(&accessory));
    alert.layout();
    alert.window().setInitialFirstResponder(Some(&name_field));
    present(window, &alert, move |button| {
        let _keep_picker = picker;
        let result = (button == 0).then(|| {
            let name = name_field.stringValue().to_string().trim().to_string();
            let theme_id = theme::PRESETS.get(selected.get()).unwrap_or(&theme::PRESETS[0]).id.to_string();
            (!name.is_empty()).then_some((name, theme_id))
        });
        done(result.flatten());
    })
}

/// Sheet "Rename Space…": kolom nama terisi nama saat ini.
pub fn rename_space(window: &NSWindow, current_name: &str, done: impl FnOnce(Option<String>) + 'static) -> bool {
    let Some(mtm) = MainThreadMarker::new() else { return false };
    let alert = alert(mtm, "Rename Space", "Enter a new name for this Space.", &["Rename", "Cancel"]);
    let field = NSTextField::initWithFrame(
        NSTextField::alloc(mtm),
        NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(FIELD_W, 24.0)),
    );
    field.setStringValue(&NSString::from_str(current_name));
    field.setPlaceholderString(Some(&NSString::from_str("Space name")));
    alert.setAccessoryView(Some(&field));
    alert.layout();
    alert.window().setInitialFirstResponder(Some(&field));
    present(window, &alert, move |button| {
        let result = (button == 0).then(|| {
            let name = field.stringValue().to_string().trim().to_string();
            (!name.is_empty()).then_some(name)
        });
        done(result.flatten());
    })
}

/// Sheet konfirmasi hapus Space (teks sesuai spesifikasi §4).
pub fn delete_space(window: &NSWindow, space_name: &str, done: impl FnOnce(bool) + 'static) -> bool {
    let title = format!("Delete Space “{space_name}”?");
    let info = "Its tabs, history, archived tabs, and website data (logins, cookies, cache) will be deleted. Saved passwords are kept.";
    confirm(window, &title, info, &["Delete Space", "Cancel"], move |button| done(button == 0))
}
