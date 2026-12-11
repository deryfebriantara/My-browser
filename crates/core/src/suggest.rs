//! Saran command bar / address bar dari tab terbuka, riwayat lokal, arsip,
//! dan perintah menu. Tidak ada yang dikirim ke luar: tidak ada saran dari
//! mesin pencari.

use crate::history::{History, HistoryEntry, display_url, split_host, visit_key};
use crate::omnibox::{Parsed, classify_input, search_url};
use crate::tabs::TabId;
use std::collections::HashMap;
use url::Url;

/// Jumlah baris paling banyak di command bar.
pub const MAX_ROWS: usize = 10;
/// Jumlah baris "Open Tabs" paling banyak.
pub const MAX_TAB_ROWS: usize = 3;
/// Jumlah baris "History" paling banyak.
pub const MAX_HISTORY_ROWS: usize = 5;
/// Jumlah baris "Archived" paling banyak.
pub const MAX_ARCHIVED_ROWS: usize = 2;
/// Jumlah baris "Commands" paling banyak.
pub const MAX_COMMAND_ROWS: usize = 3;
const DAY: u64 = 86_400;

/// Mode pembukaan command bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandBarMode {
    /// ⌘T atau "＋ New Tab": membuka tab baru; input kosong tidak menampilkan baris.
    NewTab,
    /// ⌘L atau klik alamat: menavigasi tab aktif (⌘Enter membuka tab baru).
    CurrentTab,
}

/// Kelompok baris hasil di command bar, sesuai urutan §8.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SuggestionSection {
    Default,
    OpenTabs,
    History,
    Archived,
    Commands,
    Search,
}

impl SuggestionSection {
    /// Label judul bagian di UI command bar (`None` untuk baris bawaan).
    pub const fn header(self) -> Option<&'static str> {
        match self {
            SuggestionSection::Default => None,
            SuggestionSection::OpenTabs => Some("Open Tabs"),
            SuggestionSection::History => Some("History"),
            SuggestionSection::Archived => Some("Archived"),
            SuggestionSection::Commands => Some("Commands"),
            SuggestionSection::Search => Some("Search"),
        }
    }
}

/// Tab terbuka yang bisa disarankan (punya URL).
pub struct TabCandidate<'a> {
    pub id: TabId,
    pub title: &'a str,
    pub url: &'a Url,
    pub space_name: &'a str,
    pub is_active_space: bool,
}

/// Tab yang diarsipkan di Space aktif (siap untuk Tahap 3).
pub struct ArchivedCandidate<'a> {
    pub title: &'a str,
    pub url: &'a Url,
}

/// Perintah menu atau perintah dinamis yang bisa dijalankan dari command bar.
pub struct CommandCandidate<'a> {
    pub id: usize,
    pub title: &'a str,
    pub shortcut: &'a str,
}

