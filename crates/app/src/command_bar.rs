//! Command bar melayang (§8): jendela anak tanpa bingkai di tengah atas kartu
//! halaman, dipicu oleh ⌘T / "＋ New Tab" (mode `NewTab`) dan ⌘L / klik tampilan
//! alamat sidebar (mode `CurrentTab`). Native AppKit tanpa WebView.

use crate::actions::ActionTarget;
use crate::command_menu::{self, CommandAction, MenuCommand};
use crate::icons;
use crate::paint::PaintView;
use crate::state::AppState;
use block2::RcBlock;
use browser_core::address_edit::{AddressEdit, Effect, Key};
use browser_core::suggest::{CommandBarMode, CommandCandidate, Suggestion, SuggestionKind, SuggestionSection};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool, ProtocolObject, Sel};
use objc2::{AllocAnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, Message, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAppearance, NSAppearanceCustomization, NSAppearanceNameDarkAqua, NSApplication, NSBackingStoreType, NSBox,
    NSBoxType, NSButton, NSColor, NSEvent, NSEventModifierFlags, NSFocusRingType, NSFont, NSImage, NSImageView,
    NSLineBreakMode, NSText, NSTextAlignment, NSTextField, NSTextView, NSTitlePosition, NSView,
    NSVisualEffectBlendingMode, NSVisualEffectMaterial, NSVisualEffectState, NSVisualEffectView, NSWindow,
    NSWindowOrderingMode, NSWindowStyleMask,
};
use objc2_foundation::{NSAttributedString, NSDictionary, NSPoint, NSRange, NSRect, NSRunLoop, NSSize, NSString};
use objc2_quartz_core::kCACornerCurveContinuous;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

const MAX_WIDTH: f64 = 560.0;
const MIN_WIDTH: f64 = 280.0;
const CARD_HORIZONTAL_MARGIN: f64 = 40.0;
const TOP_OFFSET: f64 = 70.0;
const CORNER_RADIUS: f64 = 14.0;
const INPUT_HEIGHT: f64 = 50.0;
const DIVIDER_HEIGHT: f64 = 1.0;
const LIST_PADDING_TOP: f64 = 6.0;
const LIST_PADDING_BOTTOM: f64 = 8.0;
const SIDE_PADDING: f64 = 8.0;
const SECTION_HEADER_HEIGHT: f64 = 24.0;
const ROW_HEIGHT: f64 = 38.0;

/// Lebar command bar terhadap lebar kartu halaman (§8):
/// `min(560, card_width - 40).max(280)`.
pub(crate) fn compute_width(card_width: f64) -> f64 {
    (card_width - CARD_HORIZONTAL_MARGIN).clamp(MIN_WIDTH, MAX_WIDTH)
}

/// Posisi dan ukuran jendela command bar (koordinat layar) terpusat horizontal
/// di atas kartu halaman, ~70 pt di bawah tepi atas kartu.
pub(crate) fn compute_bar_rect(card_screen: NSRect, bar_height: f64) -> NSRect {
    let width = compute_width(card_screen.size.width);
    let x = (card_screen.origin.x + (card_screen.size.width - width) / 2.0).round();
    let card_top = card_screen.origin.y + card_screen.size.height;
    let effective_offset = TOP_OFFSET.min(((card_screen.size.height - INPUT_HEIGHT).max(0.0)) / 2.0);
    let bar_top = card_top - effective_offset;
    let y = (bar_top - bar_height).round();
    NSRect::new(NSPoint::new(x, y), NSSize::new(width, bar_height))
}

/// Satu item tata letak daftar hasil (judul bagian atau baris saran), dengan
/// posisi `y_from_top` dari tepi atas area daftar.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum ListEntry {
    Header { title: &'static str, y_from_top: f64, height: f64 },
    Row { index: usize, y_from_top: f64, height: f64 },
}

/// Tata letak vertikal area hasil dan total tinggi jendela command bar.
/// Mengembalikan `(entries, list_height, total_height)`.
pub(crate) fn compute_list_layout(rows: &[Suggestion]) -> (Vec<ListEntry>, f64, f64) {
    if rows.is_empty() {
        return (Vec::new(), 0.0, INPUT_HEIGHT);
    }
    let mut entries = Vec::with_capacity(rows.len() + 6);
    let mut y = LIST_PADDING_TOP;
    let mut prev_section: Option<SuggestionSection> = None;
    for (index, row) in rows.iter().enumerate() {
        if prev_section != Some(row.section) {
            if let Some(title) = row.section.header() {
                entries.push(ListEntry::Header { title, y_from_top: y, height: SECTION_HEADER_HEIGHT });
                y += SECTION_HEADER_HEIGHT;
            }
            prev_section = Some(row.section);
        }
        entries.push(ListEntry::Row { index, y_from_top: y, height: ROW_HEIGHT });
        y += ROW_HEIGHT;
    }
    let list_height = y + LIST_PADDING_BOTTOM;
    let total_height = INPUT_HEIGHT + DIVIDER_HEIGHT + list_height;
    (entries, list_height, total_height)
}

/// Panjang UTF-16, satuan yang dipakai `NSString` dan `NSRange`.
fn utf16_len(text: &str) -> usize {
    text.encode_utf16().count()
}

struct WindowIvars {
    target: RefCell<Option<Retained<ActionTarget>>>,
}

