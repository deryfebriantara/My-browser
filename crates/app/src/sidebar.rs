//! Sidebar: baris atas (navigasi dan Tanya Claude), kolom alamat, lalu daftar
//! tab yang bisa digulir. Selalu memakai tampilan gelap karena berada di atas
//! gradasi tema.

use crate::actions::ActionTarget;
use crate::backdrop::Backdrop;
use crate::favicons::Favicons;
use crate::icons::{self, IconButton};
use crate::layout::CARD_RADIUS;
use crate::layout::{Frame, SidebarMode, TILE_GAP, TILE_HEIGHT, insertion_index, tile_columns};
use crate::paint::{DropPhase, PaintView};
use crate::sidebar_row::{ROW_HEIGHT, RowStyle, SpaceContext, TabRowView};
use crate::state::AppState;
use browser_core::sidebar::{RowInfo, SidebarModel};
use browser_core::spaces_file::SpaceMeta;
use browser_core::tabs::TabKind;
use browser_core::theme::{self, SECONDARY_ALPHA, Theme};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{AllocAnyThread, MainThreadMarker, MainThreadOnly, Message, sel};
use objc2_app_kit::{
    NSAccessibility, NSAppearance, NSAppearanceCustomization, NSAppearanceNameDarkAqua, NSAutoresizingMaskOptions,
    NSButton, NSColor, NSControlStateValueOff, NSControlStateValueOn, NSFocusRingType, NSFont, NSImage, NSImageView,
    NSLineBreakMode, NSMenu, NSMenuItem, NSScrollView, NSStringDrawing, NSTextField, NSTextView,
    NSVisualEffectBlendingMode, NSVisualEffectMaterial, NSVisualEffectState, NSVisualEffectView,
};
use objc2_foundation::{NSAttributedString, NSDictionary, NSNumber, NSPoint, NSRect, NSSize, NSString};
use objc2_quartz_core::kCACornerCurveContinuous;
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

const PAD: f64 = 8.0;
const BUTTON: f64 = 24.0;
const ADDRESS_HEIGHT: f64 = 32.0;
const HEADER_HEIGHT: f64 = 24.0;
const FOOTER_HEIGHT: f64 = 64.0;
const SPACE_PILL_HEIGHT: f64 = 26.0;
const SPACE_GAP: f64 = 4.0;
const SPACE_COLLAPSED_W: f64 = 26.0;
const SPACE_PLUS_W: f64 = 24.0;

/// Satu pill Space yang sedang tampil di footer (untuk pengujian & layout).
#[cfg_attr(not(debug_assertions), allow(dead_code))]
pub struct ShownSpace {
    pub id: u64,
    pub collapsed: bool,
    pub view: Retained<IconButton>,
}

/// Area sidebar yang menerima lepasan tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DropRegion {
    List,
    Favorites,
}

/// Satu baris yang sedang tampil (untuk pengujian).
pub struct ShownRow {
    pub info: RowInfo,
    pub view: Retained<TabRowView>,
    #[cfg_attr(not(debug_assertions), allow(dead_code))]
    pub favicon: bool,
}

pub struct Sidebar {
    pub view: Retained<PaintView>,
    pub back: Retained<IconButton>,
    pub forward: Retained<IconButton>,
    pub reload: Retained<IconButton>,
    claude: Retained<IconButton>,
    /// Menempelkan sidebar atau mengaktifkan sembunyi otomatis (⌘S).
    toggle: Retained<IconButton>,
    /// Field alamat yang bisa diedit. Berada di `editor_box` (bar lebar di
    /// atas halaman), yang hanya tampil selama mengetik.
    pub address: Retained<NSTextField>,
    address_box: Retained<PaintView>,
    /// Ikon kontekstual di kiri tampilan alamat (kunci HTTPS, bola dunia, atau cari).
    address_icon: Retained<NSImageView>,
    /// Tampilan alamat satu baris di sidebar; diklik membuka bar lebar.
    address_display: Retained<NSButton>,
    /// Tombol salin tautan cepat di ujung kanan pill alamat (muncul saat hover).
    copy_link: Retained<IconButton>,
    has_url: Rc<Cell<bool>>,
    editor_box: Retained<PaintView>,
    scroll: Retained<NSScrollView>,
    doc: Retained<PaintView>,
    footer_divider: Retained<PaintView>,
    spaces_box: Retained<PaintView>,
    new_space_btn: Retained<IconButton>,
    space_pills: RefCell<Vec<ShownSpace>>,
    last_spaces: RefCell<(Vec<SpaceMeta>, usize)>,
    target: Retained<ActionTarget>,
    blocker_btn: Retained<IconButton>,
    history_btn: Retained<IconButton>,
    passwords_btn: Retained<IconButton>,
    reload_icon: Retained<NSImage>,
    stop_icon: Retained<NSImage>,
    search_icon: Retained<NSImage>,
    lock_icon: Retained<NSImage>,
    globe_icon: Retained<NSImage>,
    plus_icon: Retained<NSImage>,
    shield_on_icon: Retained<NSImage>,
    shield_off_icon: Retained<NSImage>,
    rows: RefCell<Vec<ShownRow>>,
    /// Jarak pusat tombol jendela (merah/kuning/hijau) dari tepi atas.
    top_center: Cell<f64>,
    frame: Cell<Frame>,
    /// Grid ubin favorit (tidak ikut bergulir).
    favs: Retained<PaintView>,
    favs_height: Cell<f64>,
    /// Kolom dan lebar ubin favorit dari render terakhir.
    grid: Cell<(usize, f64)>,
    fav_count: Cell<usize>,
    /// Ada tab yang sedang diseret (grid favorit kosong menampilkan zona lepas).
    dragging: Cell<bool>,
    drop_zone: Retained<PaintView>,
    drop_line: Retained<PaintView>,
    /// Posisi y label TODAY dan baris Today pertama di daftar.
    today_top: Cell<f64>,
    today_rows_top: Cell<f64>,
    /// Penanda "Claude can interact" di bawah baris atas.
    interact: Retained<PaintView>,
    interact_off: Retained<NSButton>,
    /// Latar gradasi sidebar saat melayang (overlay); tersembunyi saat menempel.
    overlay_bg: Retained<Backdrop>,
}

