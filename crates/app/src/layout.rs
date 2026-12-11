//! Perhitungan tata letak jendela (murni, tanpa AppKit). Koordinat AppKit:
//! titik nol di kiri bawah.

use browser_core::settings::DevToolsDock;

/// Jarak kartu dari tepi jendela, dan jarak antarkartu.
pub const INSET: f64 = 8.0;
pub const SIDEBAR_MIN: f64 = 200.0;
pub const SIDEBAR_MAX: f64 = 360.0;
/// Lebar panel Tanya Claude.
pub const PANEL_WIDTH: f64 = 380.0;
/// Lebar kartu halaman paling kecil sebelum sidebar dipersempit.
pub const CARD_MIN: f64 = 320.0;
/// Tinggi kartu halaman paling kecil saat DevTools di-dock di bawah.
pub const CARD_MIN_HEIGHT: f64 = 180.0;
/// Tinggi minimum panel DevTools saat dock di bawah.
pub const DEVTOOLS_HEIGHT_MIN: f64 = 160.0;
/// Lebar minimum panel DevTools saat dock di kanan.
pub const DEVTOOLS_WIDTH_MIN: f64 = 280.0;
pub const CARD_RADIUS: f64 = 10.0;
/// Celah atas sidebar yang melayang: cukup kecil supaya baris tombolnya
/// sejajar dengan tombol jendela (pusat 14 pt dari atas, tombol 24 pt).
pub const OVERLAY_TOP: f64 = 2.0;
/// Ubin favorit: lebar minimal, jarak antarubin, dan tinggi.
pub const TILE_MIN: f64 = 44.0;
pub const TILE_GAP: f64 = 6.0;
pub const TILE_HEIGHT: f64 = 40.0;

/// Pusat baris tombol atas sidebar, diukur dari tepi atas sidebar.
/// `lights_center`: pusat tombol jendela dari tepi atas jendela (None kalau
/// tidak bisa diukur, mis. di layar penuh). Dibatasi supaya baris tombol
/// (24 pt) selalu di dalam sidebar dan tidak terdorong jauh ke bawah.
pub fn sidebar_top_center(lights_center: Option<f64>, top_gap: f64) -> f64 {
    (lights_center.unwrap_or(14.0) - top_gap).clamp(12.0, 40.0)
}

/// Posisi sisip saat menyeret: indeks baris pertama yang titik tengahnya di
/// bawah `y`. `mids` adalah titik tengah baris dari atas ke bawah (koordinat
/// yang dijungkir, y bertambah ke bawah).
pub fn insertion_index(mids: &[f64], y: f64) -> usize {
    mids.iter().position(|&mid| mid > y).unwrap_or(mids.len())
}

