//! Riwayat dan saran address bar milik `Browser` (per Space): akses riwayat
//! untuk UI, MCP, dan jendela Riwayat, serta membuka saran.

use super::{Browser, UiChange};
use crate::engine::Engine;
use crate::history::{History, HistoryEntry};
use crate::spaces_file::SpaceMeta;
use crate::suggest::{
    ArchivedCandidate, CommandBarInput, CommandBarMode, CommandCandidate, Suggestion, SuggestionKind, Suggestions,
    TabCandidate, suggest, suggest_command_bar,
};
use crate::tabs::TabId;
use std::time::Instant;

/// Satu hasil pencarian riwayat lintas Space: `(nama_space, entri)`.
pub type SpaceHistoryHit<'a> = (&'a str, &'a HistoryEntry);

impl<E: Engine> Browser<E> {
    /// Mengganti jam dinding riwayat (untuk test).
    pub fn set_clock(&mut self, clock: Box<dyn Fn() -> u64>) {
        self.clock = clock;
    }

    /// Riwayat Space yang sedang aktif.
    pub fn history(&self) -> &History {
        &self.spaces[self.active_space].history
    }

    /// Riwayat Space tertentu menurut `space_id`.
    pub fn history_for_space(&self, space_id: u64) -> Option<&History> {
        self.spaces.iter().find(|s| s.meta.id == space_id).map(|s| &s.history)
    }

    /// Semua riwayat di seluruh Space (mis. untuk membersihkan cache favicon).
    pub fn all_histories(&self) -> impl Iterator<Item = (&SpaceMeta, &History)> {
        self.spaces.iter().map(|s| (&s.meta, &s.history))
    }

    /// Isi berkas riwayat Space aktif kalau berubah sejak penyimpanan terakhir.
    pub fn history_bytes_if_dirty(&mut self) -> Option<Vec<u8>> {
        if self.private {
            return None;
        }
        let now = (self.clock)();
        let history = &mut self.spaces[self.active_space].history;
        if !history.take_dirty() {
            return None;
        }
        Some(history.to_bytes(now))
    }

    /// Isi berkas riwayat untuk setiap Space yang riwayatnya berubah sejak
    /// penyimpanan terakhir. Aplikasi menyimpan Space `StoreRef::Default` ke
    /// `history.json` dan Space lain ke `history-<id>.json` (`meta.history_filename()`).
    pub fn history_bytes_if_dirty_for_spaces(&mut self) -> Vec<(SpaceMeta, Vec<u8>)> {
        if self.private {
            return Vec::new();
        }
        let now = (self.clock)();
        let mut out = Vec::new();
        for space in &mut self.spaces {
            if space.history.take_dirty() {
                out.push((space.meta.clone(), space.history.to_bytes(now)));
            }
        }
        out
    }

    /// Isi berkas riwayat Space aktif sekarang (saat keluar, atau setelah menghapus).
    pub fn history_bytes(&mut self) -> Vec<u8> {
        let now = (self.clock)();
        let history = &mut self.spaces[self.active_space].history;
        history.take_dirty();
        history.to_bytes(now)
    }

    /// Metadata Space aktif bersama isi berkas riwayatnya sekarang.
    pub fn active_history_bytes(&mut self) -> (SpaceMeta, Vec<u8>) {
        let now = (self.clock)();
        let space = &mut self.spaces[self.active_space];
        space.history.take_dirty();
        (space.meta.clone(), space.history.to_bytes(now))
    }

    /// Metadata dan isi berkas riwayat untuk Space `space_id` sekarang.
    pub fn history_bytes_for_space(&mut self, space_id: u64) -> Option<(SpaceMeta, Vec<u8>)> {
        let now = (self.clock)();
        let space = self.spaces.iter_mut().find(|s| s.meta.id == space_id)?;
        space.history.take_dirty();
        Some((space.meta.clone(), space.history.to_bytes(now)))
    }

    pub fn delete_history(&mut self, url: &str) -> bool {
        let deleted = self.spaces[self.active_space].history.delete(url);
        if deleted {
            self.forget_visit_keys_in(self.active_space);
            self.change(UiChange::History);
        }
        deleted
    }

    /// Menghapus riwayat Space aktif sejak `since` (detik unix; semua kalau `None`).
    pub fn clear_history_since(&mut self, since: Option<u64>) -> usize {
        let id = self.spaces[self.active_space].meta.id;
        self.clear_history_for_space_since(id, since)
    }

    /// Menghapus riwayat Space `space_id` sejak `since` (detik unix; semua kalau `None`).
    pub fn clear_history_for_space_since(&mut self, space_id: u64, since: Option<u64>) -> usize {
        let Some(idx) = self.spaces.iter().position(|s| s.meta.id == space_id) else {
            return 0;
        };
        let removed = self.spaces[idx].history.clear_since(since);
        if removed > 0 {
            self.forget_visit_keys_in(idx);
            if idx == self.active_space {
                self.change(UiChange::History);
            }
        }
        removed
    }

    /// Setelah riwayat dihapus, kunjungan berikutnya ke halaman yang sedang
    /// terbuka di Space `space_idx` boleh dicatat lagi.
    fn forget_visit_keys_in(&mut self, space_idx: usize) {
        let space = &mut self.spaces[space_idx];
        let ids: Vec<TabId> = space.tabs.iter().map(|t| t.id).collect();
        for id in ids {
            if let Some(tab) = space.tabs.get_mut(id)
                && tab.visit_key.as_deref().is_some_and(|k| !space.history.entries().iter().any(|e| e.url == k))
            {
                tab.visit_key = None;
            }
        }
    }