fn header(mtm: MainThreadMarker, text: &str, width: f64, y: f64) -> Retained<NSTextField> {
    let field = NSTextField::labelWithString(&NSString::new(), mtm);
    let font = NSFont::systemFontOfSize_weight(10.5, unsafe { objc2_app_kit::NSFontWeightSemibold });
    let color = NSColor::colorWithWhite_alpha(1.0, SECONDARY_ALPHA);
    let kern = NSNumber::new_f64(0.8);
    // SAFETY: pasangan kunci dan objek atribut Core Text / AppKit valid.
    let attrs = unsafe {
        NSDictionary::<NSString, AnyObject>::from_slices(
            &[
                objc2_app_kit::NSFontAttributeName,
                objc2_app_kit::NSForegroundColorAttributeName,
                objc2_app_kit::NSKernAttributeName,
            ],
            &[&*font as &AnyObject, &*color as &AnyObject, &*kern as &AnyObject],
        )
    };
    let label = unsafe {
        NSAttributedString::initWithString_attributes(
            NSAttributedString::alloc(),
            &NSString::from_str(text),
            Some(&attrs),
        )
    };
    field.setAttributedStringValue(&label);
    field.setFrame(NSRect::new(NSPoint::new(PAD + 6.0, y + 6.0), NSSize::new(width - 2.0 * PAD, 14.0)));
    field
}

/// Tampilan alamat ringkas di pill sidebar: menghilangkan awalan `https://`
/// dan garis miring tunggal di ujung agar cepat dibaca (saat diklik tetap URL penuh).
fn compact_address(url: &str) -> String {
    if url.is_empty() {
        return "Search or enter address".to_string();
    }
    let stripped = url.strip_prefix("https://").unwrap_or(url);
    match stripped.strip_suffix('/') {
        Some(host_only) if !host_only.contains('/') => host_only.to_string(),
        _ => stripped.to_string(),
    }
}

/// Favicon host baris (true), atau monogram / ikon globe (false).
fn row_icon(row: &RowInfo, favicons: &Favicons, size: f64) -> (Retained<NSImage>, bool) {
    if let Some(image) = row.host.as_deref().and_then(|h| favicons.image(h)) {
        return (image, true);
    }
    let icon = match row.host.as_deref() {
        Some(host) => Favicons::monogram_image(host, size),
        None => icons::symbol("globe", "Page", 13.5, unsafe { objc2_app_kit::NSFontWeightMedium }),
    };
    (icon, false)
}