/// Jumlah kolom ubin favorit yang muat di lebar `inner_width`.
pub fn tile_columns(inner_width: f64) -> usize {
    (((inner_width + TILE_GAP) / (TILE_MIN + TILE_GAP)).floor() as usize).max(1)
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Frame {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Frame {
    fn new(x: f64, y: f64, w: f64, h: f64) -> Self {
        Self { x, y, w: w.max(0.0), h: h.max(0.0) }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SidebarMode {
    /// Sidebar di kiri, kartu di sebelahnya.
    Docked,
    /// Sidebar disembunyikan (⌘S): kartu memenuhi jendela.
    Hidden,
    /// Sidebar tersembunyi yang sedang muncul melayang karena kursor di tepi kiri.
    Overlay,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Frames {
    pub sidebar: Frame,
    pub card: Frame,
    pub panel: Option<Frame>,
    pub devtools: Option<Frame>,
}

/// Frame sidebar, kartu halaman, panel Tanya Claude, dan panel DevTools
/// (kalau terbuka) untuk jendela `window_w`×`window_h`. Lebar sidebar dibatasi
/// 200–360 dan dipersempit ke 200 dulu kalau kartu akan lebih sempit dari
/// `CARD_MIN`.
pub fn layout(
    window_w: f64,
    window_h: f64,
    mode: SidebarMode,
    sidebar_w: f64,
    panel: bool,
    devtools: Option<(DevToolsDock, f64)>,
) -> Frames {
    let panel_space = if panel { PANEL_WIDTH + INSET } else { 0.0 };
    let inner_h = (window_h - 2.0 * INSET).max(0.0);
    let mut sidebar = sidebar_w.clamp(SIDEBAR_MIN, SIDEBAR_MAX);

    let min_left = if mode == SidebarMode::Docked { SIDEBAR_MIN } else { INSET };
    let right_dt_w = match devtools {
        Some((DevToolsDock::Right, req_w)) => {
            let max_w = (window_w - min_left - INSET - panel_space - CARD_MIN - INSET).max(0.0);
            Some(req_w.clamp(DEVTOOLS_WIDTH_MIN.min(max_w), max_w))
        }
        _ => None,
    };
    let right_dt_space = right_dt_w.map_or(0.0, |w| w + INSET);

    if mode == SidebarMode::Docked {
        let card = window_w - sidebar - INSET - panel_space - right_dt_space;
        if card < CARD_MIN {
            sidebar = (sidebar - (CARD_MIN - card)).max(SIDEBAR_MIN);
        }
    }
    let (sidebar_frame, card_x) = match mode {
        SidebarMode::Docked => (Frame::new(0.0, 0.0, sidebar, window_h), sidebar),
        SidebarMode::Hidden | SidebarMode::Overlay => {
            (Frame::new(INSET, INSET, sidebar, window_h - INSET - OVERLAY_TOP), INSET)
        }
    };
    let card_w = (window_w - card_x - INSET - panel_space - right_dt_space).max(0.0);
    let (card, devtools_frame) = match devtools {
        Some((DevToolsDock::Bottom, req_h)) => {
            let max_h = (inner_h - CARD_MIN_HEIGHT - INSET).max(0.0);
            let dt_h = req_h.clamp(DEVTOOLS_HEIGHT_MIN.min(max_h), max_h);
            let card_h = (inner_h - dt_h - INSET).max(0.0);
            (Frame::new(card_x, INSET + dt_h + INSET, card_w, card_h), Some(Frame::new(card_x, INSET, card_w, dt_h)))
        }
        Some((DevToolsDock::Right, _)) => {
            let dt_w = right_dt_w.unwrap_or(0.0);
            let dt_x = (window_w - INSET - panel_space - dt_w).max(0.0);
            (Frame::new(card_x, INSET, card_w, inner_h), Some(Frame::new(dt_x, INSET, dt_w, inner_h)))
        }
        None => (Frame::new(card_x, INSET, card_w, inner_h), None),
    };
    let panel = panel.then(|| Frame::new((window_w - INSET - PANEL_WIDTH).max(0.0), INSET, PANEL_WIDTH, inner_h));
    Frames { sidebar: sidebar_frame, card, panel, devtools: devtools_frame }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(x: f64, y: f64, w: f64, h: f64) -> Frame {
        Frame { x, y, w, h }
    }

    #[test]
    fn docked_default_frames() {
        let l = layout(1280.0, 800.0, SidebarMode::Docked, 240.0, false, None);
        assert_eq!(l.sidebar, f(0.0, 0.0, 240.0, 800.0));
        assert_eq!(l.card, f(240.0, 8.0, 1032.0, 784.0));
        assert_eq!(l.panel, None);
        assert_eq!(l.devtools, None);
    }

    #[test]
    fn hidden_card_fills_window_with_inset() {
        let l = layout(1280.0, 800.0, SidebarMode::Hidden, 240.0, false, None);
        assert_eq!(l.card, f(8.0, 8.0, 1264.0, 784.0));
    }

    #[test]
    fn overlay_sidebar_floats_over_card() {
        let l = layout(1280.0, 800.0, SidebarMode::Overlay, 240.0, false, None);
        assert_eq!(l.sidebar, f(8.0, 8.0, 240.0, 790.0));
        assert_eq!(l.card, f(8.0, 8.0, 1264.0, 784.0));
    }

    #[test]
    fn panel_takes_right_side_with_gap() {
        let l = layout(1280.0, 800.0, SidebarMode::Docked, 240.0, true, None);
        assert_eq!(l.panel, Some(f(892.0, 8.0, 380.0, 784.0)));
        assert_eq!(l.card, f(240.0, 8.0, 1280.0 - 240.0 - 8.0 - 388.0, 784.0));
    }

    #[test]
    fn narrow_window_with_panel_shrinks_sidebar_first_and_never_negative() {
        let l = layout(800.0, 500.0, SidebarMode::Docked, 360.0, true, None);
        assert_eq!(l.sidebar.w, 200.0);
        for frame in [l.sidebar, l.card, l.panel.unwrap()] {
            assert!(frame.w >= 0.0 && frame.h >= 0.0, "{frame:?}");
        }
        let tiny = layout(100.0, 10.0, SidebarMode::Hidden, 360.0, true, None);
        for frame in [tiny.sidebar, tiny.card, tiny.panel.unwrap()] {
            assert!(frame.w >= 0.0 && frame.h >= 0.0, "{frame:?}");
        }
    }

    #[test]
    fn devtools_bottom_splits_card_vertically_and_coexists_with_claude_panel() {
        let l = layout(1280.0, 800.0, SidebarMode::Docked, 240.0, true, Some((DevToolsDock::Bottom, 300.0)));
        let dt = l.devtools.unwrap();
        assert_eq!(dt, f(240.0, 8.0, 644.0, 300.0));
        assert_eq!(l.card, f(240.0, 316.0, 644.0, 476.0));
        assert_eq!(l.panel, Some(f(892.0, 8.0, 380.0, 784.0)));
    }

    #[test]
    fn devtools_right_places_panel_beside_card_and_clamps_width() {
        let l = layout(1280.0, 800.0, SidebarMode::Docked, 240.0, false, Some((DevToolsDock::Right, 420.0)));
        let dt = l.devtools.unwrap();
        assert_eq!(dt, f(852.0, 8.0, 420.0, 784.0));
        assert_eq!(l.card, f(240.0, 8.0, 604.0, 784.0));

        let clamped = layout(900.0, 600.0, SidebarMode::Docked, 340.0, false, Some((DevToolsDock::Right, 800.0)));
        assert_eq!(clamped.sidebar.w, 200.0);
        assert!(clamped.card.w >= CARD_MIN);
        assert!(clamped.devtools.unwrap().w >= DEVTOOLS_WIDTH_MIN);
    }

    #[test]
    fn devtools_bottom_clamps_on_short_window_and_never_negative() {
        let l = layout(1000.0, 400.0, SidebarMode::Hidden, 240.0, false, Some((DevToolsDock::Bottom, 500.0)));
        let dt = l.devtools.unwrap();
        assert!(l.card.h >= CARD_MIN_HEIGHT);
        assert!(dt.h >= 0.0 && l.card.h >= 0.0);
        let tiny = layout(200.0, 100.0, SidebarMode::Hidden, 240.0, false, Some((DevToolsDock::Bottom, 300.0)));
        assert!(tiny.card.h >= 0.0 && tiny.devtools.unwrap().h >= 0.0);
    }

    #[test]
    fn tile_columns_fit_sidebar_width() {
        assert_eq!(tile_columns(224.0), 4);
        assert_eq!(tile_columns(184.0), 3);
        assert_eq!(tile_columns(344.0), 7);
        assert_eq!(tile_columns(10.0), 1);
    }

    #[test]
    fn insertion_index_picks_gap_under_pointer() {
        let mids = [14.0, 42.0, 70.0];
        assert_eq!(insertion_index(&mids, 0.0), 0);
        assert_eq!(insertion_index(&mids, 30.0), 1);
        assert_eq!(insertion_index(&mids, 69.0), 2);
        assert_eq!(insertion_index(&mids, 200.0), 3);
        assert_eq!(insertion_index(&[], 5.0), 0);
    }

    #[test]
    fn sidebar_top_center_falls_back_and_clamps() {
        assert_eq!(sidebar_top_center(Some(14.0), 0.0), 14.0);
        assert_eq!(sidebar_top_center(Some(14.0), 2.0), 12.0);
        assert_eq!(sidebar_top_center(None, 0.0), 14.0);
        assert_eq!(sidebar_top_center(Some(900.0), 0.0), 40.0);
        assert_eq!(sidebar_top_center(Some(-50.0), 0.0), 12.0);
    }

    #[test]
    fn sidebar_width_is_clamped() {
        assert_eq!(layout(1280.0, 800.0, SidebarMode::Docked, 100.0, false, None).sidebar.w, 200.0);
        assert_eq!(layout(1280.0, 800.0, SidebarMode::Docked, 500.0, false, None).sidebar.w, 360.0);
    }
}
