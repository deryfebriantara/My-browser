//! Teks yang sudah diketik pengguna tetapi belum dikirim (komentar, form,
//! pesan). Tab dengan teks seperti itu tidak ditidurkan, kecuali saat memory
//! kritis, karena halaman yang dimuat ulang kehilangan isiannya.

/// Content world untuk pelacak draft. Sama dengan script password, supaya
/// setiap halaman tidak menanggung satu content world lagi.
pub const DRAFT_WORLD: &str = crate::password_scripts::PASSWORD_WORLD;

/// Nama `WKScriptMessageHandler` yang menerima transisi status draft
/// (`{ dirty: boolean }`) dari main frame maupun iframe.
pub const DRAFT_HANDLER: &str = "mbDraft";

/// Pelacak (user script di main frame dan iframe, content world `DRAFT_WORLD`).
pub const TRACKER: &str = include_str!("draft_tracker.js");

/// Ekspresi di content world `DRAFT_WORLD`: `true` kalau masih ada draft.
pub const CHECK: &str = "!!(window.__mbDraft && window.__mbDraft.pending())";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draft_constants_and_tracker_cover_iframes_and_message_handler() {
        assert_eq!(DRAFT_HANDLER, "mbDraft");
        assert!(TRACKER.contains("window.__mbDraft"));
        assert!(TRACKER.contains("mbDraft"));
        assert!(TRACKER.contains("postMessage"));
        assert!(TRACKER.contains("'reset'"));
        assert!(TRACKER.contains("'pagehide'"));
        assert!(CHECK.contains("__mbDraft.pending()"));
    }
}