impl Sidebar {
    pub fn build(mtm: MainThreadMarker, target: &ActionTarget, theme: &'static Theme) -> Sidebar {
        let view = PaintView::container(mtm, true, false);
        let overlay_bg = Backdrop::overlay(mtm, theme);
        overlay_bg.setAutoresizingMask(
            objc2_app_kit::NSAutoresizingMaskOptions::ViewWidthSizable
                | objc2_app_kit::NSAutoresizingMaskOptions::ViewHeightSizable,
        );
        overlay_bg.setHidden(true);
        view.addSubview(&overlay_bg);
        view.setWantsLayer(true);
        view.setAppearance(NSAppearance::appearanceNamed(unsafe { NSAppearanceNameDarkAqua }).as_deref());

        let medium = unsafe { objc2_app_kit::NSFontWeightMedium };
        let semibold = unsafe { objc2_app_kit::NSFontWeightSemibold };
        let reload_icon = icons::symbol("arrow.clockwise", "Reload", 12.5, medium);
        let stop_icon = icons::symbol("xmark", "Stop", 12.0, semibold);
        let search_icon = icons::symbol("magnifyingglass", "Search", 12.0, medium);
        let lock_icon = icons::symbol("lock.fill", "Secure connection", 11.0, medium);
        let globe_icon = icons::symbol("globe", "Address", 12.0, medium);
        let plus_icon = icons::symbol("plus", "New Tab", 11.5, semibold);
        let shield_on_icon =
            icons::symbol_fallback("shield.lefthalf.filled", "shield", "Ad Blocker Active", 12.5, medium);
        let shield_off_icon = icons::symbol_fallback("shield.slash", "shield", "Ad Blocker Disabled", 12.5, medium);

        let back =
            IconButton::toolbar(mtm, &icons::symbol("chevron.backward", "Back", 12.5, semibold), target, sel!(goBack:));
        back.setToolTip(Some(&NSString::from_str("Back (⌘[)")));
        let forward = IconButton::toolbar(
            mtm,
            &icons::symbol("chevron.forward", "Forward", 12.5, semibold),
            target,
            sel!(goForward:),
        );
        forward.setToolTip(Some(&NSString::from_str("Forward (⌘])")));
        let reload = IconButton::toolbar(mtm, &reload_icon, target, sel!(reloadOrStop:));
        reload.setToolTip(Some(&NSString::from_str("Reload (⌘R)")));
        let claude =
            IconButton::toolbar(mtm, &icons::symbol("sparkles", "Ask Claude", 13.5, medium), target, sel!(toggleChat:));
        claude.setContentTintColor(Some(&NSColor::colorWithSRGBRed_green_blue_alpha(1.0, 0.83, 0.54, 1.0)));
        claude.setToolTip(Some(&NSString::from_str("Ask Claude (⌘J)")));
        let toggle = IconButton::toolbar(
            mtm,
            &icons::symbol_fallback("sidebar.leading", "sidebar.left", "Toggle Sidebar", 13.5, medium),
            target,
            sel!(toggleSidebar:),
        );
        toggle.setToolTip(Some(&NSString::from_str("Hide Sidebar (⌘S)")));
        for button in [&back, &forward, &reload, &claude, &toggle] {
            view.addSubview(button);
        }

        let address_box = PaintView::pill(
            mtm,
            &NSColor::colorWithWhite_alpha(1.0, 0.13),
            &NSColor::colorWithWhite_alpha(1.0, 0.12),
            9.0,
        );
        let copy_link =
            IconButton::toolbar(mtm, &icons::symbol("link", "Copy Link", 11.5, medium), target, sel!(copyActiveLink:));
        copy_link.setToolTip(Some(&NSString::from_str("Copy Link")));
        copy_link.setHidden(true);
        let has_url = Rc::new(Cell::new(false));
        let box_for_hover = address_box.clone();
        let copy_for_hover = copy_link.clone();
        let has_url_hover = has_url.clone();
        address_box.set_hover_handler(Rc::new(move |inside| {
            box_for_hover.set_fill(&NSColor::colorWithWhite_alpha(1.0, if inside { 0.19 } else { 0.13 }));
            copy_for_hover.setHidden(!(inside && has_url_hover.get()));
        }));
        let address = NSTextField::new(mtm);
        address.setBezeled(false);
        address.setDrawsBackground(false);
        address.setFocusRingType(NSFocusRingType::None);
        address.setFont(Some(&NSFont::systemFontOfSize(14.0)));
        address.setTextColor(Some(&NSColor::whiteColor()));
        address.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
        address.setUsesSingleLineMode(true);
        let placeholder = NSString::from_str("Search or enter address");
        // SAFETY: kunci atribut warna dengan nilai NSColor.
        let attrs = unsafe {
            NSDictionary::<NSString, AnyObject>::from_slices(
                &[objc2_app_kit::NSForegroundColorAttributeName],
                &[&*NSColor::colorWithWhite_alpha(1.0, 0.58) as &AnyObject],
            )
        };
        let placeholder = unsafe {
            NSAttributedString::initWithString_attributes(NSAttributedString::alloc(), &placeholder, Some(&attrs))
        };
        address.setPlaceholderAttributedString(Some(&placeholder));
        unsafe {
            address.setTarget(Some(target as &AnyObject));
            address.setAction(Some(sel!(addressEntered:)));
            address.setDelegate(Some(ProtocolObject::from_ref(target)));
        }
        let editor_box =
            PaintView::raised(mtm, &NSColor::colorWithSRGBRed_green_blue_alpha(0.09, 0.09, 0.12, 0.78), 11.0);
        editor_box.setAppearance(NSAppearance::appearanceNamed(unsafe { NSAppearanceNameDarkAqua }).as_deref());
        let editor_glass = NSVisualEffectView::initWithFrame(NSVisualEffectView::alloc(mtm), NSRect::ZERO);
        editor_glass.setMaterial(NSVisualEffectMaterial::HUDWindow);
        editor_glass.setBlendingMode(NSVisualEffectBlendingMode::WithinWindow);
        editor_glass.setState(NSVisualEffectState::Active);
        editor_glass.setWantsLayer(true);
        if let Some(layer) = editor_glass.layer() {
            layer.setCornerRadius(11.0);
            // SAFETY: konstanta statis Core Animation.
            layer.setCornerCurve(unsafe { kCACornerCurveContinuous });
            layer.setMasksToBounds(true);
        }
        editor_glass.setAutoresizingMask(
            NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable,
        );
        editor_box.addSubview(&editor_glass);
        let editor_icon =
            NSImageView::imageViewWithImage(&icons::symbol("magnifyingglass", "Search", 13.0, medium), mtm);
        editor_icon.setContentTintColor(Some(&NSColor::colorWithWhite_alpha(1.0, 0.58)));
        editor_icon.setFrame(NSRect::new(NSPoint::new(13.0, 11.0), NSSize::new(16.0, 16.0)));
        editor_box.addSubview(&editor_icon);
        editor_box.addSubview(&address);
        editor_box.setHidden(true);

        let address_icon = NSImageView::imageViewWithImage(&search_icon, mtm);
        address_icon.setContentTintColor(Some(&NSColor::colorWithWhite_alpha(1.0, 0.62)));
        address_box.addSubview(&address_icon);

        let address_display = unsafe {
            NSButton::buttonWithTitle_target_action(
                &NSString::from_str("Search or enter address"),
                Some(target as &AnyObject),
                Some(sel!(focusAddress:)),
                mtm,
            )
        };
        address_display.setBordered(false);
        address_display.setAlignment(objc2_app_kit::NSTextAlignment::Left);
        address_display.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
        address_display.setFont(Some(&NSFont::systemFontOfSize(13.0)));
        address_display.setAlphaValue(0.85);
        address_display.setToolTip(Some(&NSString::from_str("Search or enter address (⌘L)")));
        address_box.addSubview(&address_display);
        address_box.addSubview(&copy_link);
        view.addSubview(&address_box);

        let interact = PaintView::fill(mtm, &NSColor::colorWithSRGBRed_green_blue_alpha(1.0, 0.58, 0.0, 0.32), 8.0);
        let interact_label = NSTextField::labelWithString(&NSString::from_str("Claude can interact"), mtm);
        interact_label.setFont(Some(&NSFont::systemFontOfSize(12.0)));
        interact_label.setTextColor(Some(&NSColor::whiteColor()));
        interact_label.setFrame(NSRect::new(NSPoint::new(10.0, 5.0), NSSize::new(130.0, 16.0)));
        interact.addSubview(&interact_label);
        let interact_off = unsafe {
            NSButton::buttonWithTitle_target_action(
                &NSString::from_str("Turn Off"),
                Some(target as &AnyObject),
                Some(sel!(toggleClaudeInteract:)),
                mtm,
            )
        };
        interact_off.setBordered(false);
        interact_off.setFont(Some(&NSFont::boldSystemFontOfSize(12.0)));
        interact.addSubview(&interact_off);
        interact.setHidden(true);
        view.addSubview(&interact);

        let favs = PaintView::container(mtm, true, false);
        view.addSubview(&favs);

        let scroll = NSScrollView::initWithFrame(NSScrollView::alloc(mtm), NSRect::ZERO);
        scroll.setHasVerticalScroller(true);
        scroll.setHasHorizontalScroller(false);
        scroll.setAutohidesScrollers(true);
        scroll.setDrawsBackground(false);
        let doc = PaintView::container(mtm, true, false);
        scroll.setDocumentView(Some(&doc));
        view.addSubview(&scroll);

        // Footer sidebar: baris aksi cepat (Blocker, History, Passwords) di atas
        // pemilih Space di bagian paling bawah.
        let footer_divider = PaintView::fill(mtm, &NSColor::colorWithWhite_alpha(1.0, 0.12), 0.0);
        view.addSubview(&footer_divider);

        let spaces_box = PaintView::container(mtm, true, false);
        view.addSubview(&spaces_box);

        let new_space_btn =
            IconButton::toolbar(mtm, &icons::symbol("plus", "New Space", 11.5, semibold), target, sel!(newSpace:));
        new_space_btn.setToolTip(Some(&NSString::from_str("New Space…")));
        new_space_btn.setAccessibilityLabel(Some(&NSString::from_str("New Space")));

        let blocker_btn = IconButton::toolbar(mtm, &shield_on_icon, target, sel!(toggleBlocker:));
        blocker_btn.setToolTip(Some(&NSString::from_str("Blocker Active (Click to Toggle)")));
        let history_btn = IconButton::toolbar(
            mtm,
            &icons::symbol_fallback("clock.arrow.circlepath", "clock", "History", 12.5, medium),
            target,
            sel!(showHistory:),
        );
        history_btn.setToolTip(Some(&NSString::from_str("History (⌘Y)")));
        let passwords_btn = IconButton::toolbar(
            mtm,
            &icons::symbol("key.fill", "Passwords", 12.0, medium),
            target,
            sel!(openPasswordManager:),
        );
        passwords_btn.setToolTip(Some(&NSString::from_str("Manage Passwords (⌥⌘P)")));
        for button in [&blocker_btn, &history_btn, &passwords_btn] {
            view.addSubview(button);
        }

        Sidebar {
            view,
            back,
            forward,
            reload,
            claude,
            toggle,
            address,
            address_box,
            address_icon,
            address_display,
            copy_link,
            has_url,
            editor_box,
            scroll,
            doc,
            footer_divider,
            spaces_box,
            new_space_btn,
            space_pills: RefCell::default(),
            last_spaces: RefCell::default(),
            target: target.retain(),
            blocker_btn,
            history_btn,
            passwords_btn,
            reload_icon,
            stop_icon,
            search_icon,
            lock_icon,
            globe_icon,
            plus_icon,
            shield_on_icon,
            shield_off_icon,
            rows: RefCell::default(),
            top_center: Cell::new(14.0),
            frame: Cell::new(Frame { x: 0.0, y: 0.0, w: 0.0, h: 0.0 }),
            favs,
            favs_height: Cell::new(0.0),
            interact,
            interact_off,
            overlay_bg,
            grid: Cell::new((1, 0.0)),
            fav_count: Cell::new(0),
            dragging: Cell::new(false),
            drop_zone: PaintView::outline(mtm, &NSColor::colorWithWhite_alpha(1.0, 0.35), 1.5, 10.0),
            drop_line: PaintView::fill(mtm, &NSColor::whiteColor(), 1.0),
            today_top: Cell::new(0.0),
            today_rows_top: Cell::new(0.0),
        }
    }