define_class!(
    /// Jendela borderless yang tetap bisa menjadi key window agar input field
    /// di dalamnya menerima fokus keyboard, serta menangkap ⌘Enter dan Esc.
    #[unsafe(super(NSWindow, objc2_app_kit::NSResponder, objc2_foundation::NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "MBCommandBarWindow"]
    #[ivars = WindowIvars]
    struct CommandBarWindow;

    impl CommandBarWindow {
        #[unsafe(method(canBecomeKeyWindow))]
        fn can_become_key_window(&self) -> Bool {
            Bool::YES
        }

        #[unsafe(method(canBecomeMainWindow))]
        fn can_become_main_window(&self) -> Bool {
            Bool::NO
        }

        #[unsafe(method(performKeyEquivalent:))]
        fn perform_key_equivalent(&self, event: &NSEvent) -> Bool {
            let mods = event.modifierFlags();
            let cmd = mods.contains(NSEventModifierFlags::Command);
            let other = mods.contains(NSEventModifierFlags::Control) || mods.contains(NSEventModifierFlags::Option);
            if cmd && !other {
                let is_return = event.charactersIgnoringModifiers().is_some_and(|s| {
                    let s = s.to_string();
                    s == "\r" || s == "\u{0003}"
                });
                if is_return && let Some(target) = self.ivars().target.borrow().as_ref() {
                    let _: () = unsafe { msg_send![&**target, commandBarCmdEnter: self] };
                    return Bool::YES;
                }
            }
            unsafe { msg_send![super(self), performKeyEquivalent: event] }
        }

        #[unsafe(method(cancelOperation:))]
        fn cancel_operation(&self, _sender: Option<&AnyObject>) {
            if let Some(target) = self.ivars().target.borrow().as_ref() {
                let _: () = unsafe { msg_send![&**target, dismissCommandBar: self] };
            }
        }
    }
);

impl CommandBarWindow {
    fn new(mtm: MainThreadMarker, rect: NSRect, target: &ActionTarget) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(WindowIvars { target: RefCell::new(Some(target.retain())) });
        let window: Retained<Self> = unsafe {
            msg_send![
                super(this),
                initWithContentRect: rect,
                styleMask: NSWindowStyleMask::Borderless,
                backing: NSBackingStoreType::Buffered,
                defer: false
            ]
        };
        unsafe { window.setReleasedWhenClosed(false) };
        window.setOpaque(false);
        window.setBackgroundColor(Some(&NSColor::clearColor()));
        window.setHasShadow(true);
        window.setAppearance(NSAppearance::appearanceNamed(unsafe { NSAppearanceNameDarkAqua }).as_deref());
        window.setDelegate(Some(ProtocolObject::from_ref(target)));
        window
    }
}

define_class!(
    /// Tombol transparan di atas satu baris hasil yang menerima klik pertama.
    #[unsafe(super(NSButton, objc2_app_kit::NSControl, NSView, objc2_app_kit::NSResponder, objc2_foundation::NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "MBCommandBarRowButton"]
    struct RowButton;

    impl RowButton {
        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _event: Option<&NSEvent>) -> Bool {
            Bool::YES
        }
    }
);

fn icon_for(kind: &SuggestionKind) -> Retained<NSImage> {
    let weight = unsafe { objc2_app_kit::NSFontWeightMedium };
    match kind {
        SuggestionKind::Search => icons::symbol("magnifyingglass", "Search", 13.5, weight),
        SuggestionKind::Url => icons::symbol("globe", "Website", 13.5, weight),
        SuggestionKind::History => icons::symbol_fallback("clock.arrow.circlepath", "clock", "History", 13.5, weight),
        SuggestionKind::SwitchTab(_) => {
            icons::symbol_fallback("macwindow.on.rectangle", "square.on.square", "Switch tab", 13.5, weight)
        }
        SuggestionKind::Archived => icons::symbol_fallback("archivebox", "tray", "Archived tab", 13.5, weight),
        SuggestionKind::Command(_) => icons::symbol_fallback("command", "terminal", "Command", 13.0, weight),
    }
}

fn label(mtm: MainThreadMarker, text: &str, font: &NSFont, color: &NSColor, frame: NSRect) -> Retained<NSTextField> {
    let field = NSTextField::labelWithString(&NSString::from_str(text), mtm);
    field.setFrame(frame);
    field.setFont(Some(font));
    field.setTextColor(Some(color));
    field.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
    field.setUsesSingleLineMode(true);
    field
}

fn measure_text_width(text: &str, font: &NSFont) -> f64 {
    use objc2_app_kit::NSStringDrawing;
    // SAFETY: atribut NSFontAttributeName dengan nilai NSFont valid.
    unsafe {
        let attrs = NSDictionary::<NSString, AnyObject>::from_slices(
            &[objc2_app_kit::NSFontAttributeName],
            &[font as &AnyObject],
        );
        NSString::from_str(text).sizeWithAttributes(Some(&attrs)).width.ceil()
    }
}

struct BarViews {
    window: Retained<CommandBarWindow>,
    background: Retained<NSVisualEffectView>,
    tint: Retained<PaintView>,
    input_icon: Retained<NSImageView>,
    input: Retained<NSTextField>,
    divider: Retained<PaintView>,
    rows_view: Retained<NSView>,
    search_icon: Retained<NSImage>,
    globe_icon: Retained<NSImage>,
}

impl BarViews {
    fn new(mtm: MainThreadMarker, target: &ActionTarget) -> Self {
        let rect = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(MAX_WIDTH, INPUT_HEIGHT));
        let window = CommandBarWindow::new(mtm, rect, target);

        let content = NSView::initWithFrame(NSView::alloc(mtm), rect);
        content.setWantsLayer(true);
        if let Some(layer) = content.layer() {
            layer.setCornerRadius(CORNER_RADIUS);
            // SAFETY: konstanta statis Core Animation.
            layer.setCornerCurve(unsafe { kCACornerCurveContinuous });
            layer.setMasksToBounds(true);
        }

