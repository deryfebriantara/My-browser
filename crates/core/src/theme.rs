//! Tema gradasi Space dan aturan kontras teks sidebar (putih).

pub type Rgb = [u8; 3];

/// Gradasi latar jendela satu Space.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Theme {
    pub id: &'static str,
    /// Nama tampilan singkat di pemilih tema footer sidebar.
    pub name: &'static str,
    /// Tiga warna gradasi, dari pojok kiri atas ke kanan bawah.
    pub stops: [Rgb; 3],
    pub angle_deg: f64,
    /// Warna titik Space di pemilih Space.
    pub dot: Rgb,
}

/// Ungu-plum malam yang serasi dengan App Icon baru.
pub const PERSONAL: Theme = Theme {
    id: "personal",
    name: "Midnight",
    stops: [[0x16, 0x13, 0x33], [0x26, 0x1c, 0x4d], [0x3d, 0x20, 0x45]],
    angle_deg: 165.0,
    dot: [0x9b, 0x6b, 0xff],
};

/// Abu-abu arang gelap netral untuk fokus kerja/coding tanpa distraksi warna.
pub const OBSIDIAN: Theme = Theme {
    id: "obsidian",
    name: "Obsidian",
    stops: [[0x14, 0x14, 0x18], [0x1a, 0x1a, 0x21], [0x21, 0x20, 0x28]],
    angle_deg: 165.0,
    dot: [0x8e, 0x92, 0xa4],
};

/// Biru slate ke toska gelap yang tenang.
pub const WORK: Theme = Theme {
    id: "work",
    name: "Ocean",
    stops: [[0x0e, 0x1d, 0x2b], [0x13, 0x31, 0x42], [0x17, 0x42, 0x49]],
    angle_deg: 165.0,
    dot: [0x38, 0xb2, 0xac],
};

/// Gradasi indigo-mawar yang lebih berwarna namun tetap dewasa dan kontras.
pub const AURORA: Theme = Theme {
    id: "aurora",
    name: "Aurora",
    stops: [[0x25, 0x1f, 0x63], [0x55, 0x32, 0x87], [0x8c, 0x3c, 0x64]],
    angle_deg: 165.0,
    dot: [0xd6, 0x5d, 0x95],
};

/// Hijau pinus gelap yang tenang.
pub const FOREST: Theme = Theme {
    id: "forest",
    name: "Forest",
    stops: [[0x0d, 0x22, 0x19], [0x14, 0x35, 0x27], [0x1b, 0x47, 0x34]],
    angle_deg: 165.0,
    dot: [0x48, 0xbb, 0x78],
};

/// Merah tua hangat ke bata gelap.
pub const EMBER: Theme = Theme {
    id: "ember",
    name: "Ember",
    stops: [[0x2a, 0x13, 0x18], [0x45, 0x1c, 0x24], [0x5e, 0x25, 0x2c]],
    angle_deg: 165.0,
    dot: [0xf5, 0x65, 0x65],
};

/// Biru kobalt pekat ke safir gelap.
pub const COBALT: Theme = Theme {
    id: "cobalt",
    name: "Cobalt",
    stops: [[0x10, 0x1a, 0x3b], [0x19, 0x2b, 0x5c], [0x22, 0x3d, 0x78]],
    angle_deg: 165.0,
    dot: [0x63, 0xb3, 0xed],
};

/// Cokelat espresso hangat.
pub const AMBER: Theme = Theme {
    id: "amber",
    name: "Espresso",
    stops: [[0x24, 0x19, 0x11], [0x38, 0x27, 0x19], [0x4d, 0x35, 0x21]],
    angle_deg: 165.0,
    dot: [0xed, 0x89, 0x36],
};