    /// `f` dalam koordinat induk; `top_center` adalah jarak pusat tombol
    /// jendela dari tepi atas sidebar.
    pub fn set_frame(&self, f: Frame, top_center: f64) {
        self.top_center.set(top_center);
        self.frame.set(f);
        self.view.setFrame(NSRect::new(NSPoint::new(f.x, f.y), NSSize::new(f.w, f.h)));
        self.layout_inner();
    }

    /// Menata isi sidebar dari atas ke bawah: baris atas, penanda interaksi
    /// Claude, kolom alamat, grid favorit, lalu daftar yang bisa digulir.
    fn layout_inner(&self) {
        let f = self.frame.get();
        let w = f.w;
        let row_y = (self.top_center.get() - BUTTON / 2.0).max(0.0);
        // Lima tombol rata kanan, berjarak 26 pt: muat di sebelah tombol
        // jendela pada lebar sidebar paling kecil (200 pt).
        let buttons = [&self.claude, &self.reload, &self.forward, &self.back, &self.toggle];
        for (i, button) in buttons.into_iter().enumerate() {
            let x = w - PAD - BUTTON - i as f64 * (BUTTON + 2.0);
            button.setFrame(NSRect::new(NSPoint::new(x, row_y), NSSize::new(BUTTON, BUTTON)));
        }
        let mut address_y = row_y + BUTTON + 8.0;
        if !self.interact.isHidden() {
            self.interact.setFrame(NSRect::new(NSPoint::new(PAD, address_y - 2.0), NSSize::new(w - 2.0 * PAD, 26.0)));
            self.interact_off.setFrame(NSRect::new(NSPoint::new(w - 2.0 * PAD - 72.0, 3.0), NSSize::new(64.0, 20.0)));
            address_y += 30.0;
        }
        let box_w = (w - 2.0 * PAD).max(0.0);
        self.address_box.setFrame(NSRect::new(NSPoint::new(PAD, address_y), NSSize::new(box_w, ADDRESS_HEIGHT)));
        self.address_icon.setFrame(NSRect::new(NSPoint::new(10.0, 8.0), NSSize::new(16.0, 16.0)));
        self.copy_link.setFrame(NSRect::new(NSPoint::new((box_w - 26.0).max(0.0), 4.0), NSSize::new(22.0, 24.0)));
        self.address_display.setFrame(NSRect::new(NSPoint::new(30.0, 5.0), NSSize::new((box_w - 58.0).max(0.0), 22.0)));
        let mut list_y = address_y + ADDRESS_HEIGHT + 8.0;
        let favs_height = self.favs_height.get();
        self.favs.setFrame(NSRect::new(NSPoint::new(0.0, list_y), NSSize::new(w, favs_height)));
        if favs_height > 0.0 {
            list_y += favs_height + 8.0;
        }
        let footer_y = (f.h - FOOTER_HEIGHT).max(list_y);
        self.scroll
            .setFrame(NSRect::new(NSPoint::new(0.0, list_y), NSSize::new(w, (footer_y - list_y - 4.0).max(0.0))));
        self.footer_divider
            .setFrame(NSRect::new(NSPoint::new(PAD + 4.0, footer_y), NSSize::new((w - 2.0 * PAD - 8.0).max(0.0), 1.0)));
        let util_row_y = footer_y + 4.0;
        let footer_buttons = [&self.passwords_btn, &self.history_btn, &self.blocker_btn];
        for (i, button) in footer_buttons.into_iter().enumerate() {
            let x = w - PAD - BUTTON - i as f64 * (BUTTON + 2.0);
            button.setFrame(NSRect::new(NSPoint::new(x, util_row_y), NSSize::new(BUTTON, BUTTON)));
        }
        let spaces_y = footer_y + 32.0;
        self.spaces_box.setFrame(NSRect::new(
            NSPoint::new(PAD, spaces_y),
            NSSize::new((w - 2.0 * PAD).max(0.0), SPACE_PILL_HEIGHT),
        ));
        self.relayout_spaces();
    }

    pub fn update_nav(&self, can_back: bool, can_forward: bool, loading: bool, url: &str) {
        self.back.set_active_enabled(can_back);
        self.forward.set_active_enabled(can_forward);
        self.reload.setImage(Some(if loading { &self.stop_icon } else { &self.reload_icon }));
        self.reload.setToolTip(Some(&NSString::from_str(if loading { "Stop Loading (Esc)" } else { "Reload (⌘R)" })));
        let has_url = !url.is_empty();
        self.has_url.set(has_url);
        if !has_url {
            self.copy_link.setHidden(true);
        }
        let (icon, icon_alpha) = if !has_url {
            (&self.search_icon, 0.58)
        } else if url.starts_with("https://") {
            (&self.lock_icon, 0.72)
        } else {
            (&self.globe_icon, 0.72)
        };
        self.address_icon.setImage(Some(icon));
        self.address_icon.setContentTintColor(Some(&NSColor::colorWithWhite_alpha(1.0, icon_alpha)));
        let shown = compact_address(url);
        self.address_display.setTitle(&NSString::from_str(&shown));
        self.address_display.setAlphaValue(if !has_url { 0.62 } else { 0.90 });
        if !self.is_editing() {
            self.address.setStringValue(&NSString::from_str(url));
        }
    }