        let dark = NSAppearance::appearanceNamed(unsafe { NSAppearanceNameDarkAqua });
        let background = NSVisualEffectView::initWithFrame(NSVisualEffectView::alloc(mtm), rect);
        background.setMaterial(NSVisualEffectMaterial::HUDWindow);
        background.setBlendingMode(NSVisualEffectBlendingMode::BehindWindow);
        background.setState(NSVisualEffectState::Active);
        background.setAppearance(dark.as_deref());
        background.setWantsLayer(true);
        if let Some(layer) = background.layer() {
            layer.setCornerRadius(CORNER_RADIUS);
            // SAFETY: konstanta statis Core Animation.
            layer.setCornerCurve(unsafe { kCACornerCurveContinuous });
            layer.setMasksToBounds(true);
        }
        content.addSubview(&background);

        // Lapisan gelap tipis dengan garis tepi halus di atas kaca buram agar
        // teks selalu terbaca jelas baik di atas halaman terang maupun gelap.
        let tint =
            PaintView::raised(mtm, &NSColor::colorWithSRGBRed_green_blue_alpha(0.08, 0.08, 0.11, 0.52), CORNER_RADIUS);
        tint.setFrame(rect);
        content.addSubview(&tint);

        let medium = unsafe { objc2_app_kit::NSFontWeightMedium };
        let search_icon = icons::symbol("magnifyingglass", "Search", 15.0, medium);
        let globe_icon = icons::symbol("globe", "Address", 15.0, medium);
        let input_icon = NSImageView::imageViewWithImage(&search_icon, mtm);
        input_icon.setContentTintColor(Some(&NSColor::colorWithWhite_alpha(1.0, 0.58)));
        content.addSubview(&input_icon);

        let input = NSTextField::new(mtm);
        input.setBezeled(false);
        input.setDrawsBackground(false);
        input.setFocusRingType(NSFocusRingType::None);
        let input_font = NSFont::systemFontOfSize(16.0);
        input.setFont(Some(&input_font));
        input.setTextColor(Some(&NSColor::whiteColor()));
        input.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
        input.setUsesSingleLineMode(true);
        let placeholder_str = NSString::from_str("Search or enter address…");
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
        unsafe {
            input.setDelegate(Some(ProtocolObject::from_ref(target)));
        }
        content.addSubview(&input);

        let divider = PaintView::fill(mtm, &NSColor::colorWithWhite_alpha(1.0, 0.10), 0.0);
        divider.setHidden(true);
        content.addSubview(&divider);

        let rows_view = NSView::initWithFrame(NSView::alloc(mtm), NSRect::ZERO);
        rows_view.setHidden(true);
        content.addSubview(&rows_view);

