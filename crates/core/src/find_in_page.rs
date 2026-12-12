//! Generator script JavaScript untuk Find in Page (⌘F) di content world
//! terpisah (`window.__mbFind`). Semua fungsi mengembalikan ekspresi JavaScript
//! yang menghasilkan JSON `{"total": N, "current": M}` (`current` 1-based bila
//! `total > 0`, selain itu `0`).

use serde::{Deserialize, Serialize};

/// Runtime Find in Page (`window.__mbFind`).
pub const RUNTIME: &str = include_str!("find_in_page.js");

/// Hasil pencarian dari `find`, `step`, atau `clear`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FindResult {
    pub total: usize,
    pub current: usize,
}

/// String Rust sebagai literal string JavaScript yang aman.
fn js_string(s: &str) -> String {
    serde_json::to_string(s)
        .expect("string selalu bisa diserialisasi")
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029")
}

/// Pastikan runtime `window.__mbFind` terpasang, lalu jalankan ekspresi `expr`
/// dan bungkus hasilnya sebagai JSON.
fn with_runtime(expr: &str) -> String {
    format!("(function(){{if(!window.__mbFind){{{RUNTIME}}}return JSON.stringify({expr});}})()")
}

/// Mencari `query` tanpa membedakan huruf besar/kecil, menyorot seluruh hasil,
/// dan melompat ke hasil pertama. Query kosong membersihkan seluruh sorotan
/// dan mengembalikan `{"total":0,"current":0}`.
pub fn find(query: &str) -> String {
    if query.is_empty() {
        return clear();
    }
    with_runtime(&format!("window.__mbFind.find({})", js_string(query)))
}

/// Melangkah ke hasil berikutnya (`forward = true`) atau sebelumnya (`false`)
/// secara melingkar dan menggulirnya ke tengah layar.
pub fn step(forward: bool) -> String {
    let dir = if forward { "true" } else { "false" };
    format!(
        "(function(){{if(window.__mbFind)return JSON.stringify(window.__mbFind.step({dir}));\
         return JSON.stringify({{total:0,current:0}});}})()"
    )
}

/// Menghapus seluruh sorotan pencarian dan menormalisasi kembali node teks DOM.
pub fn clear() -> String {
    "(function(){if(window.__mbFind)return JSON.stringify(window.__mbFind.clear());\
     return JSON.stringify({total:0,current:0});})()"
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn find_empty_query_delegates_to_clear() {
        assert_eq!(find(""), clear());
        assert!(clear().contains("window.__mbFind.clear()"));
        assert!(clear().contains("{total:0,current:0}"));
    }

    #[test]
    fn find_embeds_runtime_and_escapes_special_characters() {
        let script = find("a\"b'c\\d\ne\u{2028}\u{2029}</script>");
        assert!(script.contains("if(!window.__mbFind)"));
        assert!(script.contains("TreeWalker"));
        assert!(script.contains("data-mb-overlay"));
        assert!(script.contains("data-mb-dev-overlay"));
        assert!(script.contains("CSS.highlights"));
        assert!(script.contains("data-mb-find"));
        assert!(script.contains(r#"window.__mbFind.find("a\"b'c\\d\ne\u2028\u2029</script>")"#));
        assert!(!script.contains('\u{2028}'));
        assert!(!script.contains('\u{2029}'));
    }

    #[test]
    fn step_generates_forward_and_backward_calls() {
        let next = step(true);
        let prev = step(false);
        assert!(next.contains("window.__mbFind.step(true)"));
        assert!(prev.contains("window.__mbFind.step(false)"));
        assert!(next.contains("{total:0,current:0}"));
        assert!(prev.contains("{total:0,current:0}"));
    }

    #[test]
    fn find_result_round_trips_json() {
        let parsed: FindResult = serde_json::from_str(r#"{"total":5,"current":2}"#).unwrap();
        assert_eq!(parsed, FindResult { total: 5, current: 2 });
        let zero: FindResult = serde_json::from_str(r#"{"total":0,"current":0}"#).unwrap();
        assert_eq!(zero, FindResult::default());
    }
}