    /// Menandai tombol Ask Claude saat panel percakapan terbuka.
    pub fn set_claude_active(&self, on: bool) {
        let tint = NSColor::colorWithSRGBRed_green_blue_alpha(1.0, 0.82, 0.54, 0.24);
        self.claude.set_toggled(on, Some(&tint));
    }

    /// Memperbarui ikon perisai pemblokir di footer: `None` untuk tab kosong,
    /// `Some(true)` bila dimatikan untuk situs ini, `Some(false)` bila aktif.
    pub fn update_blocker(&self, excepted: Option<bool>) {
        match excepted {
            None => {
                self.blocker_btn.setImage(Some(&self.shield_on_icon));
                self.blocker_btn.setContentTintColor(Some(&NSColor::colorWithWhite_alpha(1.0, 0.85)));
                self.blocker_btn.setToolTip(Some(&NSString::from_str("Ad Blocker")));
                self.blocker_btn.set_active_enabled(false);
            }
            Some(true) => {
                self.blocker_btn.setImage(Some(&self.shield_off_icon));
                self.blocker_btn
                    .setContentTintColor(Some(&NSColor::colorWithSRGBRed_green_blue_alpha(1.0, 0.76, 0.42, 0.95)));
                self.blocker_btn
                    .setToolTip(Some(&NSString::from_str("Blocker Disabled for This Site (Click to Enable)")));
                self.blocker_btn.set_active_enabled(true);
            }
            Some(false) => {
                self.blocker_btn.setImage(Some(&self.shield_on_icon));
                self.blocker_btn
                    .setContentTintColor(Some(&NSColor::colorWithSRGBRed_green_blue_alpha(0.68, 0.95, 0.82, 0.92)));
                self.blocker_btn
                    .setToolTip(Some(&NSString::from_str("Blocker Active (Click to Disable for This Site)")));
                self.blocker_btn.set_active_enabled(true);
            }
        }
    }

    /// Mengganti latar overlay sesuai tema Space aktif.
    pub fn set_theme(&self, theme: &'static Theme, animate: bool) {
        self.overlay_bg.set_theme(theme, animate);
    }

    /// Menggambar ulang pemilih Space di bagian bawah sidebar.
    pub fn render_spaces(&self, spaces: &[SpaceMeta], active_index: usize) {
        *self.last_spaces.borrow_mut() = (spaces.to_vec(), active_index);
        self.relayout_spaces();
    }

    /// Menata pill Space sesuai lebar sidebar saat ini; jika tidak muat, Space
    /// non-aktif diciutkan menjadi titik warna dengan tooltip nama.
    fn relayout_spaces(&self) {
        let (spaces, active_index) = {
            let saved = self.last_spaces.borrow();
            (saved.0.clone(), saved.1)
        };
        let mtm = MainThreadMarker::from(&*self.view);
        for old in self.spaces_box.subviews().iter() {
            old.removeFromSuperview();
        }
        let box_w = self.spaces_box.bounds().size.width;
        if spaces.is_empty() || box_w <= 0.0 {
            self.space_pills.borrow_mut().clear();
            self.new_space_btn
                .setFrame(NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(SPACE_PLUS_W, SPACE_PILL_HEIGHT)));
            self.spaces_box.addSubview(&self.new_space_btn);
            return;
        }

        let n = spaces.len();
        let active_idx = active_index.min(n - 1);
        let medium = unsafe { objc2_app_kit::NSFontWeightMedium };
        let regular = unsafe { objc2_app_kit::NSFontWeightRegular };
        let pills_avail = (box_w - SPACE_PLUS_W - SPACE_GAP).max(0.0);

        let expanded_widths: Vec<f64> = spaces
            .iter()
            .enumerate()
            .map(|(i, s)| expanded_space_width(&s.name, i < 9, i == active_idx, medium, regular))
            .collect();
        let total_gaps = SPACE_GAP * (n.saturating_sub(1) as f64);
        let total_expanded: f64 = expanded_widths.iter().sum::<f64>() + total_gaps;
        let collapse_inactive = total_expanded > pills_avail;

        let mut widths: Vec<(f64, bool)> = Vec::with_capacity(n);
        if !collapse_inactive {
            for w in expanded_widths {
                widths.push((w, false));
            }
        } else {
            let inactive_count = n.saturating_sub(1);
            let mut dot_w = SPACE_COLLAPSED_W;
            let min_active = 56.0_f64.min(expanded_widths[active_idx]);
            if inactive_count > 0 {
                let max_dots = (pills_avail - min_active - total_gaps).max(0.0);
                if inactive_count as f64 * dot_w > max_dots {
                    dot_w = (max_dots / inactive_count as f64).clamp(18.0, SPACE_COLLAPSED_W);
                }
            }
            let dots_total = inactive_count as f64 * dot_w;
            let active_w = (pills_avail - dots_total - total_gaps).clamp(dot_w, expanded_widths[active_idx]);
            for i in 0..n {
                if i == active_idx {
                    widths.push((active_w, active_w <= SPACE_COLLAPSED_W + 2.0));
                } else {
                    widths.push((dot_w, true));
                }
            }
        }