        window.setContentView(Some(&content));
        BarViews { window, background, tint, input_icon, input, divider, rows_view, search_icon, globe_icon }
    }

    fn layout(&self, width: f64, height: f64, list_height: f64) {
        let full = NSRect::new(NSPoint::ZERO, NSSize::new(width, height));
        self.background.setFrame(full);
        self.tint.setFrame(full);
        let input_bottom = height - INPUT_HEIGHT;
        self.input_icon.setFrame(NSRect::new(
            NSPoint::new(16.0, input_bottom + (INPUT_HEIGHT - 18.0) / 2.0),
            NSSize::new(18.0, 18.0),
        ));
        self.input.setFrame(NSRect::new(
            NSPoint::new(44.0, input_bottom + (INPUT_HEIGHT - 24.0) / 2.0),
            NSSize::new((width - 60.0).max(0.0), 24.0),
        ));
        let has_rows = list_height > 0.0;
        self.divider.setHidden(!has_rows);
        self.rows_view.setHidden(!has_rows);
        if has_rows {
            self.divider.setFrame(NSRect::new(
                NSPoint::new(0.0, input_bottom - DIVIDER_HEIGHT),
                NSSize::new(width, DIVIDER_HEIGHT),
            ));
            self.rows_view.setFrame(NSRect::new(NSPoint::ZERO, NSSize::new(width, list_height)));
        }
    }

    fn clear_rows(&self) {
        for sub in self.rows_view.subviews().iter() {
            sub.removeFromSuperview();
        }
    }

    fn render_rows(
        &self,
        rows: &[Suggestion],
        entries: &[ListEntry],
        selected: usize,
        width: f64,
        list_height: f64,
        target: &ActionTarget,
    ) {
        let mtm = MainThreadMarker::from(&*self.window);
        self.clear_rows();
        let inner = (width - 2.0 * SIDE_PADDING).max(0.0);
        let semibold = unsafe { objc2_app_kit::NSFontWeightSemibold };
        let medium = unsafe { objc2_app_kit::NSFontWeightMedium };
        let header_font = NSFont::systemFontOfSize_weight(11.0, semibold);
        let header_color = NSColor::colorWithWhite_alpha(1.0, 0.46);
        let title_font = NSFont::systemFontOfSize(13.5);
        let detail_font = NSFont::systemFontOfSize(11.0);
        let badge_font = NSFont::systemFontOfSize_weight(11.0, medium);

        for entry in entries {
            match *entry {
                ListEntry::Header { title, y_from_top, height } => {
                    let y = list_height - y_from_top - height;
                    let hdr = label(
                        mtm,
                        title,
                        &header_font,
                        &header_color,
                        NSRect::new(
                            NSPoint::new(SIDE_PADDING + 12.0, y + 4.0),
                            NSSize::new((inner - 24.0).max(0.0), 15.0),
                        ),
                    );
                    self.rows_view.addSubview(&hdr);
                }
                ListEntry::Row { index, y_from_top, height } => {
                    let Some(row) = rows.get(index) else { continue };
                    let y = list_height - y_from_top - height;
                    let chosen = index == selected;
                    if chosen {
                        let highlight = NSBox::initWithFrame(
                            NSBox::alloc(mtm),
                            NSRect::new(NSPoint::new(SIDE_PADDING, y), NSSize::new(inner, height)),
                        );
                        highlight.setBoxType(NSBoxType::Custom);
                        highlight.setTitlePosition(NSTitlePosition::NoTitle);
                        highlight.setCornerRadius(8.0);
                        highlight.setWantsLayer(true);
                        if let Some(layer) = highlight.layer() {
                            // SAFETY: konstanta statis Core Animation.
                            layer.setCornerCurve(unsafe { kCACornerCurveContinuous });
                        }
                        highlight.setBorderWidth(0.0);
                        highlight.setFillColor(&NSColor::selectedContentBackgroundColor());
                        self.rows_view.addSubview(&highlight);
                    }

                    let (title_color, detail_color, icon_color) = if chosen {
                        (NSColor::whiteColor(), NSColor::colorWithWhite_alpha(1.0, 0.85), NSColor::whiteColor())
                    } else {
                        (
                            NSColor::colorWithWhite_alpha(1.0, 0.94),
                            NSColor::colorWithWhite_alpha(1.0, 0.56),
                            NSColor::colorWithWhite_alpha(1.0, 0.65),
                        )
                    };

                    let image = icon_for(&row.kind);
                    let icon = NSImageView::imageViewWithImage(&image, mtm);
                    icon.setFrame(NSRect::new(
                        NSPoint::new(SIDE_PADDING + 10.0, y + (height - 16.0) / 2.0),
                        NSSize::new(16.0, 16.0),
                    ));
                    icon.setContentTintColor(Some(&icon_color));
                    self.rows_view.addSubview(&icon);

                    let text_x = SIDE_PADDING + 36.0;
                    if matches!(row.kind, SuggestionKind::Command(_)) {
                        let mut badge_reserved = 0.0;
                        if !row.detail.is_empty() {
                            let shortcut_w = measure_text_width(&row.detail, &badge_font);
                            let badge_w = (shortcut_w + 12.0).max(24.0);
                            let badge_h = 20.0;
                            let badge_x = SIDE_PADDING + inner - 10.0 - badge_w;
                            let badge_y = y + (height - badge_h) / 2.0;
                            let badge = PaintView::pill(
                                mtm,
                                &NSColor::colorWithWhite_alpha(1.0, if chosen { 0.22 } else { 0.10 }),
                                &NSColor::colorWithWhite_alpha(1.0, if chosen { 0.28 } else { 0.14 }),
                                5.0,
                            );
                            badge.setFrame(NSRect::new(NSPoint::new(badge_x, badge_y), NSSize::new(badge_w, badge_h)));
                            let badge_label = label(
                                mtm,
                                &row.detail,
                                &badge_font,
                                &NSColor::colorWithWhite_alpha(1.0, if chosen { 0.96 } else { 0.78 }),
                                NSRect::new(NSPoint::new(0.0, 2.0), NSSize::new(badge_w, 15.0)),
                            );
                            badge_label.setAlignment(NSTextAlignment::Center);
                            badge.addSubview(&badge_label);
                            self.rows_view.addSubview(&badge);
                            badge_reserved = badge_w + 16.0;
                        }
                        let text_w = (SIDE_PADDING + inner - text_x - 10.0 - badge_reserved).max(0.0);
                        let title = label(
                            mtm,
                            &row.title,
                            &title_font,
                            &title_color,
                            NSRect::new(NSPoint::new(text_x, y + (height - 18.0) / 2.0), NSSize::new(text_w, 18.0)),
                        );
                        self.rows_view.addSubview(&title);
                    } else {
                        let text_w = (inner - 46.0).max(0.0);
                        let single = row.detail.is_empty() || row.detail == row.title;
                        let title_y = if single { y + (height - 18.0) / 2.0 } else { y + 18.0 };
                        let title = label(
                            mtm,
                            &row.title,
                            &title_font,
                            &title_color,
                            NSRect::new(NSPoint::new(text_x, title_y), NSSize::new(text_w, 18.0)),
                        );
                        self.rows_view.addSubview(&title);
                        if !single {
                            let detail = label(
                                mtm,
                                &row.detail,
                                &detail_font,
                                &detail_color,
                                NSRect::new(NSPoint::new(text_x, y + 3.0), NSSize::new(text_w, 14.0)),
                            );
                            self.rows_view.addSubview(&detail);
                        }
                    }

                    let button: Retained<RowButton> = unsafe {
                        msg_send![
                            RowButton::alloc(mtm),
                            initWithFrame: NSRect::new(NSPoint::new(SIDE_PADDING, y), NSSize::new(inner, height))
                        ]
                    };
                    button.setTransparent(true);
                    button.setBordered(false);
                    button.setTitle(&NSString::new());
                    button.setTag(index as isize);
                    unsafe {
                        button.setTarget(Some(target));
                        button.setAction(Some(sel!(commandBarRowClicked:)));
                        let description = if row.detail.is_empty() {
                            row.title.clone()
                        } else {
                            format!("{}, {}", row.title, row.detail)
                        };
                        let description = NSString::from_str(&description);
                        let _: () = msg_send![&*button, setAccessibilityLabel: &*description];
                    }
                    self.rows_view.addSubview(&button);
                }
            }
        }
    }
}