/// Masukan lengkap untuk membangun saran command bar.
pub struct CommandBarInput<'a> {
    pub mode: CommandBarMode,
    pub history: &'a History,
    pub tabs: &'a [TabCandidate<'a>],
    pub archived: &'a [ArchivedCandidate<'a>],
    pub commands: &'a [CommandCandidate<'a>],
    pub search_template: &'a str,
    pub allow_inline: bool,
    pub now: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SuggestionKind {
    /// Cari teks yang diketik di mesin pencari.
    Search,
    /// Buka teks yang diketik sebagai alamat.
    Url,
    /// Halaman dari riwayat.
    History,
    /// Pindah ke tab yang sudah terbuka.
    SwitchTab(TabId),
    /// Buka ulang tab yang diarsipkan di Space aktif.
    Archived,
    /// Jalankan perintah menu atau perintah dinamis berdasarkan id.
    Command(usize),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suggestion {
    pub section: SuggestionSection,
    pub kind: SuggestionKind,
    pub title: String,
    pub detail: String,
    /// Tujuan URL saat baris ini dipilih (`None` untuk `Command`).
    pub url: Option<Url>,
    /// Isi input saat baris ini disorot dengan tombol panah.
    pub fill: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Suggestions {
    /// Baris pertama adalah tindakan bawaan saat Enter ditekan.
    pub rows: Vec<Suggestion>,
    /// Lanjutan teks untuk dilengkapi inline. `Some("")` kalau teks yang
    /// diketik sudah lengkap.
    pub inline_tail: Option<String>,
}

/// Kandidat pelengkapan inline.
struct Inline {
    url: Url,
    title: String,
    fill: String,
    tail: String,
}

/// Saran untuk `input` (pembungkus ringkas tanpa arsip dan perintah).
pub fn suggest(
    input: &str,
    history: &History,
    tabs: &[TabCandidate<'_>],
    search_template: &str,
    allow_inline: bool,
    now: u64,
) -> Suggestions {
    suggest_command_bar(
        input,
        &CommandBarInput {
            mode: CommandBarMode::CurrentTab,
            history,
            tabs,
            archived: &[],
            commands: &[],
            search_template,
            allow_inline,
            now,
        },
    )
}

/// Saran command bar untuk `input`, dikelompokkan sesuai urutan §8 dan dibatasi
/// paling banyak `MAX_ROWS` (10) baris.
pub fn suggest_command_bar(input: &str, ctx: &CommandBarInput<'_>) -> Suggestions {
    let query = input.trim();
    if query.is_empty() {
        // Mode NewTab (dan input kosong di CurrentTab) tidak menampilkan baris.
        let _ = ctx.mode;
        return Suggestions::default();
    }
    let Some(parsed) = classify_input(query, ctx.search_template) else {
        return Suggestions::default();
    };
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    let prefix = normalized_prefix(query);
    let mut rows: Vec<Suggestion> = Vec::new();
    let mut keys: Vec<String> = Vec::new();
    let mut inline_tail = None;

    // 1. Baris bawaan.
    let inline = if ctx.allow_inline { inline_candidate(query, ctx.history, ctx.now) } else { None };
    let first = match inline {
        Some(c) => {
            inline_tail = Some(c.tail);
            Suggestion {
                section: SuggestionSection::Default,
                kind: SuggestionKind::History,
                detail: display_url(c.url.as_str()),
                title: c.title,
                fill: c.fill,
                url: Some(c.url),
            }
        }
        None => match &parsed {
            Parsed::Url(url) => {
                let display = display_url(url.as_str());
                Suggestion {
                    section: SuggestionSection::Default,
                    kind: SuggestionKind::Url,
                    title: format!("Open {display}"),
                    detail: String::new(),
                    url: Some(url.clone()),
                    fill: query.to_string(),
                }
            }
            Parsed::Search(url) => search_row(SuggestionSection::Default, query, url, ctx.search_template),
        },
    };
    let first_is_search = first.kind == SuggestionKind::Search;
    if let Some(key) = first.url.as_ref().and_then(visit_key) {
        keys.push(key);
    }
    rows.push(first);

    // Cadangkan 1 slot untuk baris Search di bagian akhir kalau baris bawaan bukan Search.
    let trailing_search = (!first_is_search).then(|| search_url(query, ctx.search_template)).flatten();
    let content_cap = MAX_ROWS - usize::from(trailing_search.is_some());

    // 2. Open Tabs (paling banyak 3): Space aktif lebih dulu, lalu Space lain.
    let mut tab_matches: Vec<(bool, u8, usize, &TabCandidate<'_>)> = ctx
        .tabs
        .iter()
        .enumerate()
        .filter_map(|(i, t)| {
            let tier = match_tier(&words, &prefix, t.url.as_str(), t.title);
            (tier > 0).then_some((t.is_active_space, tier, i, t))
        })
        .collect();
    tab_matches.sort_by_key(|(active, tier, i, _)| (std::cmp::Reverse(*active), std::cmp::Reverse(*tier), *i));
    let tab_limit = MAX_TAB_ROWS.min(content_cap.saturating_sub(rows.len()));
    for (_, _, _, tab) in tab_matches.into_iter().take(tab_limit) {
        let display = display_url(tab.url.as_str());
        let detail = if tab.is_active_space || tab.space_name.is_empty() {
            display.clone()
        } else {
            format!("{} · {display}", tab.space_name)
        };
        rows.push(Suggestion {
            section: SuggestionSection::OpenTabs,
            kind: SuggestionKind::SwitchTab(tab.id),
            title: if tab.title.trim().is_empty() { display } else { tab.title.to_string() },
            detail,
            url: Some(tab.url.clone()),
            fill: tab.url.to_string(),
        });
        if let Some(key) = visit_key(tab.url) {
            keys.push(key);
        }
    }

    // 3. History Space aktif (paling banyak 5).
    let mut scored: Vec<(f64, &HistoryEntry)> = ctx
        .history
        .entries()
        .iter()
        .filter_map(|e| {
            let tier = match_tier(&words, &prefix, &e.url, &e.title);
            (tier > 0).then(|| (f64::from(tier) * (1.0 + (1.0 + frecency(e, ctx.now)).ln()), e))
        })
        .collect();
    scored.sort_by(|(sa, a), (sb, b)| {
        sb.total_cmp(sa).then(b.last_visit.cmp(&a.last_visit)).then(a.url.len().cmp(&b.url.len()))
    });
    let mut history_added = 0usize;
    for (_, entry) in scored {
        if history_added >= MAX_HISTORY_ROWS || rows.len() >= content_cap {
            break;
        }
        if keys.contains(&entry.url) {
            continue;
        }
        let Ok(url) = Url::parse(&entry.url) else { continue };
        let display = display_url(&entry.url);
        rows.push(Suggestion {
            section: SuggestionSection::History,
            kind: SuggestionKind::History,
            title: if entry.title.is_empty() { display.clone() } else { entry.title.clone() },
            detail: display,
            url: Some(url),
            fill: entry.url.clone(),
        });
        keys.push(entry.url.clone());
        history_added += 1;
    }

    // 4. Archived di Space aktif (paling banyak 2).
    if !ctx.archived.is_empty() && rows.len() < content_cap {
        let mut archived_matches: Vec<(u8, usize, &ArchivedCandidate<'_>)> = ctx
            .archived
            .iter()
            .enumerate()
            .filter_map(|(i, a)| {
                let tier = match_tier(&words, &prefix, a.url.as_str(), a.title);
                (tier > 0).then_some((tier, i, a))
            })
            .collect();
        archived_matches.sort_by_key(|(tier, i, _)| (std::cmp::Reverse(*tier), *i));
        let mut archived_added = 0usize;
        for (_, _, arch) in archived_matches {
            if archived_added >= MAX_ARCHIVED_ROWS || rows.len() >= content_cap {
                break;
            }
            let key = visit_key(arch.url);
            if key.as_ref().is_some_and(|k| keys.contains(k)) {
                continue;
            }
            let display = display_url(arch.url.as_str());
            rows.push(Suggestion {
                section: SuggestionSection::Archived,
                kind: SuggestionKind::Archived,
                title: if arch.title.trim().is_empty() { display.clone() } else { arch.title.to_string() },
                detail: display,
                url: Some(arch.url.clone()),
                fill: arch.url.to_string(),
            });
            if let Some(key) = key {
                keys.push(key);
            }
            archived_added += 1;
        }
    }

    // 5. Commands (paling banyak 3): pencocokan awalan kata pada judul.
    if !ctx.commands.is_empty() && rows.len() < content_cap {
        let query_joined = words.join(" ");
        let mut cmd_matches: Vec<(u8, usize, &CommandCandidate<'_>)> = ctx
            .commands
            .iter()
            .enumerate()
            .filter_map(|(i, c)| {
                let tier = command_match_tier(&words, &query_joined, c.title);
                (tier > 0).then_some((tier, i, c))
            })
            .collect();
        cmd_matches.sort_by_key(|(tier, i, _)| (std::cmp::Reverse(*tier), *i));
        let cmd_limit = MAX_COMMAND_ROWS.min(content_cap.saturating_sub(rows.len()));
        for (_, _, cmd) in cmd_matches.into_iter().take(cmd_limit) {
            rows.push(Suggestion {
                section: SuggestionSection::Commands,
                kind: SuggestionKind::Command(cmd.id),
                title: cmd.title.to_string(),
                detail: cmd.shortcut.to_string(),
                url: None,
                fill: cmd.title.to_string(),
            });
        }
    }

    // 6. Pencarian selalu tersedia sebagai baris terakhir bila baris bawaan bukan Search.
    if let Some(url) = trailing_search {
        rows.push(search_row(SuggestionSection::Search, query, &url, ctx.search_template));
    }
    Suggestions { rows, inline_tail }
}

/// Peringkat kecocokan perintah berdasarkan awalan kata (tanpa membedakan huruf besar/kecil):
/// setiap kata pada query harus cocok dengan awalan salah satu kata di `title`.
/// 3: judul diawali seluruh query, 2: judul diawali kata pertama, 1: cocok di kata mana saja, 0: tidak cocok.
fn command_match_tier(words: &[String], query_joined: &str, title: &str) -> u8 {
    if words.is_empty() || title.trim().is_empty() {
        return 0;
    }
    for word in words {
        if word_match(title, word) != Some(true) {
            return 0;
        }
    }
    let lower = title.to_lowercase();
    if lower.starts_with(query_joined) {
        3
    } else if lower.starts_with(&words[0]) {
        2
    } else {
        1
    }
}

fn search_row(section: SuggestionSection, query: &str, url: &Url, template: &str) -> Suggestion {
    let engine = Url::parse(&template.replace("{}", ""))
        .ok()
        .and_then(|u| u.host_str().map(|h| h.strip_prefix("www.").unwrap_or(h).to_string()))
        .unwrap_or_default();
    Suggestion {
        section,
        kind: SuggestionKind::Search,
        title: format!("Search “{query}”"),
        detail: engine,
        url: Some(url.clone()),
        fill: query.to_string(),
    }
}

/// Query tanpa skema dan `www.`, huruf kecil.
fn normalized_prefix(query: &str) -> String {
    let lower = query.to_lowercase();
    let rest = lower.strip_prefix("https://").or_else(|| lower.strip_prefix("http://")).unwrap_or(&lower);
    rest.strip_prefix("www.").unwrap_or(rest).to_string()
}

/// Di mana `word` (huruf kecil) muncul di `hay` tanpa membedakan huruf besar:
/// `Some(true)` kalau ada yang di awal kata, `Some(false)` kalau hanya di
/// tengah kata, `None` kalau tidak ada. Kata ASCII dicocokkan tanpa alokasi,
/// karena fungsi ini dipanggil untuk setiap entri riwayat di setiap ketikan.
fn word_match(hay: &str, word: &str) -> Option<bool> {
    let at_word_start = |hay: &str, i: usize| hay[..i].chars().next_back().is_none_or(|c| !c.is_alphanumeric());
    if !word.is_ascii() {
        let lower = hay.to_lowercase();
        let mut found = None;
        for (i, _) in lower.match_indices(word) {
            if at_word_start(&lower, i) {
                return Some(true);
            }
            found = Some(false);
        }
        return found;
    }
    let (h, w) = (hay.as_bytes(), word.as_bytes());
    if w.is_empty() || w.len() > h.len() {
        return None;
    }
    let mut found = None;
    for i in 0..=h.len() - w.len() {
        // Byte pertama yang cocok dengan huruf ASCII selalu awal karakter.
        if h[i..i + w.len()].eq_ignore_ascii_case(w) {
            if at_word_start(hay, i) {
                return Some(true);
            }
            found = Some(false);
        }
    }
    found
}

/// `text` diawali `prefix` (huruf kecil ASCII) tanpa membedakan huruf besar.
fn starts_ci(text: &str, prefix: &str) -> bool {
    text.len() >= prefix.len() && text.as_bytes()[..prefix.len()].eq_ignore_ascii_case(prefix.as_bytes())
}

/// Seberapa cocok satu halaman: 4 awal host, 3 awal URL, 2 semua kata di awal
/// kata, 1 semua kata muncul (kata pendek tetap harus di awal kata), 0 tidak cocok.
fn match_tier(words: &[String], prefix: &str, url: &str, title: &str) -> u8 {
    if words.is_empty() {
        return 0;
    }
    if prefix.is_ascii() && !prefix.contains(char::is_whitespace) {
        let (host, rest) = split_host(url);
        if starts_ci(host, prefix) {
            return 4;
        }
        // Awal alamat tanpa skema: host lengkap lalu awal path.
        if prefix.len() > host.len() && starts_ci(prefix, host) && starts_ci(rest, &prefix[host.len()..]) {
            return 3;
        }
    }
    let mut tier = 2;
    for word in words {
        match (word_match(title, word), word_match(url, word)) {
            (Some(true), _) | (_, Some(true)) => {}
            (Some(false), _) | (_, Some(false)) if word.chars().count() >= 3 => tier = 1,
            _ => return 0,
        }
    }
    tier
}

/// Gabungan seberapa sering dan seberapa baru halaman dibuka. Alamat yang
/// diketik bernilai lebih.
fn frecency(entry: &HistoryEntry, now: u64) -> f64 {
    let age = now.saturating_sub(entry.last_visit);
    let decay = match age {
        a if a <= 4 * DAY => 1.0,
        a if a <= 14 * DAY => 0.7,
        a if a <= 31 * DAY => 0.5,
        _ => 0.3,
    };
    (f64::from(entry.visit_count) + 3.0 * f64::from(entry.typed_count)) * decay
}

/// Kandidat pelengkapan inline: hanya awal host (atau awal alamat lengkap
/// kalau query berisi `/`), dari halaman yang pernah diketik atau sering
/// dikunjungi. Ekornya ditempel ke teks asli pengguna.
fn inline_candidate(query: &str, history: &History, now: u64) -> Option<Inline> {
    if !query.is_ascii() || query.contains(char::is_whitespace) {
        return None;
    }
    let lower = query.to_ascii_lowercase();
    let (scheme, rest) = if let Some(rest) = lower.strip_prefix("https://") {
        (Some("https"), rest)
    } else if let Some(rest) = lower.strip_prefix("http://") {
        (Some("http"), rest)
    } else {
        (None, lower.as_str())
    };
    let nq = rest.strip_prefix("www.").unwrap_or(rest);
    if nq.is_empty() {
        return None;
    }
    let scheme_ok =
        |e: &HistoryEntry| scheme.is_none_or(|s| e.url.strip_prefix(s).is_some_and(|r| r.starts_with("://")));

    if nq.contains('/') {
        // Tahap alamat: hanya halaman yang pernah diketik.
        let best = history
            .entries()
            .iter()
            .filter(|e| e.typed_count >= 1 && scheme_ok(e))
            .filter(|e| display_url(&e.url).to_ascii_lowercase().starts_with(nq))
            .max_by(|a, b| frecency(a, now).total_cmp(&frecency(b, now)))?;
        let fill = display_url(&best.url);
        let tail = fill.get(nq.len()..)?.to_string();
        let title = if best.title.is_empty() { fill.clone() } else { best.title.clone() };
        return Some(Inline { url: Url::parse(&best.url).ok()?, title, fill, tail });
    }

    // Tahap host: kelompokkan per host.
    struct HostScore<'a> {
        host: String,
        typed: u32,
        visits: u32,
        score: f64,
        root: Option<&'a HistoryEntry>,
        sample: &'a HistoryEntry,
    }
    let mut hosts: Vec<HostScore> = Vec::new();
    let mut index: HashMap<&str, usize> = HashMap::new();
    for entry in history.entries().iter().filter(|e| scheme_ok(e)) {
        let (host, rest) = split_host(&entry.url);
        if !starts_ci(host, nq) {
            continue;
        }
        let i = *index.entry(host).or_insert_with(|| {
            let host = host.to_ascii_lowercase();
            hosts.push(HostScore { host, typed: 0, visits: 0, score: 0.0, root: None, sample: entry });
            hosts.len() - 1
        });
        let h = &mut hosts[i];
        h.typed += entry.typed_count;
        h.visits += entry.visit_count;
        h.score += frecency(entry, now);
        let is_root = rest == "/" || rest.is_empty();
        if is_root && h.root.is_none_or(|r| !r.url.starts_with("https://") && entry.url.starts_with("https://")) {
            h.root = Some(entry);
        }
    }
    let best = hosts
        .into_iter()
        .filter(|h| h.typed >= 1 || h.visits >= 3)
        .max_by(|a, b| a.score.total_cmp(&b.score).then(b.host.len().cmp(&a.host.len())))?;
    let (url, title) = match best.root {
        Some(root) => (Url::parse(&root.url).ok()?, root.title.clone()),
        None => {
            // Halaman depan belum pernah dibuka: bangun dari halaman lain di host itu.
            let sample = Url::parse(&best.sample.url).ok()?;
            let mut root = sample.clone();
            root.set_path("/");
            root.set_query(None);
            (root, String::new())
        }
    };
    let tail = best.host.get(nq.len()..)?.to_string();
    let title = if title.is_empty() { best.host.clone() } else { title };
    Some(Inline { url, title, fill: best.host, tail })
}

#[cfg(test)]
mod tests {
    use super::*;

    const G: &str = "https://www.google.com/search?q={}";
    const NOW: u64 = 1_790_000_000;

    fn history(entries: &[(&str, &str, u32, u32, u64)]) -> History {
        let mut h = History::new();
        // Dicatat dari yang paling lama supaya urutan terbaru dulu terjaga.
        let mut list = entries.to_vec();
        list.sort_by_key(|e| std::cmp::Reverse(e.4));
        for &(url, title, visits, typed, age_days) in list.iter() {
            for i in 0..visits {
                h.record(url, title, i < typed, NOW - age_days * DAY);
            }
        }
        h
    }

    fn run(input: &str, h: &History) -> Suggestions {
        suggest(input, h, &[], G, true, NOW)
    }

    fn titles(s: &Suggestions) -> Vec<&str> {
        s.rows.iter().map(|r| r.title.as_str()).collect()
    }

    #[test]
    fn blank_input_gives_nothing() {
        assert_eq!(run("   ", &History::new()), Suggestions::default());
        let h = history(&[("https://example.com/", "Example", 2, 2, 0)]);
        let url = Url::parse("https://example.com/").unwrap();
        let tabs =
            [TabCandidate { id: TabId(1), title: "Example", url: &url, space_name: "Personal", is_active_space: true }];
        let cmds = [CommandCandidate { id: 0, title: "New Tab", shortcut: "⌘T" }];
        let empty = suggest_command_bar(
            "   ",
            &CommandBarInput {
                mode: CommandBarMode::NewTab,
                history: &h,
                tabs: &tabs,
                archived: &[],
                commands: &cmds,
                search_template: G,
                allow_inline: true,
                now: NOW,
            },
        );
        assert_eq!(empty, Suggestions::default());
        let empty_zero = suggest_command_bar(
            "",
            &CommandBarInput {
                mode: CommandBarMode::NewTab,
                history: &h,
                tabs: &tabs,
                archived: &[],
                commands: &cmds,
                search_template: G,
                allow_inline: true,
                now: NOW,
            },
        );
        assert_eq!(empty_zero, Suggestions::default());
    }

    #[test]
    fn words_give_search_first() {
        let s = run("resep nasi", &History::new());
        assert_eq!(s.rows.len(), 1);
        assert_eq!(s.rows[0].section, SuggestionSection::Default);
        assert_eq!(s.rows[0].kind, SuggestionKind::Search);
        assert_eq!(s.rows[0].title, "Search “resep nasi”");
        assert_eq!(s.rows[0].detail, "google.com");
        assert_eq!(s.rows[0].url.as_ref().unwrap().as_str(), "https://www.google.com/search?q=resep+nasi");
        assert_eq!(s.inline_tail, None);
    }

    #[test]
    fn address_without_history_gives_url_then_search() {
        let s = run("example.com/foo", &History::new());
        assert_eq!(s.rows[0].section, SuggestionSection::Default);
        assert_eq!(s.rows[0].kind, SuggestionKind::Url);
        assert_eq!(s.rows[0].title, "Open example.com/foo");
        assert_eq!(s.rows[0].url.as_ref().unwrap().as_str(), "https://example.com/foo");
        assert_eq!(s.rows.last().unwrap().section, SuggestionSection::Search);
        assert_eq!(s.rows.last().unwrap().kind, SuggestionKind::Search);
    }

    #[test]
    fn inline_completes_typed_host_keeping_user_text() {
        let h = history(&[("https://www.youtube.com/", "YouTube", 2, 2, 0)]);
        for input in ["you", "YOU", "https://www.you", "www.you"] {
            let s = run(input, &h);
            assert_eq!(s.inline_tail.as_deref(), Some("tube.com"), "{input}");
            assert_eq!(s.rows[0].section, SuggestionSection::Default);
            assert_eq!(s.rows[0].kind, SuggestionKind::History);
            assert_eq!(s.rows[0].url.as_ref().unwrap().as_str(), "https://www.youtube.com/");
            assert_eq!(s.rows[0].title, "YouTube");
        }
    }

    #[test]
    fn no_inline_when_disallowed_but_row_still_shown() {
        let h = history(&[("https://www.youtube.com/", "YouTube", 2, 2, 0)]);
        let s = suggest("you", &h, &[], G, false, NOW);
        assert_eq!(s.inline_tail, None);
        assert_eq!(s.rows[0].kind, SuggestionKind::Search);
        assert!(titles(&s).contains(&"YouTube"));
    }

    #[test]
    fn inline_builds_root_from_other_pages_of_host() {
        let h = history(&[("https://github.com/a/b", "repo", 1, 1, 0)]);
        let s = run("git", &h);
        assert_eq!(s.inline_tail.as_deref(), Some("hub.com"));
        assert_eq!(s.rows[0].url.as_ref().unwrap().as_str(), "https://github.com/");
    }

    #[test]
    fn host_visited_once_by_link_is_not_inlined() {
        let h = history(&[("https://ubuntu.com/download", "Download Ubuntu", 1, 0, 0)]);
        let s = run("ubu", &h);
        assert_eq!(s.inline_tail, None);
        assert!(titles(&s).contains(&"Download Ubuntu"));
        let h = history(&[("https://ubuntu.com/download", "Download Ubuntu", 3, 0, 0)]);
        assert_eq!(run("ubu", &h).inline_tail.as_deref(), Some("ntu.com"), "sering dikunjungi");
    }

    #[test]
    fn path_stage_completes_typed_address() {
        let h = history(&[("https://github.com/servo/servo", "Servo", 1, 1, 0)]);
        assert_eq!(run("github.com/serv", &h).inline_tail.as_deref(), Some("o/servo"));
        let h = history(&[("https://github.com/servo/servo", "Servo", 5, 0, 0)]);
        assert_eq!(run("github.com/serv", &h).inline_tail, None, "tahap alamat hanya yang pernah diketik");
    }

    #[test]
    fn non_ascii_query_is_not_inlined() {
        let h = history(&[("https://café.example/", "Kafe", 3, 3, 0)]);
        assert_eq!(run("caf\u{e9}", &h).inline_tail, None);
    }

    #[test]
    fn title_words_match() {
        let h = history(&[("https://resep.com/123", "Resep Nasi Goreng Spesial", 1, 0, 0)]);
        assert!(titles(&run("nasi goreng", &h)).contains(&"Resep Nasi Goreng Spesial"));
    }

    #[test]
    fn short_words_must_start_a_word() {
        let h =
            history(&[("https://www.youtube.com/", "YouTube", 1, 0, 0), ("https://ubuntu.com/", "Ubuntu", 1, 0, 0)]);
        let t = run("ub", &h);
        assert!(titles(&t).contains(&"Ubuntu"));
        assert!(!titles(&t).contains(&"YouTube"));
    }

    #[test]
    fn typed_and_recent_rank_higher() {
        let h = history(&[
            ("https://berita.com/lama", "Berita lama", 3, 0, 60),
            ("https://berita.com/baru", "Berita baru", 3, 0, 1),
            ("https://berita.com/ketik", "Berita ketik", 1, 1, 1),
        ]);
        let s = suggest("berita", &h, &[], G, false, NOW);
        let t = titles(&s);
        let pos = |x: &str| t.iter().position(|y| *y == x).unwrap();
        assert!(pos("Berita ketik") < pos("Berita lama"));
        assert!(pos("Berita baru") < pos("Berita lama"));
    }

    #[test]
    fn open_tab_suggested_before_history_without_duplicate() {
        let h = history(&[("https://docs.rs/url", "url - Rust", 2, 0, 0)]);
        let url = Url::parse("https://docs.rs/url").unwrap();
        let tabs = [TabCandidate {
            id: TabId(7),
            title: "url - Rust",
            url: &url,
            space_name: "Personal",
            is_active_space: true,
        }];
        let s = suggest("url rust", &h, &tabs, G, true, NOW);
        assert_eq!(s.rows[0].section, SuggestionSection::Default);
        assert_eq!(s.rows[0].kind, SuggestionKind::Search);
        assert_eq!(s.rows[1].section, SuggestionSection::OpenTabs);
        assert_eq!(s.rows[1].kind, SuggestionKind::SwitchTab(TabId(7)));
        assert_eq!(s.rows[1].detail, "docs.rs/url");
        assert_eq!(s.rows.iter().filter(|r| r.url.as_ref() == Some(&url)).count(), 1);
    }

    #[test]
    fn history_capped_at_five_and_search_last_for_url() {
        let entries: Vec<(String, String)> =
            (0..20).map(|i| (format!("https://belajar{i}.com/"), format!("Belajar {i}"))).collect();
        let list: Vec<(&str, &str, u32, u32, u64)> =
            entries.iter().map(|(u, t)| (u.as_str(), t.as_str(), 1, 0, 0)).collect();
        let s = suggest("belajar", &history(&list), &[], G, false, NOW);
        assert_eq!(s.rows.len(), 1 + MAX_HISTORY_ROWS);
        assert_eq!(s.rows[0].kind, SuggestionKind::Search);
        assert_eq!(s.rows.iter().filter(|r| r.section == SuggestionSection::History).count(), MAX_HISTORY_ROWS);

        let pages: Vec<(String, String)> =
            (0..20).map(|i| (format!("https://belajar.com/bab{i}"), format!("Bab {i}"))).collect();
        let list: Vec<(&str, &str, u32, u32, u64)> =
            pages.iter().map(|(u, t)| (u.as_str(), t.as_str(), 1, 0, 0)).collect();
        let s = suggest("belajar.com", &history(&list), &[], G, false, NOW);
        assert_eq!(s.rows.len(), 1 + MAX_HISTORY_ROWS + 1);
        assert_eq!(s.rows[0].kind, SuggestionKind::Url);
        assert_eq!(s.rows.last().unwrap().section, SuggestionSection::Search);
        assert_eq!(s.rows.last().unwrap().kind, SuggestionKind::Search);
    }

    #[test]
    fn command_bar_section_order_and_all_sections_present() {
        let tab_url = Url::parse("https://rust-lang.org/learn").unwrap();
        let arch_url = Url::parse("https://rust-lang.org/archived").unwrap();
        let h = history(&[
            ("https://rust-lang.org/", "Rust Home", 3, 3, 0),
            ("https://rust-lang.org/tools", "Rust Tools", 2, 0, 1),
        ]);
        let tabs = [TabCandidate {
            id: TabId(11),
            title: "Learn Rust",
            url: &tab_url,
            space_name: "Personal",
            is_active_space: true,
        }];
        let archived = [ArchivedCandidate { title: "Rust Archived", url: &arch_url }];
        let commands = [CommandCandidate { id: 42, title: "Rust Docs", shortcut: "⌘D" }];

        let s = suggest_command_bar(
            "rust",
            &CommandBarInput {
                mode: CommandBarMode::NewTab,
                history: &h,
                tabs: &tabs,
                archived: &archived,
                commands: &commands,
                search_template: G,
                allow_inline: true,
                now: NOW,
            },
        );
        let sections: Vec<SuggestionSection> = s.rows.iter().map(|r| r.section).collect();
        assert_eq!(
            sections,
            vec![
                SuggestionSection::Default,
                SuggestionSection::OpenTabs,
                SuggestionSection::History,
                SuggestionSection::Archived,
                SuggestionSection::Commands,
                SuggestionSection::Search,
            ]
        );
        assert_eq!(s.rows[0].kind, SuggestionKind::History);
        assert_eq!(s.rows[1].kind, SuggestionKind::SwitchTab(TabId(11)));
        assert_eq!(s.rows[2].kind, SuggestionKind::History);
        assert_eq!(s.rows[3].kind, SuggestionKind::Archived);
        assert_eq!(s.rows[4].kind, SuggestionKind::Command(42));
        assert_eq!(s.rows[4].detail, "⌘D");
        assert_eq!(s.rows[4].url, None);
        assert_eq!(s.rows[5].kind, SuggestionKind::Search);
    }

    #[test]
    fn command_bar_total_cap_ten_and_per_section_caps() {
        let tab_urls: Vec<Url> =
            (0..5).map(|i| Url::parse(&format!("https://alpha.example/tab{i}")).unwrap()).collect();
        let tabs: Vec<TabCandidate<'_>> = tab_urls
            .iter()
            .enumerate()
            .map(|(i, url)| TabCandidate {
                id: TabId(i as u64 + 1),
                title: "Alpha Tab",
                url,
                space_name: "Personal",
                is_active_space: true,
            })
            .collect();
        let arch_urls: Vec<Url> =
            (0..4).map(|i| Url::parse(&format!("https://alpha.example/arch{i}")).unwrap()).collect();
        let archived: Vec<ArchivedCandidate<'_>> =
            arch_urls.iter().map(|url| ArchivedCandidate { title: "Alpha Archived", url }).collect();
        let commands = [
            CommandCandidate { id: 1, title: "Alpha One", shortcut: "⌘1" },
            CommandCandidate { id: 2, title: "Alpha Two", shortcut: "⌘2" },
            CommandCandidate { id: 3, title: "Alpha Three", shortcut: "⌘3" },
            CommandCandidate { id: 4, title: "Alpha Four", shortcut: "⌘4" },
        ];
        let h_entries: Vec<(String, String)> =
            (0..8).map(|i| (format!("https://alpha.example/h{i}"), format!("Alpha Hist {i}"))).collect();
        let h_list: Vec<(&str, &str, u32, u32, u64)> =
            h_entries.iter().map(|(u, t)| (u.as_str(), t.as_str(), 1, 0, 0)).collect();
        let h = history(&h_list);

        // Semua bagian penuh + baris bawaan URL: total tetap <= 10 dan Search tetap di akhir.
        let full = suggest_command_bar(
            "alpha.example",
            &CommandBarInput {
                mode: CommandBarMode::CurrentTab,
                history: &h,
                tabs: &tabs,
                archived: &archived,
                commands: &commands,
                search_template: G,
                allow_inline: false,
                now: NOW,
            },
        );
        assert_eq!(full.rows.len(), MAX_ROWS);
        assert_eq!(full.rows[0].section, SuggestionSection::Default);
        assert_eq!(full.rows.iter().filter(|r| r.section == SuggestionSection::OpenTabs).count(), MAX_TAB_ROWS);
        assert_eq!(full.rows.iter().filter(|r| r.section == SuggestionSection::History).count(), MAX_HISTORY_ROWS);
        assert_eq!(full.rows.last().unwrap().section, SuggestionSection::Search);

        // Periksa batas Archived (maks 2) dan Commands (maks 3) saat tidak penuh oleh bagian lain.
        let empty_h = History::new();
        let arch_cmd = suggest_command_bar(
            "alpha",
            &CommandBarInput {
                mode: CommandBarMode::NewTab,
                history: &empty_h,
                tabs: &[],
                archived: &archived,
                commands: &commands,
                search_template: G,
                allow_inline: false,
                now: NOW,
            },
        );
        assert!(arch_cmd.rows.len() <= MAX_ROWS);
        assert_eq!(
            arch_cmd.rows.iter().filter(|r| r.section == SuggestionSection::Archived).count(),
            MAX_ARCHIVED_ROWS
        );
        assert_eq!(arch_cmd.rows.iter().filter(|r| r.section == SuggestionSection::Commands).count(), MAX_COMMAND_ROWS);
    }

    #[test]
    fn open_tabs_rank_current_space_first_and_show_other_space_detail() {
        let work_host = Url::parse("https://docs.example/api").unwrap();
        let work_title = Url::parse("https://other.example/notes").unwrap();
        let personal_title = Url::parse("https://personal.example/page").unwrap();
        // Tab di Work cocok di awal host (tier 4), tab di Personal hanya cocok di judul (tier 2),
        // tetapi tab Space aktif tetap harus muncul lebih dulu.
        let tabs = [
            TabCandidate {
                id: TabId(1),
                title: "API Reference",
                url: &work_host,
                space_name: "Work",
                is_active_space: false,
            },
            TabCandidate {
                id: TabId(2),
                title: "Docs Notes",
                url: &work_title,
                space_name: "Work",
                is_active_space: false,
            },
            TabCandidate {
                id: TabId(3),
                title: "Personal Docs",
                url: &personal_title,
                space_name: "Personal",
                is_active_space: true,
            },
        ];
        let s = suggest("docs", &History::new(), &tabs, G, false, NOW);
        let tab_rows: Vec<&Suggestion> = s.rows.iter().filter(|r| r.section == SuggestionSection::OpenTabs).collect();
        assert_eq!(tab_rows.len(), 3);
        assert_eq!(tab_rows[0].kind, SuggestionKind::SwitchTab(TabId(3)));
        assert_eq!(tab_rows[0].detail, "personal.example/page");
        assert_eq!(tab_rows[1].kind, SuggestionKind::SwitchTab(TabId(1)));
        assert_eq!(tab_rows[1].detail, "Work · docs.example/api");
        assert_eq!(tab_rows[2].kind, SuggestionKind::SwitchTab(TabId(2)));
        assert_eq!(tab_rows[2].detail, "Work · other.example/notes");
    }

    #[test]
    fn command_word_prefix_matching_and_ranking() {
        let commands = [
            CommandCandidate { id: 1, title: "Open Link in New Tab", shortcut: "" },
            CommandCandidate { id: 2, title: "New Space…", shortcut: "" },
            CommandCandidate { id: 3, title: "Switch to Space Work", shortcut: "⌃2" },
            CommandCandidate { id: 4, title: "Toggle Sidebar", shortcut: "⌘S" },
            CommandCandidate { id: 5, title: "Reopen Closed Tab", shortcut: "⇧⌘T" },
        ];
        let run_cmds = |q: &str| {
            suggest_command_bar(
                q,
                &CommandBarInput {
                    mode: CommandBarMode::NewTab,
                    history: &History::new(),
                    tabs: &[],
                    archived: &[],
                    commands: &commands,
                    search_template: G,
                    allow_inline: false,
                    now: NOW,
                },
            )
            .rows
            .into_iter()
            .filter(|r| r.section == SuggestionSection::Commands)
            .collect::<Vec<_>>()
        };

        // Multi-kata prefix tanpa peduli huruf besar/kecil.
        let r = run_cmds("sw WORK");
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].kind, SuggestionKind::Command(3));
        assert_eq!(r[0].title, "Switch to Space Work");
        assert_eq!(r[0].detail, "⌃2");
        assert_eq!(r[0].url, None);

        // Urutan kata bebas selama tiap kata cocok di awal kata judul.
        let r = run_cmds("side tog");
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].kind, SuggestionKind::Command(4));
        assert_eq!(r[0].detail, "⌘S");

        // Potongan di tengah kata TIDAK boleh cocok ("pace" dalam "Space", "ide" dalam "Sidebar").
        assert!(run_cmds("pace").is_empty());
        assert!(run_cmds("ide").is_empty());

        // Jika satu kata saja tidak cocok, perintah tidak masuk.
        assert!(run_cmds("new unknown").is_empty());

        // Judul yang diawali query berperingkat di atas kecocokan kata belakang.
        let r = run_cmds("new");
        assert_eq!(r.len(), 2);
        assert_eq!(r[0].kind, SuggestionKind::Command(2));
        assert_eq!(r[1].kind, SuggestionKind::Command(1));
    }

    #[test]
    fn archived_deduplicates_against_open_tabs_and_history() {
        let u1 = Url::parse("https://example.com/one").unwrap();
        let u2 = Url::parse("https://example.com/two").unwrap();
        let h = history(&[("https://example.com/one", "Example One", 1, 0, 0)]);
        let archived = [
            ArchivedCandidate { title: "Example One", url: &u1 },
            ArchivedCandidate { title: "Example Two", url: &u2 },
        ];
        let s = suggest_command_bar(
            "example",
            &CommandBarInput {
                mode: CommandBarMode::NewTab,
                history: &h,
                tabs: &[],
                archived: &archived,
                commands: &[],
                search_template: G,
                allow_inline: false,
                now: NOW,
            },
        );
        let arch_rows: Vec<&Suggestion> = s.rows.iter().filter(|r| r.section == SuggestionSection::Archived).collect();
        assert_eq!(arch_rows.len(), 1);
        assert_eq!(arch_rows[0].title, "Example Two");
    }

    #[test]
    fn complete_host_gives_empty_tail() {
        let h = history(&[("https://www.youtube.com/", "YouTube", 2, 2, 0)]);
        let s = run("youtube.com", &h);
        assert_eq!(s.inline_tail.as_deref(), Some(""));
        assert_eq!(s.rows[0].kind, SuggestionKind::History);
    }

    #[test]
    fn localhost_port_completes() {
        let h = history(&[("http://localhost:5173/", "Vite", 1, 1, 0)]);
        assert_eq!(run("localhost:51", &h).inline_tail.as_deref(), Some("73"));
    }

    #[test]
    fn fill_is_full_url_for_pages_and_query_for_search() {
        let h = history(&[("https://docs.rs/url", "url - Rust", 1, 0, 0)]);
        let s = suggest("url", &h, &[], G, false, NOW);
        assert_eq!(s.rows[0].fill, "url");
        assert_eq!(s.rows[1].fill, "https://docs.rs/url");
    }

    #[test]
    #[ignore = "ukur dengan: cargo test --release -p my-browser-core suggest_10k -- --ignored --nocapture"]
    fn suggest_10k_is_fast() {
        let mut h = History::new();
        for i in 0..10_000u64 {
            h.record(
                &format!("https://situs{i}.example.com/halaman/{i}?q=x"),
                &format!("Judul halaman nomor {i}"),
                i % 7 == 0,
                NOW - i * 60,
            );
        }
        let start = std::time::Instant::now();
        let mut rows = 0;
        for q in ["s", "si", "sit", "situ", "situs", "situs1", "situs12", "judul halaman", "nomor 99", "example"] {
            rows += suggest(q, &h, &[], G, true, NOW).rows.len();
        }
        let per = start.elapsed() / 10;
        println!("rata-rata per ketikan: {per:?} ({rows} baris)");
        assert!(per < std::time::Duration::from_millis(5), "{per:?}");
    }
}