        let mut shown = Vec::with_capacity(n);
        let mut x = 0.0;
        for (i, (space, (pill_w, collapsed))) in spaces.iter().zip(widths).enumerate() {
            let is_active = i == active_idx;
            let pill = IconButton::pill_container(mtm, &self.target, sel!(switchSpaceById:));
            pill.setTag(space.id as isize);
            pill.setFrame(NSRect::new(NSPoint::new(x, 0.0), NSSize::new(pill_w, SPACE_PILL_HEIGHT)));
            pill.set_toggled(is_active, Some(&NSColor::colorWithWhite_alpha(1.0, 0.22)));

            let preset = theme::theme(&space.theme);
            let dot_color = NSColor::colorWithSRGBRed_green_blue_alpha(
                f64::from(preset.dot[0]) / 255.0,
                f64::from(preset.dot[1]) / 255.0,
                f64::from(preset.dot[2]) / 255.0,
                1.0,
            );
            if collapsed {
                let dot_side = 9.0;
                let dot = PaintView::fill(mtm, &dot_color, dot_side / 2.0);
                dot.setFrame(NSRect::new(
                    NSPoint::new(((pill_w - dot_side) / 2.0).round(), ((SPACE_PILL_HEIGHT - dot_side) / 2.0).round()),
                    NSSize::new(dot_side, dot_side),
                ));
                pill.addSubview(&dot);
            } else {
                let dot = PaintView::fill(mtm, &dot_color, 4.0);
                dot.setFrame(NSRect::new(NSPoint::new(7.0, 9.0), NSSize::new(8.0, 8.0)));
                pill.addSubview(&dot);

                let has_hint = i < 9 && pill_w >= 68.0;
                let hint_space = if has_hint { 22.0 } else { 0.0 };
                let label_w = (pill_w - 20.0 - hint_space - 6.0).max(0.0);
                let label = NSTextField::labelWithString(&NSString::from_str(&space.name), mtm);
                label.setFont(Some(&NSFont::systemFontOfSize_weight(12.0, if is_active { medium } else { regular })));
                label.setTextColor(Some(&NSColor::colorWithWhite_alpha(
                    1.0,
                    if is_active { 1.0 } else { SECONDARY_ALPHA },
                )));
                label.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
                label.setUsesSingleLineMode(true);
                label.setFrame(NSRect::new(NSPoint::new(20.0, 5.0), NSSize::new(label_w, 16.0)));
                pill.addSubview(&label);

                if has_hint {
                    let hint = NSTextField::labelWithString(&NSString::from_str(&format!("⌃{}", i + 1)), mtm);
                    hint.setFont(Some(&NSFont::systemFontOfSize_weight(10.5, regular)));
                    hint.setTextColor(Some(&NSColor::colorWithWhite_alpha(1.0, SECONDARY_ALPHA)));
                    hint.setFrame(NSRect::new(NSPoint::new((pill_w - 23.0).max(20.0), 6.0), NSSize::new(18.0, 14.0)));
                    pill.addSubview(&hint);
                }
            }

            let tip = if i < 9 { format!("{} (⌃{})", space.name, i + 1) } else { space.name.clone() };
            pill.setToolTip(Some(&NSString::from_str(&tip)));
            pill.setAccessibilityLabel(Some(&NSString::from_str(&format!("Space {}, {} of {}", space.name, i + 1, n))));
            pill.setAccessibilitySelected(is_active);
            // SAFETY: menu dibuat di main thread dan dipegang oleh view.
            unsafe { pill.setMenu(Some(&space_context_menu(mtm, space, n, &self.target))) };

            self.spaces_box.addSubview(&pill);
            shown.push(ShownSpace { id: space.id, collapsed, view: pill });
            x += pill_w + SPACE_GAP;
        }