/// Pengontrol command bar (§8): mengelola jendela melayang, state machine
/// `AddressEdit::command_bar()`, snapshot perintah menu, dan eksekusi hasil.
pub struct CommandBar {
    edit: RefCell<AddressEdit>,
    mode: Cell<CommandBarMode>,
    open: Cell<bool>,
    closing: Cell<bool>,
    commands: RefCell<Vec<MenuCommand>>,
    views: RefCell<Option<BarViews>>,
}

impl Default for CommandBar {
    fn default() -> Self {
        Self {
            edit: RefCell::new(AddressEdit::command_bar()),
            mode: Cell::new(CommandBarMode::NewTab),
            open: Cell::new(false),
            closing: Cell::new(false),
            commands: RefCell::new(Vec::new()),
            views: RefCell::new(None),
        }
    }
}

impl CommandBar {
    pub fn is_open(&self) -> bool {
        self.open.get()
    }

    /// Membuka command bar pada `mode` tertentu (`NewTab` untuk ⌘T, `CurrentTab`
    /// untuk ⌘L / klik tampilan alamat sidebar).
    pub fn open(&self, state: &Rc<AppState>, mode: CommandBarMode) {
        if self.open.get() {
            self.close_internal(state, true);
        }
        // Tutup overlay sidebar bila sedang melayang agar tidak bertumpuk di belakang bar.
        if state.ui.sidebar_mode() == crate::layout::SidebarMode::Overlay {
            state.ui.hide_overlay();
        }

        let (spaces, active_space_id, current_url) = {
            let b = state.browser.borrow();
            let spaces: Vec<(u64, String)> = b.spaces().into_iter().map(|s| (s.id, s.name.clone())).collect();
            let active_id = b.space().id;
            let url =
                b.tabs().get(b.tabs().active()).and_then(|t| t.url.as_ref().map(|u| u.to_string())).unwrap_or_default();
            (spaces, active_id, url)
        };

        // Kumpulkan snapshot perintah menu sebelum jendela command bar menjadi key
        // agar responder chain jendela utama tetap tervalidasi dengan akurat.
        let collected = command_menu::collect_commands(state.mtm(), &spaces, active_space_id, state.is_private());
        *self.commands.borrow_mut() = collected;
        self.mode.set(mode);
        self.edit.borrow_mut().begin_command_bar();

        let initial_text = match mode {
            CommandBarMode::NewTab => String::new(),
            CommandBarMode::CurrentTab => current_url,
        };

        let mut views_slot = self.views.borrow_mut();
        let views = views_slot.get_or_insert_with(|| BarViews::new(state.mtm(), &state.ui.target));
        views.input_icon.setImage(Some(match mode {
            CommandBarMode::NewTab => &views.search_icon,
            CommandBarMode::CurrentTab => &views.globe_icon,
        }));
        views.input.setStringValue(&NSString::from_str(&initial_text));
        views.clear_rows();

        let card_screen = state.ui.window.convertRectToScreen(state.ui.card.frame_in_window());
        let bar_rect = compute_bar_rect(card_screen, INPUT_HEIGHT);
        views.window.setFrame_display(bar_rect, false);
        views.layout(bar_rect.size.width, bar_rect.size.height, 0.0);
        views.window.invalidateShadow();

        state.ui.card.set_scrim(true);
        if views.window.parentWindow().is_none() {
            unsafe { state.ui.window.addChildWindow_ordered(&views.window, NSWindowOrderingMode::Above) };
        }
        self.open.set(true);
        let window = views.window.clone();
        let input = views.input.clone();
        drop(views_slot);

        window.makeKeyAndOrderFront(None);
        window.makeFirstResponder(Some(&input));
        if mode == CommandBarMode::CurrentTab && !initial_text.is_empty() {
            unsafe { input.selectText(None) };
        }
        self.style_editor();
    }

    /// Menutup command bar dan mengembalikan fokus ke jendela utama.
    pub fn close(&self, state: &AppState) {
        self.close_internal(state, true);
    }

    /// Menutup command bar bila sedang terbuka (dipanggil saat pindah tab/Space).
    pub fn close_if_open(&self, state: &AppState) {
        if self.open.get() {
            self.close_internal(state, true);
        }
    }

    /// Dipanggil saat jendela command bar kehilangan status key (mis. klik di luar
    /// atau pindah ke aplikasi lain): tutup tanpa mencuri fokus dari tujuan baru.
    pub fn dismiss_on_resign_key(&self, state: &AppState) {
        if self.open.get() {
            self.close_internal(state, false);
        }
    }

    fn close_internal(&self, state: &AppState, restore_main_focus: bool) {
        if self.closing.replace(true) {
            return;
        }
        self.open.set(false);
        self.edit.borrow_mut().end();
        self.commands.borrow_mut().clear();
        state.ui.card.set_scrim(false);

        let window = {
            let views = self.views.borrow();
            views.as_ref().map(|v| {
                v.input.abortEditing();
                v.clear_rows();
                v.window.clone()
            })
        };
        if let Some(window) = window {
            if let Some(parent) = window.parentWindow() {
                parent.removeChildWindow(&window);
            }
            window.orderOut(None);
        }
        self.closing.set(false);

        if restore_main_focus {
            state.ui.window.makeKeyAndOrderFront(None);
            if let Some(view) = state.ui.shown_view() {
                state.ui.window.makeFirstResponder(Some(&view));
            }
        }
    }