/// Gradasi slate/arang gelap khusus untuk jendela privat (tidak masuk ke pemilih tema Space).
pub const PRIVATE: Theme = Theme {
    id: "private",
    name: "Private",
    stops: [[0x1a, 0x1d, 0x24], [0x23, 0x27, 0x32], [0x2e, 0x33, 0x40]],
    angle_deg: 165.0,
    dot: [0xa7, 0x8b, 0xfa],
};

pub const PRESETS: &[Theme] = &[PERSONAL, OBSIDIAN, WORK, AURORA, FOREST, EMBER, COBALT, AMBER];

/// Tema menurut id; id yang tidak dikenal memakai Personal.
pub fn theme(id: &str) -> &'static Theme {
    if id == PRIVATE.id {
        return &PRIVATE;
    }
    PRESETS.iter().find(|t| t.id == id).unwrap_or(&PRESETS[0])
}

/// Alpha teks putih untuk label bagian dan baris tab yang tidur: alpha
/// terkecil (kelipatan 0,05) yang masih lolos 4,5:1 di semua warna preset.
pub const SECONDARY_ALPHA: f64 = 0.9;

fn channel(c: u8) -> f64 {
    let c = f64::from(c) / 255.0;
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

fn luminance(c: Rgb) -> f64 {
    0.2126 * channel(c[0]) + 0.7152 * channel(c[1]) + 0.0722 * channel(c[2])
}

/// Rasio kontras WCAG 2.x antara dua warna.
pub fn contrast_ratio(fg: Rgb, bg: Rgb) -> f64 {
    let (a, b) = (luminance(fg), luminance(bg));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// Warna `fg` dengan alpha `alpha` di atas `bg`.
pub fn blend(fg: Rgb, bg: Rgb, alpha: f64) -> Rgb {
    let mix = |f: u8, b: u8| (f64::from(f) * alpha + f64::from(b) * (1.0 - alpha)).round() as u8;
    [mix(fg[0], bg[0]), mix(fg[1], bg[1]), mix(fg[2], bg[2])]
}

#[cfg(test)]
mod tests {
    use super::*;

    const WHITE: Rgb = [255, 255, 255];

    #[test]
    fn contrast_ratio_matches_known_values() {
        assert!((contrast_ratio(WHITE, [0, 0, 0]) - 21.0).abs() < 0.01);
        // Merah muda mockup tidak lolos 4.5:1; karena itu ujung gradasinya digelapkan.
        assert!((contrast_ratio(WHITE, [0xc4, 0x5a, 0x8c]) - 4.05).abs() < 0.05);
    }

    #[test]
    fn every_preset_stop_passes_for_text_and_secondary_text() {
        for t in PRESETS.iter().chain(std::iter::once(&PRIVATE)) {
            for s in t.stops {
                assert!(contrast_ratio(WHITE, s) >= 4.5, "{} {:?}", t.id, s);
                assert!(contrast_ratio(blend(WHITE, s, SECONDARY_ALPHA), s) >= 4.5, "{} {:?}", t.id, s);
            }
        }
    }

    #[test]
    fn private_theme_resolves_by_id_and_meets_wcag_aa() {
        let t = theme("private");
        assert_eq!(t.id, "private");
        assert_eq!(t.name, "Private");
        for s in t.stops {
            assert!(contrast_ratio(WHITE, s) >= 4.5);
            assert!(contrast_ratio(blend(WHITE, s, SECONDARY_ALPHA), s) >= 4.5);
        }
    }

    #[test]
    fn unknown_theme_falls_back_to_personal() {
        assert_eq!(theme("nope").id, "personal");
        assert_eq!(theme("obsidian").id, "obsidian");
        assert_eq!(theme("work").id, "work");
        assert_eq!(theme("aurora").id, "aurora");
        assert_eq!(theme("forest").id, "forest");
        assert_eq!(theme("ember").id, "ember");
        assert_eq!(theme("cobalt").id, "cobalt");
        assert_eq!(theme("amber").id, "amber");
        assert_eq!(PRESETS.len(), 8);
    }
}