        let plus_x = x.min((box_w - SPACE_PLUS_W).max(0.0));
        self.new_space_btn
            .setFrame(NSRect::new(NSPoint::new(plus_x, 0.0), NSSize::new(SPACE_PLUS_W, SPACE_PILL_HEIGHT)));
        self.spaces_box.addSubview(&self.new_space_btn);
        *self.space_pills.borrow_mut() = shown;
    }

    #[cfg(debug_assertions)]
    pub fn space_pills(&self) -> std::cell::Ref<'_, Vec<ShownSpace>> {
        self.space_pills.borrow()
    }

    #[cfg(debug_assertions)]
    pub fn new_space_button(&self) -> Retained<NSButton> {
        Retained::into_super(self.new_space_btn.clone())
    }

    /// Bar lebar berisi field alamat; dipasang `Ui` di atas semua view.
    pub fn editor_box(&self) -> Retained<PaintView> {
        self.editor_box.clone()
    }

    /// Kotak tampilan alamat di sidebar, dalam koordinat jendela.
    pub fn display_frame_in_window(&self) -> NSRect {
        self.address_box.convertRect_toView(self.address_box.bounds(), None)
    }

    #[cfg(debug_assertions)]
    pub fn display_button(&self) -> Retained<NSButton> {
        self.address_display.clone()
    }

    pub fn is_editing(&self) -> bool {
        self.address.currentEditor().is_some()
    }

    /// Kursor teks putih di field editor (bawaannya hitam, tidak terlihat di atas gradasi).
    pub fn style_editor(&self) {
        if let Some(editor) = self.address.currentEditor()
            && let Ok(text_view) = editor.downcast::<NSTextView>()
        {
            text_view.setInsertionPointColor(Some(&NSColor::whiteColor()));
        }
    }

    /// Ubin favorit di grid di atas daftar. Mengubah tinggi grid lalu menata ulang sidebar.
    fn render_favorites(
        &self,
        model: &SidebarModel,
        space_ctx: SpaceContext<'_>,
        favicons: &Favicons,
        target: &ActionTarget,
        shown: &mut Vec<ShownRow>,
    ) {
        let mtm = MainThreadMarker::from(&*self.view);
        for old in self.favs.subviews().iter() {
            old.removeFromSuperview();
        }
        let inner = (self.frame.get().w - 2.0 * PAD).max(0.0);
        let columns = tile_columns(inner);
        let tile_w = ((inner - TILE_GAP * (columns as f64 - 1.0)) / columns as f64).max(0.0);
        for (i, row) in model.favorites.iter().enumerate() {
            let (icon, favicon) = row_icon(row, favicons, 20.0);
            let view = TabRowView::new(mtm, row, RowStyle::Tile, &icon, tile_w, space_ctx, target);
            let (r, c) = (i / columns, i % columns);
            view.setFrameOrigin(NSPoint::new(
                PAD + c as f64 * (tile_w + TILE_GAP),
                r as f64 * (TILE_HEIGHT + TILE_GAP),
            ));
            self.favs.addSubview(&view);
            shown.push(ShownRow { info: row.clone(), view, favicon });
        }
        self.grid.set((columns, tile_w));
        self.fav_count.set(model.favorites.len());
        self.update_favs_height();
        self.layout_inner();
    }

    /// Tinggi grid favorit: baris ubin, atau zona lepas 40 pt saat menyeret
    /// ke grid yang masih kosong.
    fn update_favs_height(&self) {
        let (columns, _) = self.grid.get();
        let count = self.fav_count.get();
        let rows = count.div_ceil(columns.max(1));
        let height = if rows > 0 {
            rows as f64 * (TILE_HEIGHT + TILE_GAP) - TILE_GAP
        } else if self.dragging.get() {
            TILE_HEIGHT
        } else {
            0.0
        };
        self.drop_zone.removeFromSuperview();
        if count == 0 && self.dragging.get() {
            let inner = (self.frame.get().w - 2.0 * PAD).max(0.0);
            self.drop_zone.setFrame(NSRect::new(NSPoint::new(PAD, 0.0), NSSize::new(inner, TILE_HEIGHT)));
            self.favs.addSubview(&self.drop_zone);
        }
        self.favs_height.set(height);
        self.layout_inner();
    }

    /// Seret tab dimulai atau selesai (dari `TabRowView` lewat responder chain).
    pub fn set_dragging(&self, on: bool) {
        self.dragging.set(on);
        if !on {
            self.drop_line.removeFromSuperview();
        }
        self.update_favs_height();
    }

    /// Daftar tab dan grid favorit menjadi tujuan lepasan.
    pub fn install_drops(&self, state: Weak<AppState>) {
        for (view, region) in [(&self.doc, DropRegion::List), (&self.favs, DropRegion::Favorites)] {
            let weak = state.clone();
            view.set_drop_handler(Rc::new(move |phase, point| {
                let Some(state) = weak.upgrade() else { return false };
                state.ui.sidebar.drop_event(&state, region, phase, point)
            }));
        }
    }

    fn drop_event(&self, state: &Rc<AppState>, region: DropRegion, phase: DropPhase, point: NSPoint) -> bool {
        let (kind, at) = self.drop_target(region, point);
        match phase {
            DropPhase::Update => {
                self.show_drop_line(region, kind, at);
                true
            }
            DropPhase::Exit => {
                self.drop_line.removeFromSuperview();
                false
            }
            DropPhase::Perform(id) => {
                self.drop_line.removeFromSuperview();
                // Pindah ke bawah di bagian yang sama: posisi tab itu sendiri
                // ikut terhitung sebelum ia diangkat.
                let current = self.rows.borrow().iter().filter(|r| r.info.kind == kind).position(|r| r.info.id.0 == id);
                let at = match current {
                    Some(current) if current < at => at - 1,
                    _ => at,
                };
                state.place_tab(id, kind, at);
                true
            }
        }
    }

    /// Bagian dan posisi sisip untuk titik `point` (koordinat region).
    fn drop_target(&self, region: DropRegion, point: NSPoint) -> (TabKind, usize) {
        match region {
            DropRegion::Favorites => {
                let (columns, tile_w) = self.grid.get();
                let col = (((point.x - PAD) / (tile_w + TILE_GAP)).floor().max(0.0) as usize).min(columns - 1);
                let row = (point.y / (TILE_HEIGHT + TILE_GAP)).floor().max(0.0) as usize;
                (TabKind::Favorite, (row * columns + col).min(self.fav_count.get()))
            }
            DropRegion::List => {
                let kind = if point.y < self.today_top.get() { TabKind::Pinned } else { TabKind::Today };
                let mids: Vec<f64> = self
                    .rows
                    .borrow()
                    .iter()
                    .filter(|r| r.info.kind == kind)
                    .map(|r| {
                        let f = r.view.frame();
                        f.origin.y + f.size.height / 2.0
                    })
                    .collect();
                (kind, insertion_index(&mids, point.y))
            }
        }
    }

    fn show_drop_line(&self, region: DropRegion, kind: TabKind, at: usize) {
        self.drop_line.removeFromSuperview();
        match region {
            DropRegion::Favorites => {
                let (columns, tile_w) = self.grid.get();
                let (row, col) = (at / columns, at % columns);
                let x = PAD + col as f64 * (tile_w + TILE_GAP) - TILE_GAP / 2.0 - 1.0;
                let y = row as f64 * (TILE_HEIGHT + TILE_GAP);
                self.drop_line.setFrame(NSRect::new(NSPoint::new(x.max(0.0), y), NSSize::new(2.0, TILE_HEIGHT)));
                self.favs.addSubview(&self.drop_line);
            }
            DropRegion::List => {
                let frames: Vec<NSRect> =
                    self.rows.borrow().iter().filter(|r| r.info.kind == kind).map(|r| r.view.frame()).collect();
                let y = match (frames.get(at), frames.last()) {
                    (Some(f), _) => f.origin.y - 1.0,
                    (None, Some(last)) => last.origin.y + last.size.height + 1.0,
                    (None, None) if kind == TabKind::Pinned => (self.today_top.get() - 4.0).max(0.0),
                    (None, None) => self.today_rows_top.get(),
                };
                let width = (self.scroll.contentSize().width - 2.0 * PAD).max(0.0);
                self.drop_line.setFrame(NSRect::new(NSPoint::new(PAD, y - 1.0), NSSize::new(width, 2.0)));
                self.doc.addSubview(&self.drop_line);
            }
        }
    }

    /// Melepas tab `id` di setengah atas baris `target` lewat jalur lepasan
    /// sungguhan (titik, posisi sisip, koreksi geser ke bawah).
    #[cfg(debug_assertions)]
    pub fn debug_drop_before(&self, state: &Rc<AppState>, id: u64, target: u64) -> bool {
        let found = self.rows.borrow().iter().find(|r| r.info.id.0 == target).map(|r| (r.info.kind, r.view.frame()));
        let Some((kind, frame)) = found else { return false };
        let region = if kind == TabKind::Favorite { DropRegion::Favorites } else { DropRegion::List };
        let point = NSPoint::new(frame.origin.x + 4.0, frame.origin.y + 2.0);
        self.drop_event(state, region, DropPhase::Update, point);
        self.drop_event(state, region, DropPhase::Perform(id), point)
    }

    /// Gaya melayang: latar gradasi sendiri dan sudut membulat.
    pub fn set_overlay(&self, on: bool) {
        self.overlay_bg.setFrame(self.view.bounds());
        self.overlay_bg.setHidden(!on);
        if let Some(layer) = self.view.layer() {
            layer.setCornerRadius(if on { CARD_RADIUS } else { 0.0 });
            if on {
                // SAFETY: konstanta statis Core Animation.
                layer.setCornerCurve(unsafe { kCACornerCurveContinuous });
            }
            layer.setMasksToBounds(on);
        }
    }

    /// Tooltip tombol sidebar sesuai mode: menempel menyembunyikan, melayang menempelkan.
    pub fn set_mode_hint(&self, mode: SidebarMode) {
        let tip = if mode == SidebarMode::Docked { "Hide Sidebar (⌘S)" } else { "Keep Sidebar Open (⌘S)" };
        self.toggle.setToolTip(Some(&NSString::from_str(tip)));
    }

    #[cfg(debug_assertions)]
    pub fn toggle_button(&self) -> Retained<NSButton> {
        Retained::into_super(self.toggle.clone())
    }

    pub fn set_interact(&self, on: bool) {
        self.interact.setHidden(!on);
        self.layout_inner();
    }

    #[cfg(debug_assertions)]
    pub fn interact_visible(&self) -> bool {
        !self.interact.isHidden()
    }

    #[cfg(debug_assertions)]
    pub fn interact_off_button(&self) -> Retained<NSButton> {
        self.interact_off.clone()
    }

    /// Menggambar ulang daftar tab dan pemilih Space. Dipanggil dari putaran run
    /// loop berikutnya (lihat `AppState::layout_sidebar`), tidak dari dalam aksi baris.
    /// `pointer`: posisi kursor (koordinat jendela) saat digambar ulang.
    pub fn render(
        &self,
        model: &SidebarModel,
        spaces: &[SpaceMeta],
        active_space_index: usize,
        favicons: &Favicons,
        target: &ActionTarget,
        pointer: Option<NSPoint>,
    ) {
        let mtm = MainThreadMarker::from(&*self.view);
        let space_ctx = SpaceContext { spaces, active_id: spaces.get(active_space_index).map_or(0, |s| s.id) };
        for old in self.doc.subviews().iter() {
            old.removeFromSuperview();
        }
        let mut shown = Vec::new();
        self.render_favorites(model, space_ctx, favicons, target, &mut shown);
        let width = self.scroll.contentSize().width;
        let row_w = (width - 2.0 * PAD).max(0.0);
        let mut y = 0.0;
        let add_rows = |rows: &[RowInfo], y: &mut f64, shown: &mut Vec<ShownRow>| {
            for row in rows {
                let (icon, favicon) = row_icon(row, favicons, 16.0);
                let view = TabRowView::new(mtm, row, RowStyle::Row, &icon, row_w, space_ctx, target);
                view.setFrameOrigin(NSPoint::new(PAD, *y));
                self.doc.addSubview(&view);
                shown.push(ShownRow { info: row.clone(), view, favicon });
                *y += ROW_HEIGHT + 2.0;
            }
        };
        if !model.pinned.is_empty() {
            self.doc.addSubview(&header(mtm, "PINNED", width, y));
            y += HEADER_HEIGHT;
            add_rows(&model.pinned, &mut y, &mut shown);
            let divider = PaintView::fill(mtm, &NSColor::colorWithWhite_alpha(1.0, 0.14), 0.0);
            divider.setFrame(NSRect::new(NSPoint::new(PAD + 6.0, y + 4.0), NSSize::new(row_w - 12.0, 1.0)));
            self.doc.addSubview(&divider);
            y += 9.0;
        }
        self.today_top.set(y);
        self.doc.addSubview(&header(mtm, "TODAY", width, y));
        y += HEADER_HEIGHT;
        let new_tab = IconButton::action_row(mtm, "New Tab", &self.plus_icon, row_w, target, sel!(newTab:));
        new_tab.setFrame(NSRect::new(NSPoint::new(PAD, y), NSSize::new(row_w, 30.0)));
        self.doc.addSubview(&new_tab);
        y += 32.0;
        self.today_rows_top.set(y);
        add_rows(&model.today, &mut y, &mut shown);

        let visible = self.scroll.contentSize().height;
        self.doc.setFrame(NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(width, y.max(visible))));
        // Baris baru tidak menerima mouseEntered sampai kursor bergerak: baris
        // yang sudah di bawah kursor langsung disorot (tombol tutupnya tampil),
        // supaya klik ✕ beruntun tidak memilih tab berikutnya.
        if let Some(point) = pointer {
            for row in &shown {
                let frame = row.view.convertRect_toView(row.view.bounds(), None);
                if objc2_foundation::NSPointInRect(point, frame) {
                    row.view.set_hover(true);
                }
            }
        }
        *self.rows.borrow_mut() = shown;
        self.render_spaces(spaces, active_space_index);
    }

    /// Baris yang sedang tampil, dalam urutan sidebar.
    #[cfg(debug_assertions)]
    pub fn rows(&self) -> std::cell::Ref<'_, Vec<ShownRow>> {
        self.rows.borrow()
    }
}