    /// Memosisikan ulang command bar saat ukuran jendela utama berubah.
    pub fn reposition(&self, state: &AppState) {
        if !self.open.get() {
            return;
        }
        let (rows, selected, visible) = {
            let edit = self.edit.borrow();
            (edit.rows.clone(), edit.selected, edit.visible)
        };
        let shown_rows = if visible { rows.as_slice() } else { &[] };
        self.sync_layout_and_rows(state, shown_rows, selected);
    }

    /// Kursor teks putih di field editor di atas latar gelap command bar.
    pub fn style_editor(&self) {
        if let Some(editor) = self.editor()
            && let Ok(text_view) = editor.downcast::<NSTextView>()
        {
            text_view.setInsertionPointColor(Some(&NSColor::whiteColor()));
        }
    }

    /// Apakah `object` adalah field input milik command bar ini.
    pub fn is_input(&self, object: &AnyObject) -> bool {
        self.views
            .borrow()
            .as_ref()
            .is_some_and(|v| std::ptr::eq(Retained::as_ptr(&v.input).cast::<u8>(), (object as *const AnyObject).cast()))
    }

    /// Apakah `object` adalah jendela milik command bar ini.
    pub fn is_window(&self, object: &AnyObject) -> bool {
        self.views.borrow().as_ref().is_some_and(|v| {
            std::ptr::eq(Retained::as_ptr(&v.window).cast::<u8>(), (object as *const AnyObject).cast())
        })
    }

    fn editor(&self) -> Option<Retained<NSText>> {
        self.views.borrow().as_ref().and_then(|v| v.input.currentEditor())
    }

    fn current_text(&self) -> String {
        let views = self.views.borrow();
        let Some(v) = views.as_ref() else { return String::new() };
        match v.input.currentEditor() {
            Some(editor) => editor.string().to_string(),
            None => v.input.stringValue().to_string(),
        }
    }

    /// Isi input berubah karena pengguna mengetik, menempel, atau menghapus.
    pub fn text_did_change(&self, state: &Rc<AppState>) {
        if !self.open.get() {
            return;
        }
        let Some(editor) = self.editor() else { return };
        let text = editor.string();
        let length = text.length();
        let range = editor.selectedRange();
        let caret_at_end = range.location == length && range.length == 0;
        let composing: bool = unsafe { msg_send![&*editor, hasMarkedText] };
        let text = text.to_string();
        let mode = self.mode.get();

        let effects = {
            let commands = self.commands.borrow();
            let cmd_candidates: Vec<CommandCandidate<'_>> = commands
                .iter()
                .enumerate()
                .map(|(id, c)| CommandCandidate { id, title: &c.title, shortcut: &c.shortcut })
                .collect();
            self.edit.borrow_mut().text_changed(&text, caret_at_end, composing, |t, inline| {
                state.browser.borrow().suggest_command_bar(t, mode, &[], &cmd_candidates, inline)
            })
        };
        self.apply(state, effects);
    }

    /// Tombol khusus dari field editor (`control:textView:doCommandBySelector:`).
    pub fn command(&self, state: &Rc<AppState>, command: Sel) -> bool {
        if !self.open.get() {
            return false;
        }
        let key = if command == sel!(moveUp:) {
            Key::Up
        } else if command == sel!(moveDown:) {
            Key::Down
        } else if command == sel!(insertNewline:) || command == sel!(insertLineBreak:) {
            let cmd_held = NSApplication::sharedApplication(state.mtm())
                .currentEvent()
                .is_some_and(|ev| ev.modifierFlags().contains(NSEventModifierFlags::Command));
            if cmd_held { Key::CmdEnter } else { Key::Enter }
        } else if command == sel!(cancelOperation:) {
            Key::Escape
        } else if command == sel!(insertTab:) {
            Key::Tab
        } else if [
            sel!(deleteBackward:),
            sel!(deleteForward:),
            sel!(deleteWordBackward:),
            sel!(deleteWordForward:),
            sel!(deleteToBeginningOfLine:),
            sel!(deleteToEndOfLine:),
            sel!(deleteBackwardByDecomposingPreviousCharacter:),
        ]
        .contains(&command)
        {
            Key::Delete
        } else {
            return false;
        };
        self.handle_key(state, key)
    }

    /// Menjalankan ⌘Enter (baik dari `performKeyEquivalent:` maupun pengujian).
    pub fn cmd_enter(&self, state: &Rc<AppState>) {
        if self.open.get() {
            self.handle_key(state, Key::CmdEnter);
        }
    }

    fn handle_key(&self, state: &Rc<AppState>, key: Key) -> bool {
        let (handled, effects) = self.edit.borrow_mut().key(key);
        self.apply(state, effects);
        handled
    }

    /// Baris hasil diklik. Ditunda ke putaran run loop berikutnya agar jendela
    /// tidak ditutup di tengah event klik tombolnya sendiri.
    pub fn row_clicked(&self, state: &Rc<AppState>, index: usize) {
        let Some(row) = self.edit.borrow().rows.get(index).cloned() else { return };
        let cmd_held = NSApplication::sharedApplication(state.mtm())
            .currentEvent()
            .is_some_and(|ev| ev.modifierFlags().contains(NSEventModifierFlags::Command));
        let open_in_new_tab = self.mode.get() == CommandBarMode::NewTab || cmd_held;
        let weak = Rc::downgrade(state);
        let block = RcBlock::new(move || {
            if let Some(state) = weak.upgrade() {
                state.command_bar.activate_row(&state, &row, open_in_new_tab);
            }
        });
        // SAFETY: dari main thread ke run loop main thread.
        unsafe { NSRunLoop::mainRunLoop().performBlock(&block) };
    }