    /// Pencarian riwayat Space aktif (untuk jendela Riwayat ⌘Y).
    pub fn search_history(
        &self,
        query: &str,
        since: Option<u64>,
        offset: usize,
        limit: usize,
    ) -> (Vec<&HistoryEntry>, usize) {
        self.spaces[self.active_space].history.search(query, since, offset, limit)
    }

    /// Pencarian riwayat lintas Space (untuk tool MCP `search_history`):
    /// bawaan mencari di semua Space dan menyertakan nama Space di tiap hasil,
    /// atau dibatasi pada `space_filter` jika diisi.
    pub fn search_history_across_spaces(
        &self,
        query: &str,
        space_filter: Option<&str>,
        since: Option<u64>,
        offset: usize,
        limit: usize,
    ) -> Result<(Vec<SpaceHistoryHit<'_>>, usize), String> {
        if let Some(name) = space_filter.map(str::trim).filter(|s| !s.is_empty()) {
            let idx = self.find_space_by_name(name).ok_or_else(|| format!("Space \"{name}\" tidak ditemukan."))?;
            let space = &self.spaces[idx];
            let (entries, total) = space.history.search(query, since, offset, limit);
            let tagged = entries.into_iter().map(|e| (space.meta.name.as_str(), e)).collect();
            return Ok((tagged, total));
        }

        let mut all: Vec<(usize, &str, &HistoryEntry)> = Vec::new();
        for (idx, space) in self.spaces.iter().enumerate() {
            let (entries, _) = space.history.search(query, since, 0, usize::MAX);
            for entry in entries {
                all.push((idx, space.meta.name.as_str(), entry));
            }
        }
        all.sort_by_key(|(idx, _, e)| (std::cmp::Reverse(e.last_visit), *idx));
        let total = all.len();
        let page = all.into_iter().skip(offset).take(limit).map(|(_, name, e)| (name, e)).collect();
        Ok((page, total))
    }

    /// Detik unix sekarang menurut jam riwayat.
    pub fn unix_now(&self) -> u64 {
        (self.clock)()
    }

    /// Saran address bar untuk `input` dari riwayat dan tab lain di Space aktif.
    pub fn suggest(&self, input: &str, allow_inline: bool) -> Suggestions {
        let space = &self.spaces[self.active_space];
        let active = space.tabs.active();
        let tabs: Vec<TabCandidate<'_>> = space
            .tabs
            .iter()
            .filter(|t| t.id != active)
            .filter_map(|t| {
                t.url.as_ref().map(|url| TabCandidate {
                    id: t.id,
                    title: &t.title,
                    url,
                    space_name: &space.meta.name,
                    is_active_space: true,
                })
            })
            .collect();
        suggest(input, &space.history, &tabs, &self.settings.search_template, allow_inline, (self.clock)())
    }

    /// Saran command bar untuk `input` pada `mode` tertentu (§8):
    /// tab terbuka dari seluruh Space (Space aktif dulu), riwayat hanya dari Space
    /// aktif, arsip dari Space aktif, dan daftar perintah menu/dinamis.
    pub fn suggest_command_bar(
        &self,
        input: &str,
        mode: CommandBarMode,
        archived: &[ArchivedCandidate<'_>],
        commands: &[CommandCandidate<'_>],
        allow_inline: bool,
    ) -> Suggestions {
        let space = &self.spaces[self.active_space];
        let tabs = self.command_bar_tabs(mode == CommandBarMode::CurrentTab);
        suggest_command_bar(
            input,
            &CommandBarInput {
                mode,
                history: &space.history,
                tabs: &tabs,
                archived,
                commands,
                search_template: &self.settings.search_template,
                allow_inline,
                now: (self.clock)(),
            },
        )
    }

    /// Membuka saran di tab aktif. "Pindah ke tab" menutup tab asal kalau tab
    /// itu kosong, seperti Safari. Mengembalikan `false` untuk `Command`.
    pub fn open_suggestion(&mut self, suggestion: &Suggestion, now: Instant) -> bool {
        let active = self.active_tab_id();
        match suggestion.kind {
            SuggestionKind::SwitchTab(id) => {
                if id == active || self.space_of_tab(id).is_none() {
                    return false;
                }
                let blank = self.tabs().get(active).is_some_and(|t| t.url.is_none());
                self.activate(id, now);
                if blank {
                    self.close_tab(active, now);
                }
                true
            }
            SuggestionKind::Search => {
                let Some(url) = suggestion.url.clone() else { return false };
                self.navigate_url(active, url, false, now)
            }
            SuggestionKind::Url | SuggestionKind::History | SuggestionKind::Archived => {
                let Some(url) = suggestion.url.clone() else { return false };
                self.navigate_url(active, url, true, now)
            }
            SuggestionKind::Command(_) => false,
        }
    }

    /// Membuka saran pada tab Today baru di Space aktif (untuk mode NewTab dan
    /// ⌘Enter). Baris `SwitchTab` tetap berpindah ke tab yang sudah ada lintas Space.
    /// Mengembalikan `false` untuk `Command`.
    pub fn open_suggestion_in_new_tab(&mut self, suggestion: &Suggestion, now: Instant) -> bool {
        match suggestion.kind {
            SuggestionKind::SwitchTab(id) => self.activate_tab_across_spaces(id, now),
            SuggestionKind::Search => {
                let Some(url) = suggestion.url.clone() else { return false };
                self.open_url_in_new_tab(url, false, now);
                true
            }
            SuggestionKind::Url | SuggestionKind::History | SuggestionKind::Archived => {
                let Some(url) = suggestion.url.clone() else { return false };
                self.open_url_in_new_tab(url, true, now);
                true
            }
            SuggestionKind::Command(_) => false,
        }
    }
}