fn expanded_space_width(
    name: &str,
    has_hint: bool,
    active: bool,
    medium: objc2_app_kit::NSFontWeight,
    regular: objc2_app_kit::NSFontWeight,
) -> f64 {
    let font = NSFont::systemFontOfSize_weight(12.0, if active { medium } else { regular });
    // SAFETY: atribut NSFontAttributeName dengan nilai NSFont valid.
    let text_w = unsafe {
        let attrs = NSDictionary::<NSString, AnyObject>::from_slices(
            &[objc2_app_kit::NSFontAttributeName],
            &[&*font as &AnyObject],
        );
        NSString::from_str(name).sizeWithAttributes(Some(&attrs)).width.ceil()
    };
    let hint_w = if has_hint { 22.0 } else { 0.0 };
    (27.0 + text_w.min(110.0) + hint_w).max(52.0)
}

/// Menu klik kanan pada pill Space: Rename…, Theme ▸ (8 preset), Delete Space….
fn space_context_menu(
    mtm: MainThreadMarker,
    space: &SpaceMeta,
    total_spaces: usize,
    target: &ActionTarget,
) -> Retained<NSMenu> {
    let menu = NSMenu::new(mtm);
    menu.setAutoenablesItems(false);

    let rename = unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(
            NSMenuItem::alloc(mtm),
            &NSString::from_str("Rename…"),
            Some(sel!(renameSpace:)),
            &NSString::new(),
        )
    };
    unsafe { rename.setTarget(Some(target as &AnyObject)) };
    rename.setTag(space.id as isize);
    rename.setEnabled(true);
    menu.addItem(&rename);

    let theme_menu = NSMenu::initWithTitle(NSMenu::alloc(mtm), &NSString::from_str("Theme"));
    theme_menu.setAutoenablesItems(false);
    for preset in theme::PRESETS {
        let item = unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                NSMenuItem::alloc(mtm),
                &NSString::from_str(preset.name),
                Some(sel!(setSpaceTheme:)),
                &NSString::new(),
            )
        };
        unsafe { item.setTarget(Some(target as &AnyObject)) };
        item.setTag(space.id as isize);
        let id_str = NSString::from_str(preset.id);
        unsafe { item.setRepresentedObject(Some(&id_str)) };
        item.setState(if preset.id == space.theme { NSControlStateValueOn } else { NSControlStateValueOff });
        item.setEnabled(true);
        theme_menu.addItem(&item);
    }
    let theme_holder = unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(
            NSMenuItem::alloc(mtm),
            &NSString::from_str("Theme"),
            None,
            &NSString::new(),
        )
    };
    theme_holder.setSubmenu(Some(&theme_menu));
    theme_holder.setEnabled(true);
    menu.addItem(&theme_holder);

    menu.addItem(&NSMenuItem::separatorItem(mtm));

    let delete = unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(
            NSMenuItem::alloc(mtm),
            &NSString::from_str("Delete Space…"),
            Some(sel!(deleteSpace:)),
            &NSString::new(),
        )
    };
    unsafe { delete.setTarget(Some(target as &AnyObject)) };
    delete.setTag(space.id as isize);
    delete.setEnabled(total_spaces > 1);
    menu.addItem(&delete);

    menu
}