    fn apply(&self, state: &Rc<AppState>, effects: Vec<Effect>) {
        let mut render = false;
        let mut hide_list = false;
        for effect in effects {
            match effect {
                Effect::AppendInline(tail) => {
                    if let Some(editor) = self.editor() {
                        let start = editor.string().length();
                        editor.replaceCharactersInRange_withString(NSRange::new(start, 0), &NSString::from_str(&tail));
                        editor.setSelectedRange(NSRange::new(start, utf16_len(&tail)));
                    }
                }
                Effect::ReplaceText(text) => {
                    if let Some(editor) = self.editor() {
                        editor.setString(&NSString::from_str(&text));
                        editor.setSelectedRange(NSRange::new(utf16_len(&text), 0));
                    }
                }
                Effect::RestoreTyped { typed, tail } => {
                    if let Some(editor) = self.editor() {
                        editor.setString(&NSString::from_str(&format!("{typed}{tail}")));
                        editor.setSelectedRange(NSRange::new(utf16_len(&typed), utf16_len(&tail)));
                    }
                }
                Effect::Show | Effect::Select(_) => {
                    render = true;
                    hide_list = false;
                }
                Effect::Hide => {
                    render = false;
                    hide_list = true;
                }
                Effect::Activate(index) => {
                    let row = self.edit.borrow().rows.get(index).cloned();
                    if let Some(row) = row {
                        let open_in_new_tab = self.mode.get() == CommandBarMode::NewTab;
                        self.activate_row(state, &row, open_in_new_tab);
                    }
                    return;
                }
                Effect::ActivateInNewTab(index) => {
                    let row = self.edit.borrow().rows.get(index).cloned();
                    if let Some(row) = row {
                        self.activate_row(state, &row, true);
                    }
                    return;
                }
                Effect::NavigateTyped => {
                    let text = self.current_text();
                    if text.trim().is_empty() {
                        return;
                    }
                    let open_in_new_tab = self.mode.get() == CommandBarMode::NewTab;
                    self.close(state);
                    state.navigate_command_bar_text(&text, open_in_new_tab);
                    return;
                }
                Effect::NavigateTypedInNewTab => {
                    let text = self.current_text();
                    if text.trim().is_empty() {
                        return;
                    }
                    self.close(state);
                    state.navigate_command_bar_text(&text, true);
                    return;
                }
                Effect::Revert => {
                    self.close(state);
                    return;
                }
            }
        }
        if hide_list {
            self.sync_layout_and_rows(state, &[], 0);
        } else if render {
            let (rows, selected) = {
                let edit = self.edit.borrow();
                (edit.rows.clone(), edit.selected)
            };
            self.sync_layout_and_rows(state, &rows, selected);
        }
    }

    fn activate_row(&self, state: &Rc<AppState>, row: &Suggestion, open_in_new_tab: bool) {
        if let SuggestionKind::Command(cmd_id) = row.kind {
            self.execute_command(state, cmd_id);
            return;
        }
        self.close(state);
        state.activate_command_bar_suggestion(row, open_in_new_tab);
    }

    fn execute_command(&self, state: &Rc<AppState>, cmd_id: usize) {
        let action = self.commands.borrow().get(cmd_id).map(|c| c.kind.clone());
        self.close(state);
        let Some(action) = action else { return };
        match action {
            CommandAction::MenuItem(item) => {
                command_menu::execute_menu_item(state.mtm(), &item);
            }
            CommandAction::SwitchSpace(id) => {
                state.switch_space_by_id(id);
            }
            CommandAction::NewSpace => {
                state.prompt_new_space();
            }
            CommandAction::RenameSpace => {
                state.prompt_rename_space(None);
            }
            CommandAction::DeleteSpace => {
                state.prompt_delete_space(None);
            }
            CommandAction::ToggleSidebar => {
                state.toggle_sidebar();
            }
        }
    }

    fn sync_layout_and_rows(&self, state: &AppState, rows: &[Suggestion], selected: usize) {
        let (entries, list_height, total_height) = compute_list_layout(rows);
        let card_screen = state.ui.window.convertRectToScreen(state.ui.card.frame_in_window());
        let bar_rect = compute_bar_rect(card_screen, total_height);

        let views = self.views.borrow();
        let Some(views) = views.as_ref() else { return };
        views.window.setFrame_display(bar_rect, true);
        views.layout(bar_rect.size.width, bar_rect.size.height, list_height);
        if rows.is_empty() {
            views.clear_rows();
        } else {
            views.render_rows(rows, &entries, selected, bar_rect.size.width, list_height, &state.ui.target);
        }
        views.window.invalidateShadow();
    }

    // ---- Pengait uji debug ----

    #[cfg(debug_assertions)]
    pub fn mode(&self) -> CommandBarMode {
        self.mode.get()
    }

    #[cfg(debug_assertions)]
    pub fn rows(&self) -> (Vec<Suggestion>, usize) {
        let edit = self.edit.borrow();
        if edit.visible { (edit.rows.clone(), edit.selected) } else { (Vec::new(), 0) }
    }

    #[cfg(debug_assertions)]
    pub fn frame(&self) -> Option<NSRect> {
        if !self.open.get() {
            return None;
        }
        self.views.borrow().as_ref().map(|v| v.window.frame())
    }

    #[cfg(debug_assertions)]
    pub fn input_editor(&self) -> Option<Retained<NSText>> {
        self.open.get().then(|| self.editor()).flatten()
    }

    #[cfg(debug_assertions)]
    pub fn input_state(&self) -> (String, [usize; 2], bool) {
        let views = self.views.borrow();
        let Some(v) = views.as_ref() else {
            return (String::new(), [0, 0], false);
        };
        if !self.open.get() {
            return (String::new(), [0, 0], false);
        }
        match v.input.currentEditor() {
            Some(editor) => {
                let range = editor.selectedRange();
                (editor.string().to_string(), [range.location, range.length], true)
            }
            None => (v.input.stringValue().to_string(), [0, 0], false),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use browser_core::tabs::TabId;
    use url::Url;

    fn make_row(section: SuggestionSection, kind: SuggestionKind, title: &str) -> Suggestion {
        Suggestion {
            section,
            kind,
            title: title.to_string(),
            detail: String::new(),
            url: Url::parse("https://example.com/").ok(),
            fill: title.to_string(),
        }
    }

    #[test]
    fn compute_width_respects_bounds_and_card_margin() {
        assert_eq!(compute_width(1200.0), 560.0);
        assert_eq!(compute_width(600.0), 560.0);
        assert_eq!(compute_width(500.0), 460.0);
        assert_eq!(compute_width(320.0), 280.0);
        assert_eq!(compute_width(200.0), 280.0);
    }

    #[test]
    fn compute_bar_rect_centers_horizontally_and_keeps_top_edge_stable() {
        let card = NSRect::new(NSPoint::new(260.0, 100.0), NSSize::new(1000.0, 760.0));
        let empty = compute_bar_rect(card, INPUT_HEIGHT);
        assert_eq!(empty.size.width, 560.0);
        assert_eq!(empty.size.height, 50.0);
        assert_eq!(empty.origin.x, 480.0); // 260 + (1000 - 560)/2
        let empty_top = empty.origin.y + empty.size.height;
        assert_eq!(empty_top, 100.0 + 760.0 - TOP_OFFSET);

        // Saat daftar hasil berkembang ke bawah, tepi atas kotak input tetap diam.
        let expanded = compute_bar_rect(card, 320.0);
        assert_eq!(expanded.origin.x, empty.origin.x);
        assert_eq!(expanded.size.width, empty.size.width);
        assert_eq!(expanded.origin.y + expanded.size.height, empty_top);
        assert_eq!(expanded.origin.y, empty_top - 320.0);
    }

    #[test]
    fn compute_bar_rect_clamps_top_offset_on_very_short_card() {
        let short_card = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(400.0, 90.0));
        let rect = compute_bar_rect(short_card, INPUT_HEIGHT);
        assert_eq!(rect.size.width, 360.0);
        assert_eq!(rect.origin.x, 20.0);
        // (90 - 50) / 2 = 20 < 70, jadi top = 90 - 20 = 70, y = 20.
        assert_eq!(rect.origin.y, 20.0);
    }

    #[test]
    fn compute_list_layout_empty_is_input_height_only() {
        let (entries, list_h, total_h) = compute_list_layout(&[]);
        assert!(entries.is_empty());
        assert_eq!(list_h, 0.0);
        assert_eq!(total_h, INPUT_HEIGHT);
    }

    #[test]
    fn compute_list_layout_inserts_section_headers_only_on_changes() {
        let rows = vec![
            make_row(SuggestionSection::Default, SuggestionKind::Url, "Open rust-lang.org"),
            make_row(SuggestionSection::OpenTabs, SuggestionKind::SwitchTab(TabId(1)), "Tab 1"),
            make_row(SuggestionSection::OpenTabs, SuggestionKind::SwitchTab(TabId(2)), "Tab 2"),
            make_row(SuggestionSection::History, SuggestionKind::History, "Hist 1"),
            make_row(SuggestionSection::Archived, SuggestionKind::Archived, "Arch 1"),
            make_row(SuggestionSection::Commands, SuggestionKind::Command(0), "Toggle Sidebar"),
            make_row(SuggestionSection::Search, SuggestionKind::Search, "Search “rust”"),
        ];
        let (entries, list_h, total_h) = compute_list_layout(&rows);
        // 5 header (Open Tabs, History, Archived, Commands, Search) + 7 baris = 12 entri.
        assert_eq!(entries.len(), 12);
        assert!(matches!(entries[0], ListEntry::Row { index: 0, .. }));
        assert!(matches!(entries[1], ListEntry::Header { title: "Open Tabs", .. }));
        assert!(matches!(entries[2], ListEntry::Row { index: 1, .. }));
        assert!(matches!(entries[3], ListEntry::Row { index: 2, .. }));
        assert!(matches!(entries[4], ListEntry::Header { title: "History", .. }));
        assert!(matches!(entries[5], ListEntry::Row { index: 3, .. }));
        assert!(matches!(entries[6], ListEntry::Header { title: "Archived", .. }));
        assert!(matches!(entries[7], ListEntry::Row { index: 4, .. }));
        assert!(matches!(entries[8], ListEntry::Header { title: "Commands", .. }));
        assert!(matches!(entries[9], ListEntry::Row { index: 5, .. }));
        assert!(matches!(entries[10], ListEntry::Header { title: "Search", .. }));
        assert!(matches!(entries[11], ListEntry::Row { index: 6, .. }));

        let expected_list_h = LIST_PADDING_TOP + 5.0 * SECTION_HEADER_HEIGHT + 7.0 * ROW_HEIGHT + LIST_PADDING_BOTTOM;
        assert_eq!(list_h, expected_list_h);
        assert_eq!(total_h, INPUT_HEIGHT + DIVIDER_HEIGHT + expected_list_h);
    }

    #[test]
    fn utf16_len_handles_ascii_and_surrogate_pairs() {
        assert_eq!(utf16_len("abc"), 3);
        assert_eq!(utf16_len("⌘T"), 2);
        assert_eq!(utf16_len("😀"), 2);
    }
}
