//! Test Browser dengan mesin palsu (FakeEngine).

use super::*;
use crate::engine::Rect;
use crate::engine::{Engine, JsTag, Page, PageEvent};
use crate::session::{SESSION_VERSION, SavedTab, SessionFile};
use crate::settings::Settings;
use crate::sleep::Pressure;
use crate::spaces_file::SpacesFile;
use crate::suggest::{
    ArchivedCandidate, CommandBarMode, CommandCandidate, Suggestion, SuggestionKind, SuggestionSection,
};
use crate::tabs::{TabId, TabKind, Url};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq)]
enum Call {
    Load(String),
    Reload,
    ReloadFromOrigin,
    Zoom(f64),
    Stop,
    Back,
    Forward,
    Activity,
    Number(JsTag),
    Script(String),
    MobileUa(bool),
    Scheme(ColorScheme),
}

#[derive(Default)]
struct Log {
    calls: Vec<Call>,
    trace: Vec<String>,
    live: usize,
    live_per_store: HashMap<StoreRef, usize>,
    created_stores: Vec<StoreRef>,
    removed_stores: Vec<(String, usize)>,
    cleared_stores: Vec<(StoreRef, usize)>,
    exceptions: Vec<String>,
    http3_forgets: usize,
}
type Shared = Rc<RefCell<Log>>;

struct FakeEngine(Shared);
struct FakePage {
    log: Shared,
    store: StoreRef,
}

impl Drop for FakePage {
    fn drop(&mut self) {
        let mut log = self.log.borrow_mut();
        log.live -= 1;
        if let Some(count) = log.live_per_store.get_mut(&self.store) {
            *count -= 1;
        }
    }
}

impl Page for FakePage {
    type View = ();
    fn load(&self, url: &Url) {
        let mut log = self.log.borrow_mut();
        log.calls.push(Call::Load(url.to_string()));
        log.trace.push(format!("load:{url}"));
    }
    fn go_back(&self) {
        self.log.borrow_mut().calls.push(Call::Back);
    }
    fn go_forward(&self) {
        self.log.borrow_mut().calls.push(Call::Forward);
    }
    fn reload(&self) {
        self.log.borrow_mut().calls.push(Call::Reload);
    }
    fn reload_from_origin(&self) {
        self.log.borrow_mut().calls.push(Call::ReloadFromOrigin);
    }
    fn set_zoom(&self, factor: f64) {
        self.log.borrow_mut().calls.push(Call::Zoom(factor));
    }
    fn stop(&self) {
        self.log.borrow_mut().calls.push(Call::Stop);
    }
    fn request_activity(&self) {
        self.log.borrow_mut().calls.push(Call::Activity);
    }
    fn request_number(&self, tag: JsTag, _script: &str) {
        self.log.borrow_mut().calls.push(Call::Number(tag));
    }
    fn run_script(&self, script: &str) {
        self.log.borrow_mut().calls.push(Call::Script(script.into()));
    }
    fn evaluate(&self, script: &str, _reply: Box<dyn FnOnce(Result<String, String>)>) {
        self.log.borrow_mut().calls.push(Call::Script(script.into()));
    }
    fn evaluate_async(&self, body: &str, _reply: Box<dyn FnOnce(Result<String, String>)>) {
        self.log.borrow_mut().calls.push(Call::Script(body.into()));
    }
    fn evaluate_isolated(&self, script: &str, _reply: Box<dyn FnOnce(Result<String, String>)>) {
        self.log.borrow_mut().calls.push(Call::Script(script.into()));
    }
    fn snapshot(&self, _max_width: f64, _reply: Box<dyn FnOnce(Result<Vec<u8>, String>)>) {}
    fn capture(&self, _area: Rect, _scale: f64, _reply: Box<dyn FnOnce(Result<Vec<u8>, String>)>) {}
    fn set_mobile_user_agent(&self, mobile: bool) {
        self.log.borrow_mut().calls.push(Call::MobileUa(mobile));
    }
    fn set_color_scheme(&self, scheme: ColorScheme) {
        self.log.borrow_mut().calls.push(Call::Scheme(scheme));
    }
    fn fill_login(
        &self,
        _origin: &str,
        _username: &str,
        _password: &crate::engine::Secret,
        _reply: Box<dyn FnOnce(Result<String, String>)>,
    ) {
    }
    fn process_id(&self) -> Option<i32> {
        None
    }
    fn view(&self) {}
}

impl Engine for FakeEngine {
    type Page = FakePage;
    fn create_page(&self, store: &StoreRef, _on_event: Box<dyn Fn(PageEvent)>) -> FakePage {
        let mut log = self.0.borrow_mut();
        log.live += 1;
        *log.live_per_store.entry(store.clone()).or_insert(0) += 1;
        log.created_stores.push(store.clone());
        log.trace.push("create_page".into());
        FakePage { log: self.0.clone(), store: store.clone() }
    }
    fn set_blocker_exceptions(&self, hosts: &[String]) {
        self.0.borrow_mut().exceptions = hosts.to_vec();
    }
    fn forget_http3_hints(&self) {
        let mut log = self.0.borrow_mut();
        log.http3_forgets += 1;
        log.trace.push("forget_http3".into());
    }
    fn set_global_sink(&self, _sink: Box<dyn Fn(PageEvent)>) {}
    fn remove_store(&self, uuid: &str) {
        let mut log = self.0.borrow_mut();
        let live = log.live_per_store.get(&StoreRef::Identified(uuid.to_string())).copied().unwrap_or(0);
        log.removed_stores.push((uuid.to_string(), live));
    }
    fn clear_store(&self, store: &StoreRef) {
        let mut log = self.0.borrow_mut();
        let live = log.live_per_store.get(store).copied().unwrap_or(0);
        log.cleared_stores.push((store.clone(), live));
    }
}

fn u(s: &str) -> Url {
    Url::parse(s).unwrap()
}
fn secs(n: u64) -> Duration {
    Duration::from_secs(n)
}

/// Tab latar tidur setelah 300 detik, paling banyak 3 tab bangun (angka
/// kecil supaya test mudah dibaca; bawaannya lebih longgar).
fn setup(spaces: Option<&SpacesFile>) -> (Browser<FakeEngine>, Shared, Instant) {
    let log = Shared::default();
    let t0 = Instant::now();
    let settings = Settings { sleep_idle_secs: 300, max_awake: 3, ..Settings::default() };
    let b = Browser::new(
        FakeEngine(log.clone()),
        settings,
        spaces.unwrap_or(&SpacesFile::personal_default()),
        History::new(),
        Box::new(|_| Box::new(|_| {})),
        t0,
    );
    (b, log, t0)
}

/// Tab A (a.com) di latar, tab B (b.com) aktif. Keduanya bangun.
fn two_tabs(b: &mut Browser<FakeEngine>, t0: Instant) -> (TabId, TabId) {
    let a = b.tabs().active();
    assert!(b.navigate("a.com", t0));
    b.new_tab(t0);
    assert!(b.navigate("b.com", t0));
    (a, b.tabs().active())
}

fn has(log: &Shared, call: Call) -> bool {
    log.borrow().calls.contains(&call)
}

#[test]
fn navigate_creates_page_and_loads_parsed_url() {
    let (mut b, log, t0) = setup(None);
    assert!(b.navigate("youtube.com", t0));
    assert_eq!(log.borrow().live, 1);
    assert!(has(&log, Call::Load("https://youtube.com/".into())));
}

#[test]
fn navigating_blank_active_tab_shows_its_page() {
    let (mut b, _log, t0) = setup(None);
    b.take_changes();
    assert!(b.navigate("a.com", t0));
    assert!(b.take_changes().contains(&UiChange::Active));
    b.new_tab(t0);
    b.take_changes();
    assert!(b.navigate("b.com", t0));
    assert!(b.take_changes().contains(&UiChange::Active));
}

#[test]
fn new_tab_has_no_page_until_navigation() {
    let (mut b, log, t0) = setup(None);
    b.new_tab(t0);
    assert_eq!(log.borrow().live, 0);
}

#[test]
fn deactivating_tab_requests_scroll_position() {
    let (mut b, log, t0) = setup(None);
    let (a, _) = two_tabs(&mut b, t0);
    log.borrow_mut().calls.clear();
    b.activate(a, t0);
    assert!(has(&log, Call::Number(JsTag::ScrollY)));
}

#[test]
fn tick_sleeps_idle_tab_after_media_state_false() {
    let (mut b, log, t0) = setup(None);
    let (a, _) = two_tabs(&mut b, t0);
    let t = t0 + secs(301);
    b.tick(t, Pressure::Normal);
    assert!(has(&log, Call::Activity));
    b.handle_event(a, PageEvent::Activity { media: false, draft: false }, t);
    assert_eq!(log.borrow().live, 1);
    assert!(!b.tabs().get(a).unwrap().awake);
}

#[test]
fn media_state_true_cancels_pending_sleep() {
    let (mut b, log, t0) = setup(None);
    let (a, _) = two_tabs(&mut b, t0);
    let t = t0 + secs(301);
    b.tick(t, Pressure::Normal);
    b.handle_event(a, PageEvent::Activity { media: true, draft: false }, t);
    assert_eq!(log.borrow().live, 2);
    let tab = b.tabs().get(a).unwrap();
    assert!(tab.awake && !tab.sleep_pending);
}

#[test]
fn unsent_text_keeps_tab_awake() {
    let (mut b, log, t0) = setup(None);
    let (a, _) = two_tabs(&mut b, t0);
    let t = t0 + secs(301);
    b.tick(t, Pressure::Normal);
    b.handle_event(a, PageEvent::Activity { media: false, draft: true }, t);
    let tab = b.tabs().get(a).unwrap();
    assert!(tab.awake && tab.draft && !tab.sleep_pending);
    assert_eq!(log.borrow().live, 2);
    // Tick berikutnya tidak memilihnya lagi selama draft masih ada.
    b.tick(t + secs(30), Pressure::Normal);
    assert!(!b.tabs().get(a).unwrap().sleep_pending);
    // Teksnya sudah dikirim: tab boleh tidur lagi.
    b.handle_event(a, PageEvent::Activity { media: false, draft: false }, t + secs(30));
    b.tick(t + secs(60), Pressure::Normal);
    b.handle_event(a, PageEvent::Activity { media: false, draft: false }, t + secs(60));
    assert!(!b.tabs().get(a).unwrap().awake);
}

#[test]
fn request_sleep_respects_unsent_text() {
    let (mut b, log, t0) = setup(None);
    let (a, _) = two_tabs(&mut b, t0);
    assert!(b.request_sleep(a));
    b.handle_event(a, PageEvent::Activity { media: false, draft: true }, t0);
    assert!(b.tabs().get(a).unwrap().awake);
    assert_eq!(log.borrow().live, 2);
}

#[test]
fn critical_memory_sleeps_tab_despite_unsent_text() {
    let (mut b, log, t0) = setup(None);
    let (a, _) = two_tabs(&mut b, t0);
    b.handle_event(a, PageEvent::Activity { media: false, draft: true }, t0);
    b.tick(t0 + secs(5), Pressure::Warning);
    assert!(!b.tabs().get(a).unwrap().sleep_pending, "draft masih ditahan saat memory baru menipis");
    b.tick(t0 + secs(5), Pressure::Critical);
    b.handle_event(a, PageEvent::Activity { media: false, draft: true }, t0 + secs(5));
    assert!(!b.tabs().get(a).unwrap().awake);
    assert_eq!(log.borrow().live, 1);
}

#[test]
fn waking_restores_scroll_after_load_finished() {
    let (mut b, log, t0) = setup(None);
    let (a, _) = two_tabs(&mut b, t0);
    b.handle_event(a, PageEvent::Number { tag: JsTag::ScrollY, value: Some(640.0) }, t0);
    let t = t0 + secs(301);
    b.tick(t, Pressure::Normal);
    b.handle_event(a, PageEvent::Activity { media: false, draft: false }, t);
    log.borrow_mut().calls.clear();
    b.activate(a, t);
    assert!(has(&log, Call::Load("https://a.com/".into())));
    b.handle_event(a, PageEvent::LoadFinished, t);
    assert!(has(&log, Call::Script("window.scrollTo(0, 640)".into())));
}

#[test]
fn youtube_tab_resumes_at_cached_video_time() {
    let (mut b, log, t0) = setup(None);
    let yt = b.tabs().active();
    assert!(b.navigate("https://www.youtube.com/watch?v=abc", t0));
    b.new_tab(t0);
    assert!(b.navigate("b.com", t0));
    let t = t0 + secs(301);
    b.tick(t, Pressure::Normal);
    assert!(has(&log, Call::Number(JsTag::VideoTime)));
    b.handle_event(yt, PageEvent::Number { tag: JsTag::VideoTime, value: Some(125.7) }, t);
    b.handle_event(yt, PageEvent::Activity { media: false, draft: false }, t);
    assert_eq!(b.tabs().get(yt).unwrap().url.as_ref().unwrap().as_str(), "https://www.youtube.com/watch?v=abc&t=125s");
}

/// (url, title, visit_count, typed_count) semua entri riwayat, terbaru dulu.
fn hist(b: &Browser<FakeEngine>) -> Vec<(String, String, u32, u32)> {
    b.history().entries().iter().map(|e| (e.url.clone(), e.title.clone(), e.visit_count, e.typed_count)).collect()
}

fn visits(b: &Browser<FakeEngine>, url: &str) -> u32 {
    b.history().entries().iter().find(|e| e.url == url).map_or(0, |e| e.visit_count)
}

#[test]
fn load_records_once_and_reload_does_not_count() {
    let (mut b, _log, t0) = setup(None);
    b.set_clock(Box::new(|| 1_000));
    let a = b.tabs().active();
    assert!(b.navigate_from_address("a.com", t0));
    b.handle_event(a, PageEvent::TitleChanged("Situs A".into()), t0);
    b.handle_event(a, PageEvent::LoadFinished, t0);
    assert_eq!(hist(&b), vec![("https://a.com/".into(), "Situs A".into(), 1, 1)]);
    assert!(b.take_changes().contains(&UiChange::History));
    // Muat ulang (tanpa navigasi baru) tidak menambah hitungan.
    b.handle_event(a, PageEvent::LoadFinished, t0);
    assert_eq!(visits(&b, "https://a.com/"), 1);
    assert_eq!(b.history().entries()[0].last_visit, 1_000);
}

#[test]
fn typed_only_for_addresses_not_searches_or_links() {
    let (mut b, _log, t0) = setup(None);
    let a = b.tabs().active();
    assert!(b.navigate_from_address("resep nasi", t0));
    b.handle_event(a, PageEvent::LoadFinished, t0);
    b.handle_event(a, PageEvent::UrlChanged(u("https://b.com/x")), t0);
    b.handle_event(a, PageEvent::LoadFinished, t0);
    let h = hist(&b);
    assert_eq!((h[0].0.as_str(), h[0].3), ("https://b.com/x", 0), "link bukan ketikan");
    assert_eq!((h[1].0.as_str(), h[1].3), ("https://www.google.com/search?q=resep+nasi", 0), "pencarian bukan ketikan");
}

#[test]
fn explicit_navigation_to_same_url_counts_again() {
    let (mut b, _log, t0) = setup(None);
    let a = b.tabs().active();
    for _ in 0..2 {
        assert!(b.navigate_from_address("a.com", t0));
        b.handle_event(a, PageEvent::LoadFinished, t0);
    }
    assert_eq!(hist(&b), vec![("https://a.com/".into(), String::new(), 2, 2)]);
}

#[test]
fn redirect_records_only_final_url() {
    let (mut b, _log, t0) = setup(None);
    let a = b.tabs().active();
    assert!(b.navigate_from_address("a.com/lama", t0));
    b.handle_event(a, PageEvent::UrlChanged(u("https://a.com/baru")), t0);
    b.handle_event(a, PageEvent::LoadFinished, t0);
    assert_eq!(hist(&b), vec![("https://a.com/baru".into(), String::new(), 1, 1)]);
}

#[test]
fn same_document_navigation_records_but_fragment_does_not() {
    let (mut b, _log, t0) = setup(None);
    let a = b.tabs().active();
    assert!(b.navigate("https://www.youtube.com/", t0));
    b.handle_event(a, PageEvent::LoadFinished, t0);
    b.handle_event(a, PageEvent::SameDocumentNavigation(u("https://www.youtube.com/watch?v=1")), t0);
    b.handle_event(a, PageEvent::TitleChanged("Video Satu - YouTube".into()), t0);
    b.handle_event(a, PageEvent::SameDocumentNavigation(u("https://www.youtube.com/watch?v=1#komentar")), t0);
    let h = hist(&b);
    assert_eq!(h.len(), 2);
    assert_eq!(
        (h[0].0.as_str(), h[0].1.as_str(), h[0].2),
        ("https://www.youtube.com/watch?v=1", "Video Satu - YouTube", 1)
    );
}

#[test]
fn title_during_load_does_not_rename_previous_entry() {
    let (mut b, _log, t0) = setup(None);
    let a = b.tabs().active();
    assert!(b.navigate("a.com", t0));
    b.handle_event(a, PageEvent::TitleChanged("A".into()), t0);
    b.handle_event(a, PageEvent::LoadFinished, t0);
    b.handle_event(a, PageEvent::UrlChanged(u("https://b.com/")), t0);
    b.handle_event(a, PageEvent::TitleChanged("B".into()), t0);
    assert_eq!(hist(&b), vec![("https://a.com/".into(), "A".into(), 1, 0)]);
    b.handle_event(a, PageEvent::LoadFinished, t0);
    assert_eq!(hist(&b)[0], ("https://b.com/".into(), "B".into(), 1, 0));
    b.handle_event(a, PageEvent::TitleChanged(String::new()), t0);
    assert_eq!(hist(&b)[0].1, "B", "judul kosong diabaikan");
}

#[test]
fn session_restore_does_not_count() {
    let saved = |url: &str| SavedTab { url: url.into(), title: String::new(), scroll_y: 0.0 };
    let s = SessionFile { version: SESSION_VERSION, active_index: Some(0), tabs: vec![saved("https://a.com/")] };
    let (mut b, _log, t0) = setup(Some(&SpacesFile::from_session(&s)));
    let a = b.tabs().active();
    b.handle_event(a, PageEvent::LoadFinished, t0);
    assert!(b.history().is_empty());
}

#[test]
fn youtube_sleep_and_wake_keep_one_entry_without_resume_time() {
    let (mut b, _log, t0) = setup(None);
    let yt = b.tabs().active();
    assert!(b.navigate("https://www.youtube.com/watch?v=abc", t0));
    b.handle_event(yt, PageEvent::LoadFinished, t0);
    b.new_tab(t0);
    assert!(b.navigate("b.com", t0));
    let t = t0 + secs(301);
    b.tick(t, Pressure::Normal);
    b.handle_event(yt, PageEvent::Number { tag: JsTag::VideoTime, value: Some(125.7) }, t);
    b.handle_event(yt, PageEvent::Activity { media: false, draft: false }, t);
    assert!(!b.tabs().get(yt).unwrap().awake);
    b.activate(yt, t);
    b.handle_event(yt, PageEvent::LoadFinished, t);
    assert_eq!(visits(&b, "https://www.youtube.com/watch?v=abc"), 1);
    assert!(b.history().entries().iter().all(|e| !e.url.contains("t=125")));
}

#[test]
fn reopened_closed_tab_does_not_count() {
    let (mut b, _log, t0) = setup(None);
    let a = b.tabs().active();
    assert!(b.navigate("a.com", t0));
    b.handle_event(a, PageEvent::LoadFinished, t0);
    b.new_tab(t0);
    b.close_tab(a, t0);
    b.reopen_closed_tab(t0);
    let reopened = b.tabs().active();
    b.handle_event(reopened, PageEvent::LoadFinished, t0);
    assert_eq!(visits(&b, "https://a.com/"), 1);
}

#[test]
fn failed_load_and_download_clear_pending_visit() {
    let (mut b, _log, t0) = setup(None);
    let a = b.tabs().active();
    assert!(b.navigate("a.com", t0));
    b.handle_event(a, PageEvent::LoadFailed("offline".into()), t0);
    assert_eq!(b.tabs().get(a).unwrap().pending_visit, None);
    assert!(b.navigate("a.com/berkas.zip", t0));
    b.handle_event(a, PageEvent::DownloadStarted, t0);
    assert_eq!(b.tabs().get(a).unwrap().pending_visit, None);
    assert!(b.history().is_empty());
}

#[test]
fn history_disabled_records_nothing() {
    let log = Shared::default();
    let t0 = Instant::now();
    let settings = Settings { history_enabled: false, ..Settings::default() };
    let mut b = Browser::new(
        FakeEngine(log),
        settings,
        &SpacesFile::personal_default(),
        History::new(),
        Box::new(|_| Box::new(|_| {})),
        t0,
    );
    let a = b.tabs().active();
    assert!(b.navigate("a.com", t0));
    b.handle_event(a, PageEvent::LoadFinished, t0);
    assert!(b.history().is_empty());
}

#[test]
fn dirty_bytes_and_delete_forgets_visit() {
    let (mut b, _log, t0) = setup(None);
    let a = b.tabs().active();
    assert!(b.navigate("a.com", t0));
    b.handle_event(a, PageEvent::LoadFinished, t0);
    assert!(b.history_bytes_if_dirty().is_some());
    assert!(b.history_bytes_if_dirty().is_none());
    assert!(b.delete_history("https://a.com/"));
    assert!(b.take_changes().contains(&UiChange::History));
    // Halaman yang masih terbuka tercatat lagi saat dimuat ulang.
    b.handle_event(a, PageEvent::LoadFinished, t0);
    assert_eq!(visits(&b, "https://a.com/"), 1);
    assert_eq!(b.clear_history_since(None), 1);
    assert!(b.history().is_empty());
}

#[test]
fn suggest_excludes_active_tab_and_offers_others() {
    let (mut b, _log, t0) = setup(None);
    let (a, bb) = two_tabs(&mut b, t0);
    b.handle_event(a, PageEvent::TitleChanged("Situs A".into()), t0);
    b.handle_event(bb, PageEvent::TitleChanged("Situs B".into()), t0);
    let kinds: Vec<SuggestionKind> = b.suggest("situs", false).rows.into_iter().map(|r| r.kind).collect();
    assert!(kinds.contains(&SuggestionKind::SwitchTab(a)));
    assert!(!kinds.contains(&SuggestionKind::SwitchTab(bb)), "tab aktif tidak disarankan");
}

#[test]
fn switch_tab_suggestion_closes_blank_tab() {
    let (mut b, log, t0) = setup(None);
    let a = b.tabs().active();
    assert!(b.navigate("a.com", t0));
    b.new_tab(t0);
    let blank = b.tabs().active();
    let s = b.suggest("a.com", false).rows.into_iter().find(|r| r.kind == SuggestionKind::SwitchTab(a)).unwrap();
    let loads = log.borrow().calls.iter().filter(|c| matches!(c, Call::Load(_))).count();
    assert!(b.open_suggestion(&s, t0));
    assert_eq!(b.tabs().active(), a);
    assert!(b.tabs().get(blank).is_none(), "tab kosong asal ditutup");
    assert_eq!(log.borrow().calls.iter().filter(|c| matches!(c, Call::Load(_))).count(), loads, "tidak memuat ulang");
}

#[test]
fn history_suggestion_counts_as_typed() {
    let (mut b, _log, t0) = setup(None);
    let a = b.tabs().active();
    let row = Suggestion {
        section: SuggestionSection::History,
        kind: SuggestionKind::History,
        title: String::new(),
        detail: String::new(),
        url: Some(u("https://docs.rs/url")),
        fill: String::new(),
    };
    assert!(b.open_suggestion(&row, t0));
    b.handle_event(a, PageEvent::LoadFinished, t0);
    assert_eq!(hist(&b), vec![("https://docs.rs/url".into(), String::new(), 1, 1)]);
}

#[test]
fn tab_opened_from_page_goes_to_top_of_today() {
    let (mut b, log, t0) = setup(None);
    let a = b.tabs().active();
    assert!(b.navigate("a.com", t0));
    b.handle_event(a, PageEvent::OpenInNewTab(u("https://n.com/")), t0);
    let order: Vec<String> = b.tabs().iter().map(|t| t.url.as_ref().unwrap().to_string()).collect();
    assert_eq!(order, vec!["https://n.com/".to_string(), "https://a.com/".to_string()]);
    assert_ne!(b.tabs().active(), a);
    assert!(has(&log, Call::Load("https://n.com/".into())));
}

#[test]
fn crash_in_active_tab_reloads_once_then_notices() {
    let (mut b, log, t0) = setup(None);
    let a = b.tabs().active();
    assert!(b.navigate("a.com", t0));
    b.take_changes();
    b.handle_event(a, PageEvent::ProcessCrashed, t0);
    b.handle_event(a, PageEvent::ProcessCrashed, t0 + secs(5));
    let reloads = log.borrow().calls.iter().filter(|c| **c == Call::Reload).count();
    assert_eq!(reloads, 1);
    assert!(b.take_changes().iter().any(|c| matches!(c, UiChange::Notice(_))));
}

#[test]
fn crash_in_background_tab_puts_it_to_sleep() {
    let (mut b, log, t0) = setup(None);
    let (a, _) = two_tabs(&mut b, t0);
    b.handle_event(a, PageEvent::ProcessCrashed, t0);
    assert!(!b.tabs().get(a).unwrap().awake);
    assert_eq!(log.borrow().live, 1);
}

#[test]
fn late_events_for_closed_or_sleeping_tab_are_ignored() {
    let (mut b, log, t0) = setup(None);
    let (a, bb) = two_tabs(&mut b, t0);
    b.close_tab(a, t0);
    b.handle_event(a, PageEvent::TitleChanged("x".into()), t0);
    b.handle_event(a, PageEvent::Activity { media: false, draft: false }, t0);
    assert_eq!(b.tabs().iter().count(), 1);
    assert_eq!(log.borrow().live, 1);

    b.new_tab(t0);
    assert!(b.navigate("c.com", t0));
    b.handle_event(bb, PageEvent::ProcessCrashed, t0);
    assert!(!b.tabs().get(bb).unwrap().awake);
    let live = log.borrow().live;
    b.handle_event(bb, PageEvent::Number { tag: JsTag::ScrollY, value: Some(9.0) }, t0);
    assert_eq!(b.tabs().get(bb).unwrap().scroll_y, 0.0);
    assert_eq!(log.borrow().live, live);
}

#[test]
fn title_and_url_events_update_tab_and_dirty_session() {
    let (mut b, _log, t0) = setup(None);
    let a = b.tabs().active();
    assert!(b.navigate("a.com", t0));
    b.session_if_dirty();
    b.handle_event(a, PageEvent::TitleChanged("Judul".into()), t0);
    b.handle_event(a, PageEvent::UrlChanged(u("https://a.com/x")), t0);
    let tab = b.tabs().get(a).unwrap();
    assert_eq!(tab.title, "Judul");
    assert_eq!(tab.url.as_ref().unwrap().as_str(), "https://a.com/x");
    assert!(b.session_if_dirty().is_some());
    assert!(b.session_if_dirty().is_none());
}

#[test]
fn toggle_exception_updates_settings_engine_and_reloads() {
    let (mut b, log, t0) = setup(None);
    assert!(b.navigate("https://www.detik.com/x", t0));
    b.take_changes();
    assert_eq!(b.toggle_blocker_exception(), Some(true));
    assert_eq!(b.settings().blocker_exceptions, vec!["detik.com".to_string()]);
    assert_eq!(log.borrow().exceptions, vec!["detik.com".to_string()]);
    assert!(b.active_host_excepted());
    assert!(has(&log, Call::Reload));
    assert!(b.take_changes().contains(&UiChange::Settings));
    assert_eq!(b.toggle_blocker_exception(), Some(false));
    assert!(b.settings().blocker_exceptions.is_empty());
    assert!(log.borrow().exceptions.is_empty());
    assert!(!b.active_host_excepted());
}

#[test]
fn toggle_on_blank_tab_returns_none() {
    let (mut b, _log, _t0) = setup(None);
    assert_eq!(b.toggle_blocker_exception(), None);
}

#[test]
fn download_finished_emits_notice() {
    let (mut b, _log, t0) = setup(None);
    let a = b.tabs().active();
    assert!(b.navigate("a.com", t0));
    b.take_changes();
    b.handle_event(a, PageEvent::DownloadFinished("/Users/x/Downloads/a.pdf".into()), t0);
    assert!(b.take_changes().contains(&UiChange::Notice("Downloaded: a.pdf".into())));
}

#[test]
fn download_failed_emits_notice() {
    let (mut b, _log, t0) = setup(None);
    let a = b.tabs().active();
    assert!(b.navigate("a.com", t0));
    b.take_changes();
    b.handle_event(a, PageEvent::DownloadFailed("koneksi terputus".into()), t0);
    assert!(b.take_changes().contains(&UiChange::Notice("Download failed: koneksi terputus".into())));
}

#[test]
fn download_started_restores_last_committed_url() {
    let (mut b, _log, t0) = setup(None);
    let a = b.tabs().active();
    assert!(b.navigate("a.com", t0));
    b.handle_event(a, PageEvent::UrlChanged(u("https://a.com/")), t0);
    b.handle_event(a, PageEvent::LoadFinished, t0);
    b.handle_event(a, PageEvent::UrlChanged(u("https://cdn.a.com/file.zip")), t0);
    b.handle_event(a, PageEvent::DownloadStarted, t0);
    assert_eq!(b.tabs().get(a).unwrap().url.as_ref().unwrap().as_str(), "https://a.com/");
}

#[test]
fn download_in_fresh_tab_leaves_it_blank_and_out_of_session() {
    let (mut b, _log, t0) = setup(None);
    let a = b.tabs().active();
    assert!(b.navigate("https://a.com/file.zip", t0));
    b.handle_event(a, PageEvent::UrlChanged(u("https://cdn.a.com/file.zip")), t0);
    b.handle_event(a, PageEvent::DownloadStarted, t0);
    assert!(b.tabs().get(a).unwrap().url.is_none());
    assert!(b.session_if_dirty().unwrap().spaces[0].tabs.is_empty());
}

#[test]
fn toggle_from_subdomain_turns_blocking_back_on() {
    let (mut b, log, t0) = setup(None);
    assert!(b.navigate("https://www.detik.com/x", t0));
    assert_eq!(b.toggle_blocker_exception(), Some(true));
    assert!(b.navigate("https://news.detik.com/y", t0));
    assert!(b.active_host_excepted());
    assert_eq!(b.toggle_blocker_exception(), Some(false));
    assert!(b.settings().blocker_exceptions.is_empty());
    assert!(log.borrow().exceptions.is_empty());
    assert!(!b.active_host_excepted());
}

#[test]
fn youtube_resume_survives_media_state_arriving_first() {
    let (mut b, _log, t0) = setup(None);
    let yt = b.tabs().active();
    assert!(b.navigate("https://www.youtube.com/watch?v=abc", t0));
    b.new_tab(t0);
    assert!(b.navigate("b.com", t0));
    let t = t0 + secs(301);
    b.tick(t, Pressure::Normal);
    b.handle_event(yt, PageEvent::Activity { media: false, draft: false }, t);
    assert!(b.tabs().get(yt).unwrap().awake, "harus menunggu posisi video dulu");
    b.handle_event(yt, PageEvent::Number { tag: JsTag::VideoTime, value: Some(125.7) }, t);
    let tab = b.tabs().get(yt).unwrap();
    assert!(!tab.awake);
    assert_eq!(tab.url.as_ref().unwrap().as_str(), "https://www.youtube.com/watch?v=abc&t=125s");
}

#[test]
fn youtube_sleep_proceeds_when_video_time_unavailable() {
    let (mut b, _log, t0) = setup(None);
    let yt = b.tabs().active();
    assert!(b.navigate("https://www.youtube.com/watch?v=abc", t0));
    b.new_tab(t0);
    assert!(b.navigate("b.com", t0));
    let t = t0 + secs(301);
    b.tick(t, Pressure::Normal);
    b.handle_event(yt, PageEvent::Activity { media: false, draft: false }, t);
    b.handle_event(yt, PageEvent::Number { tag: JsTag::VideoTime, value: None }, t);
    let tab = b.tabs().get(yt).unwrap();
    assert!(!tab.awake);
    assert_eq!(tab.url.as_ref().unwrap().as_str(), "https://www.youtube.com/watch?v=abc");
}

#[test]
fn deactivating_youtube_tab_requests_video_time() {
    let (mut b, log, t0) = setup(None);
    assert!(b.navigate("https://www.youtube.com/watch?v=abc", t0));
    log.borrow_mut().calls.clear();
    b.new_tab(t0);
    assert!(has(&log, Call::Number(JsTag::VideoTime)));
}

#[test]
fn opening_fourth_awake_tab_sleeps_oldest_background_tab_right_away() {
    let (mut b, log, t0) = setup(None);
    let a = b.tabs().active();
    assert!(b.navigate("a.com", t0));
    for (i, site) in ["b.com", "c.com", "d.com"].iter().enumerate() {
        b.new_tab(t0 + secs(i as u64 + 1));
        assert!(b.navigate(site, t0 + secs(i as u64 + 1)));
    }
    assert_eq!(log.borrow().live, 4);
    b.handle_event(a, PageEvent::Activity { media: false, draft: false }, t0 + secs(4));
    assert!(!b.tabs().get(a).unwrap().awake);
    assert_eq!(log.borrow().live, 3);
}

#[test]
fn non_finite_numbers_are_ignored() {
    let (mut b, _log, t0) = setup(None);
    let (a, _) = two_tabs(&mut b, t0);
    b.handle_event(a, PageEvent::Number { tag: JsTag::ScrollY, value: Some(f64::NAN) }, t0);
    b.handle_event(a, PageEvent::Number { tag: JsTag::VideoTime, value: Some(f64::INFINITY) }, t0);
    let tab = b.tabs().get(a).unwrap();
    assert_eq!(tab.scroll_y, 0.0);
    assert!(tab.video_time.is_none());
}

#[test]
fn load_failure_in_active_tab_emits_notice() {
    let (mut b, _log, t0) = setup(None);
    let a = b.tabs().active();
    assert!(b.navigate("localhost:3000", t0));
    b.take_changes();
    b.handle_event(a, PageEvent::LoadFailed("Could not connect to the server.".into()), t0);
    assert!(!b.tabs().get(a).unwrap().loading);
    assert!(
        b.take_changes().contains(&UiChange::Notice("Couldn't load page: Could not connect to the server.".into()))
    );
}

#[test]
fn global_download_events_emit_notices() {
    let (mut b, _log, _t0) = setup(None);
    b.take_changes();
    b.handle_global_event(PageEvent::DownloadFinished("/Users/x/Downloads/a.pdf".into()));
    b.handle_global_event(PageEvent::DownloadFailed("koneksi terputus".into()));
    let changes = b.take_changes();
    assert!(changes.contains(&UiChange::Notice("Downloaded: a.pdf".into())));
    assert!(changes.contains(&UiChange::Notice("Download failed: koneksi terputus".into())));
}

#[test]
fn session_restore_wakes_only_active_tab() {
    let saved = |url: &str| SavedTab { url: url.into(), title: String::new(), scroll_y: 0.0 };
    let s = SessionFile {
        version: SESSION_VERSION,
        active_index: Some(1),
        tabs: vec![saved("https://a.com/"), saved("https://b.com/"), saved("https://c.com/")],
    };
    let (_b, log, _t0) = setup(Some(&SpacesFile::from_session(&s)));
    assert_eq!(log.borrow().live, 1);
    assert_eq!(log.borrow().calls, vec![Call::Load("https://b.com/".into())]);
}

#[test]
fn open_tab_in_background_loads_without_activating() {
    let (mut b, log, t0) = setup(None);
    let first = b.tabs().active();
    let id = b.open_tab("example.com", false, t0).expect("tab dibuat");
    assert_eq!(b.tabs().active(), first);
    assert!(b.page(id).is_some(), "tab latar langsung dimuat");
    assert!(has(&log, Call::Load("https://example.com/".into())));
    assert!(b.open_tab("   ", true, t0).is_none());
}

#[test]
fn open_tab_activated_becomes_active() {
    let (mut b, _log, t0) = setup(None);
    let id = b.open_tab("example.com", true, t0).unwrap();
    assert_eq!(b.tabs().active(), id);
    assert!(b.page(id).is_some());
}

#[test]
fn navigate_tab_loads_in_given_background_tab() {
    let (mut b, log, t0) = setup(None);
    let (a, active) = two_tabs(&mut b, t0);
    assert!(b.navigate_tab(a, "c.com", t0));
    assert_eq!(b.tabs().active(), active);
    assert_eq!(b.tabs().get(a).unwrap().url.as_ref().unwrap().as_str(), "https://c.com/");
    assert!(has(&log, Call::Load("https://c.com/".into())));
    assert!(!b.navigate_tab(TabId(999), "c.com", t0));
}

#[test]
fn load_finished_counts_loads_per_tab() {
    let (mut b, _log, t0) = setup(None);
    let (a, _) = two_tabs(&mut b, t0);
    assert_eq!(b.tabs().get(a).unwrap().loads, 0);
    b.handle_event(a, PageEvent::LoadFinished, t0);
    b.handle_event(a, PageEvent::LoadFinished, t0);
    assert_eq!(b.tabs().get(a).unwrap().loads, 2);
}

#[test]
fn request_sleep_sleeps_background_tab_once_media_is_clear() {
    let (mut b, log, t0) = setup(None);
    let (a, active) = two_tabs(&mut b, t0);
    assert!(!b.request_sleep(active), "tab aktif tidak boleh ditidurkan");
    assert!(b.request_sleep(a));
    assert!(has(&log, Call::Activity));
    b.handle_event(a, PageEvent::Activity { media: false, draft: false }, t0);
    assert!(b.page(a).is_none());
    assert!(!b.tabs().get(a).unwrap().awake);
    assert!(!b.request_sleep(a), "tab yang sudah tidur");
}

#[test]
fn request_sleep_keeps_tab_playing_media() {
    let (mut b, _log, t0) = setup(None);
    let (a, _) = two_tabs(&mut b, t0);
    assert!(b.request_sleep(a));
    b.handle_event(a, PageEvent::Activity { media: true, draft: false }, t0);
    assert!(b.page(a).is_some());
}

#[test]
fn tab_navigation_helpers_target_given_tab() {
    let (mut b, log, t0) = setup(None);
    let (a, _) = two_tabs(&mut b, t0);
    log.borrow_mut().calls.clear();
    b.go_back_in(a);
    b.go_forward_in(a);
    b.reload_in(a);
    assert_eq!(log.borrow().calls, vec![Call::Back, Call::Forward, Call::Reload]);
}

fn phone() -> Emulation {
    Emulation { viewport: Some((390.0, 844.0)), mobile: true, color_scheme: ColorScheme::Dark }
}

#[test]
fn emulation_applies_to_awake_page_and_reloads_when_user_agent_changes() {
    let (mut b, log, t0) = setup(None);
    let (_, active) = two_tabs(&mut b, t0);
    b.take_changes();
    log.borrow_mut().calls.clear();
    assert!(b.set_emulation(active, phone()), "ganti user agent harus memuat ulang");
    assert_eq!(log.borrow().calls, vec![Call::Scheme(ColorScheme::Dark), Call::MobileUa(true), Call::Reload]);
    assert!(b.take_changes().contains(&UiChange::Layout));
    assert_eq!(b.active_viewport(), Some((390.0, 844.0)));

    log.borrow_mut().calls.clear();
    let light = Emulation { color_scheme: ColorScheme::Light, ..phone() };
    assert!(!b.set_emulation(active, light), "hanya warna yang berubah: tanpa muat ulang");
    assert_eq!(log.borrow().calls, vec![Call::Scheme(ColorScheme::Light)]);
    assert!(!b.take_changes().contains(&UiChange::Layout), "viewport tidak berubah");
}

#[test]
fn emulation_of_background_tab_does_not_relayout_the_window() {
    let (mut b, _log, t0) = setup(None);
    let (a, _) = two_tabs(&mut b, t0);
    b.take_changes();
    b.set_emulation(a, phone());
    assert!(!b.take_changes().contains(&UiChange::Layout));
    assert_eq!(b.active_viewport(), None);
    b.activate(a, t0);
    assert_eq!(b.active_viewport(), Some((390.0, 844.0)));
}

#[test]
fn emulation_survives_sleep_and_is_applied_before_loading() {
    let (mut b, log, t0) = setup(None);
    let (a, active) = two_tabs(&mut b, t0);
    b.set_emulation(a, phone());
    assert!(b.request_sleep(a));
    b.handle_event(a, PageEvent::Activity { media: false, draft: false }, t0);
    assert!(b.page(a).is_none());
    log.borrow_mut().calls.clear();
    b.activate(a, t0);
    let calls = log.borrow().calls.clone();
    let load = calls.iter().position(|c| matches!(c, Call::Load(_))).expect("tab dimuat ulang");
    let ua = calls.iter().position(|c| *c == Call::MobileUa(true)).expect("user agent HP dipasang lagi");
    let scheme = calls.iter().position(|c| *c == Call::Scheme(ColorScheme::Dark)).expect("mode gelap dipasang lagi");
    assert!(ua < load && scheme < load, "emulasi harus dipasang sebelum memuat: {calls:?}");
    let _ = active;
}

#[test]
fn default_emulation_adds_no_engine_calls_on_wake() {
    let (mut b, log, t0) = setup(None);
    assert!(b.navigate("a.com", t0));
    assert!(!log.borrow().calls.iter().any(|c| matches!(c, Call::MobileUa(_) | Call::Scheme(_))));
}

#[test]
fn http3_hints_forgotten_at_start_tick_and_navigation_when_disabled() {
    let (mut b, log, t0) = setup(None);
    let at_start = log.borrow().http3_forgets;
    assert_eq!(at_start, 1, "dihapus saat browser dibuat");
    assert!(b.navigate("a.com", t0));
    let after_navigate = log.borrow().http3_forgets;
    assert!(after_navigate >= 2, "dihapus sebelum navigasi");
    b.tick(t0 + secs(30), Pressure::Normal);
    assert!(log.borrow().http3_forgets > after_navigate, "dihapus setiap tick");
}

#[test]
fn http3_hints_kept_when_enabled() {
    let log = Shared::default();
    let t0 = Instant::now();
    let settings = Settings { http3_enabled: true, ..Settings::default() };
    let mut b = Browser::new(
        FakeEngine(log.clone()),
        settings,
        &SpacesFile::personal_default(),
        History::new(),
        Box::new(|_| Box::new(|_| {})),
        t0,
    );
    assert!(b.navigate("a.com", t0));
    b.tick(t0 + secs(30), Pressure::Normal);
    assert_eq!(log.borrow().http3_forgets, 0);
}

#[test]
fn toggle_pin_moves_between_today_and_pinned() {
    let (mut b, _log, t0) = setup(None);
    let (a, _) = two_tabs(&mut b, t0);
    assert!(b.toggle_pin(a));
    assert_eq!(b.tabs().get(a).unwrap().kind, TabKind::Pinned);
    assert_eq!(b.tabs().iter().next().unwrap().id, a);
    assert!(b.toggle_pin(a));
    assert_eq!(b.tabs().get(a).unwrap().kind, TabKind::Today);
    assert_eq!(b.tabs().section(TabKind::Today).next().unwrap().id, a);
}

#[test]
fn toggle_favorite_moves_to_end_of_favorites() {
    let (mut b, _log, t0) = setup(None);
    let (a, bb) = two_tabs(&mut b, t0);
    assert!(b.toggle_favorite(a));
    assert!(b.toggle_favorite(bb));
    let favs: Vec<TabId> = b.tabs().section(TabKind::Favorite).map(|t| t.id).collect();
    assert_eq!(favs, vec![a, bb]);
    assert!(b.toggle_favorite(a));
    assert_eq!(b.tabs().get(a).unwrap().kind, TabKind::Today);
    assert_eq!(b.tabs().section(TabKind::Today).next().unwrap().id, a);
}

#[test]
fn toggle_pin_on_favorite_moves_it_to_pinned_keeping_saved_url() {
    let (mut b, _log, t0) = setup(None);
    let (_a, bb) = two_tabs(&mut b, t0);
    assert!(b.toggle_favorite(bb));
    assert!(b.toggle_pin(bb));
    let tab = b.tabs().get(bb).unwrap();
    assert_eq!(tab.kind, TabKind::Pinned);
    assert_eq!(tab.saved_url.as_ref().unwrap().as_str(), "https://b.com/");
}

#[test]
fn spaces_file_keeps_other_spaces() {
    use crate::spaces_file::{SpaceTab, SpacesFile, StoreRef};
    let mut file = SpacesFile::personal_default();
    let mut work = file.spaces[0].clone();
    work.id = 2;
    work.name = "Work".into();
    work.store = StoreRef::Identified("1B4E28BA-2FA1-11D2-883F-0016D3CCA427".into());
    work.active_index = Some(0);
    work.tabs = vec![SpaceTab {
        kind: TabKind::Today,
        url: "https://w.com/".into(),
        title: String::new(),
        scroll_y: 0.0,
        saved_url: None,
        saved_title: String::new(),
    }];
    file.spaces.push(work.clone());
    file.active_space = 0;
    let (mut b, _log, t0) = setup(Some(&file));
    assert!(b.navigate("a.com", t0));
    let out = b.spaces_file();
    assert_eq!(out.spaces.len(), 2);
    assert_eq!(out.active_space, 0);
    assert_eq!(out.spaces[1], work);
    assert_eq!(out.spaces[0].tabs[0].url, "https://a.com/");
}

#[test]
fn closing_pinned_tab_drops_page_and_wake_is_not_a_visit() {
    let (mut b, log, t0) = setup(None);
    b.set_clock(Box::new(|| 1_000));
    let (a, bb) = two_tabs(&mut b, t0);
    b.handle_event(a, PageEvent::LoadFinished, t0);
    b.handle_event(bb, PageEvent::LoadFinished, t0);
    assert_eq!(visits(&b, "https://a.com/"), 1);
    assert!(b.toggle_pin(a));
    b.activate(a, t0);
    b.close_tab(a, t0);
    assert!(b.page(a).is_none());
    let tab = b.tabs().get(a).unwrap();
    assert_eq!(tab.kind, TabKind::Pinned);
    assert!(!tab.awake);
    let live = log.borrow().live;
    b.activate(a, t0);
    assert!(b.page(a).is_some());
    assert_eq!(log.borrow().live, live + 1);
    b.handle_event(a, PageEvent::LoadFinished, t0);
    assert_eq!(visits(&b, "https://a.com/"), 1);
}

#[test]
fn load_finished_emits_loaded_only_for_http_pages() {
    let (mut b, _log, t0) = setup(None);
    let a = b.tabs().active();
    assert!(b.navigate("a.com", t0));
    b.take_changes();
    b.handle_event(a, PageEvent::LoadFinished, t0);
    assert!(b.take_changes().contains(&UiChange::Loaded(a)));
    assert!(b.navigate_url(a, u("about:blank"), false, t0));
    b.take_changes();
    b.handle_event(a, PageEvent::LoadFinished, t0);
    assert!(!b.take_changes().iter().any(|c| matches!(c, UiChange::Loaded(_))));
}

#[test]
fn place_tab_marks_session_dirty() {
    let (mut b, _log, t0) = setup(None);
    let (a, _) = two_tabs(&mut b, t0);
    b.session_if_dirty();
    assert!(!b.place_tab(TabId(9999), TabKind::Pinned, 0));
    assert!(b.session_if_dirty().is_none());
    assert!(b.place_tab(a, TabKind::Pinned, 0));
    assert!(b.session_if_dirty().is_some());
    assert!(b.take_changes().contains(&UiChange::Tabs));
}

#[test]
fn new_restores_kinds_and_wakes_only_active() {
    use crate::spaces_file::{SpaceTab, SpacesFile};
    let tab = |kind: TabKind, url: &str| SpaceTab {
        kind,
        url: url.into(),
        title: String::new(),
        scroll_y: 0.0,
        saved_url: None,
        saved_title: String::new(),
    };
    let mut file = SpacesFile::personal_default();
    file.spaces[0].tabs = vec![
        tab(TabKind::Pinned, "https://p.com/"),
        tab(TabKind::Today, "https://a.com/"),
        tab(TabKind::Today, "https://b.com/"),
    ];
    file.spaces[0].active_index = Some(2);
    let (b, log, _t0) = setup(Some(&file));
    let kinds: Vec<TabKind> = b.tabs().iter().map(|t| t.kind).collect();
    assert_eq!(kinds, vec![TabKind::Pinned, TabKind::Today, TabKind::Today]);
    assert_eq!(log.borrow().live, 1);
    assert!(has(&log, Call::Load("https://b.com/".into())));
    assert_eq!(b.space().name, "Personal");
}

#[test]
fn loading_and_progress_events_update_tab_and_ui_changes() {
    let (mut b, _log, t0) = setup(None);
    let a = b.open_tab("https://a.com/", true, t0).unwrap();
    b.take_changes();

    // ProgressChanged hanya memicu Nav (tanpa menggambar ulang seluruh sidebar).
    b.handle_event(a, PageEvent::ProgressChanged(0.45), t0);
    assert!((b.tabs().get(a).unwrap().progress - 0.45).abs() < 1e-6);
    let changes = b.take_changes();
    assert!(changes.contains(&UiChange::Nav));
    assert!(!changes.contains(&UiChange::Tabs));

    // Nilai di luar rentang dibatasi; NaN diabaikan.
    b.handle_event(a, PageEvent::ProgressChanged(f64::NAN), t0);
    assert!((b.tabs().get(a).unwrap().progress - 0.45).abs() < 1e-6);
    b.handle_event(a, PageEvent::ProgressChanged(1.5), t0);
    assert_eq!(b.tabs().get(a).unwrap().progress, 1.0);
    b.take_changes();

    // LoadingChanged(false) mereset progress dan memicu Tabs + Nav.
    b.handle_event(a, PageEvent::LoadingChanged(false), t0);
    let tab = b.tabs().get(a).unwrap();
    assert!(!tab.loading);
    assert_eq!(tab.progress, 0.0);
    let changes = b.take_changes();
    assert!(changes.contains(&UiChange::Tabs));
    assert!(changes.contains(&UiChange::Nav));

    // Navigasi baru pada tab yang sudah bangun langsung menandai loading.
    assert!(b.navigate_url(a, u("https://b.com/"), true, t0));
    let tab = b.tabs().get(a).unwrap();
    assert!(tab.loading);
    assert_eq!(tab.progress, 0.0);
    b.take_changes();

    // LoadFailed menghentikan loading, mereset progress, dan memperbarui sidebar.
    b.handle_event(a, PageEvent::LoadFailed("offline".into()), t0);
    let tab = b.tabs().get(a).unwrap();
    assert!(!tab.loading);
    assert_eq!(tab.progress, 0.0);
    let changes = b.take_changes();
    assert!(changes.contains(&UiChange::Tabs));
    assert!(changes.contains(&UiChange::Nav));
}

#[test]
fn cycle_theme_toggles_presets_and_marks_session_dirty() {
    let (mut b, _log, _t0) = setup(None);
    assert_eq!(b.space().theme, "personal");
    let _ = b.session_if_dirty();
    b.take_changes();

    let expected: Vec<&str> =
        crate::theme::PRESETS.iter().skip(1).map(|t| t.id).chain(std::iter::once("personal")).collect();
    for (i, id) in expected.iter().enumerate() {
        assert_eq!(b.cycle_theme().id, *id);
        assert_eq!(b.space().theme, *id);
        assert!(b.take_changes().contains(&UiChange::Space));
        if i == 0 {
            let saved = b.session_if_dirty().expect("sesi kotor setelah ganti tema");
            assert_eq!(saved.spaces[0].theme, *id);
        }
    }
}

// ---- Test Stage 2: Multi-Space, isolasi store, riwayat per Space, MCP ----

#[test]
fn store_isolation_uses_exact_store_ref_per_space() {
    let initial = SpacesFile::default_spaces();
    let work_store = initial.spaces[1].store.clone();
    let (mut b, log, t0) = setup(Some(&initial));

    // Personal memakai StoreRef::Default.
    assert!(b.navigate("personal.example", t0));
    assert_eq!(log.borrow().created_stores, vec![StoreRef::Default]);

    // Pindah ke Work: tab baru di Work memakai StoreRef::Identified(uuid).
    assert!(b.switch_space(1, t0));
    assert_eq!(b.space().name, "Work");
    assert!(b.navigate("work.example", t0));
    assert_eq!(log.borrow().created_stores, vec![StoreRef::Default, work_store.clone()]);

    // Buka tab latar di Work tetap memakai store Work.
    b.open_tab("work2.example", false, t0).unwrap();
    assert_eq!(log.borrow().created_stores, vec![StoreRef::Default, work_store.clone(), work_store]);
}

#[test]
fn open_in_new_tab_uses_emitting_pages_space_and_store_even_when_inactive() {
    let initial = SpacesFile::default_spaces();
    let work_store = initial.spaces[1].store.clone();
    let (mut b, log, t0) = setup(Some(&initial));

    // Buka halaman di Personal, lalu pindah ke Work dan buka halaman di Work.
    assert!(b.navigate("personal.example", t0));
    assert!(b.switch_space(1, t0));
    let work_tab = b.tabs().active();
    assert!(b.navigate("work.example", t0));
    log.borrow_mut().created_stores.clear();

    // Saat Work aktif: OpenInNewTab membuka dan mengaktifkan tab baru di Work dengan store Work.
    b.handle_event(work_tab, PageEvent::OpenInNewTab(u("https://work.example/popup1")), t0);
    assert_eq!(b.active_space_index(), 1);
    assert_eq!(b.tabs().get(b.tabs().active()).unwrap().url.as_ref().unwrap().as_str(), "https://work.example/popup1");
    assert_eq!(log.borrow().created_stores, vec![work_store.clone()]);

    // Pindah kembali ke Personal; halaman Work yang masih bangun mengirim OpenInNewTab.
    // Login TIDAK boleh bocor ke Personal: tab baru masuk ke Work dengan store Work!
    assert!(b.switch_space(0, t0));
    log.borrow_mut().created_stores.clear();
    b.handle_event(work_tab, PageEvent::OpenInNewTab(u("https://work.example/popup2")), t0);
    assert_eq!(b.active_space_index(), 0, "Space aktif pengguna tidak dibajak");
    assert_eq!(log.borrow().created_stores, vec![work_store]);
    assert!(
        b.tabs().iter().all(|t| t.url.as_ref().map(|u| u.as_str()) != Some("https://work.example/popup2")),
        "tab dari Work tidak boleh muncul di Personal"
    );
    assert!(b.switch_space(1, t0));
    assert!(b.tabs().iter().any(|t| t.url.as_ref().map(|u| u.as_str()) == Some("https://work.example/popup2")));
}

#[test]
fn tab_ids_are_globally_unique_across_all_spaces() {
    use crate::spaces_file::SpaceTab;
    use std::collections::HashSet;

    let mut file = SpacesFile::default_spaces();
    let mk = |url: &str| SpaceTab {
        kind: TabKind::Today,
        url: url.into(),
        title: String::new(),
        scroll_y: 0.0,
        saved_url: None,
        saved_title: String::new(),
    };
    file.spaces[0].tabs = vec![mk("https://p1.example/"), mk("https://p2.example/")];
    file.spaces[1].tabs = vec![mk("https://w1.example/"), mk("https://w2.example/")];

    let (mut b, _log, t0) = setup(Some(&file));
    b.open_tab("https://p3.example/", false, t0);
    let side = b.create_space("Side", "forest", t0).unwrap();
    b.switch_space_by_id(side, t0);
    b.open_tab("https://s1.example/", true, t0);

    let all_ids: Vec<TabId> = b.all_tabs().map(|(_, t, _)| t.id).collect();
    let unique: HashSet<TabId> = all_ids.iter().copied().collect();
    assert_eq!(all_ids.len(), unique.len(), "TabId harus unik secara global: {all_ids:?}");
    assert!(all_ids.len() >= 6);
}

#[test]
fn switch_space_preserves_last_active_tab_and_emits_ui_changes() {
    let initial = SpacesFile::default_spaces();
    let (mut b, _log, t0) = setup(Some(&initial));

    let p1 = b.open_tab("https://p1.example/", true, t0).unwrap();
    let p2 = b.open_tab("https://p2.example/", true, t0).unwrap();
    b.activate(p1, t0);
    assert_eq!(b.tabs().active(), p1);

    b.take_changes();
    assert!(b.next_space(t0));
    assert_eq!(b.active_space_index(), 1);
    let changes = b.take_changes();
    assert!(changes.contains(&UiChange::Space));
    assert!(changes.contains(&UiChange::Tabs));
    assert!(changes.contains(&UiChange::Active));
    assert!(changes.contains(&UiChange::Nav));
    assert!(changes.contains(&UiChange::History));

    let w1 = b.open_tab("https://w1.example/", true, t0).unwrap();
    let w2 = b.open_tab("https://w2.example/", true, t0).unwrap();
    assert_eq!(b.tabs().active(), w2);

    // Kembali ke Personal lewat prev_space: p1 tetap tab aktif Personal.
    assert!(b.prev_space(t0));
    assert_eq!(b.active_space_index(), 0);
    assert_eq!(b.tabs().active(), p1);
    assert_ne!(b.tabs().active(), p2);

    // Melingkar dari Personal (0) ke belakang -> Work (1): w2 tetap aktif.
    assert!(b.prev_space(t0));
    assert_eq!(b.active_space_index(), 1);
    assert_eq!(b.tabs().active(), w2);
    assert_ne!(b.tabs().active(), w1);
}

#[test]
fn create_rename_theme_and_delete_space_lifecycle() {
    use crate::spaces_file::is_valid_uuid;

    let initial = SpacesFile::default_spaces();
    let StoreRef::Identified(work_uuid) = initial.spaces[1].store.clone() else { panic!() };
    let (mut b, log, t0) = setup(Some(&initial));

    // Buat Space baru.
    assert_eq!(b.create_space("   ", "forest", t0), None);
    let research_id = b.create_space("Research", "forest", t0).unwrap();
    assert_eq!(b.spaces().len(), 3);
    let research_meta = b.space_by_id(research_id).unwrap().clone();
    assert_eq!((research_meta.name.as_str(), research_meta.theme.as_str()), ("Research", "forest"));
    let StoreRef::Identified(research_uuid) = research_meta.store.clone() else { panic!() };
    assert!(is_valid_uuid(&research_uuid));
    assert!(b.take_changes().contains(&UiChange::Space));

    // Ganti nama & tema.
    assert!(!b.rename_space(research_id, "   "));
    assert!(b.rename_space(research_id, "Lab"));
    assert!(!b.rename_space(research_id, "Lab"));
    assert_eq!(b.space_by_id(research_id).unwrap().name, "Lab");
    assert!(b.set_space_theme(research_id, "ember"));
    assert_eq!(b.space_by_id(research_id).unwrap().theme, "ember");
    assert!(b.take_changes().contains(&UiChange::Space));

    // Buka tab di Lab, lalu hapus Lab saat aktif: halaman harus ditutup SEBELUM remove_store dipanggil.
    assert!(b.switch_space_by_id(research_id, t0));
    assert!(b.navigate("https://lab.example/", t0));
    assert_eq!(log.borrow().live_per_store.get(&research_meta.store).copied(), Some(1));
    let deleted = b.delete_space(research_id, t0).unwrap();
    assert_eq!(deleted.id, research_id);
    assert_eq!(log.borrow().removed_stores, vec![(research_uuid, 0)], "semua page harus dilepas sebelum remove_store");
    assert_eq!(b.spaces().len(), 2);

    // Hapus Personal (StoreRef::Default): halaman ditutup SEBELUM clear_store(Default).
    assert!(b.switch_space(0, t0));
    assert!(b.navigate("https://personal.example/", t0));
    let personal_id = b.space().id;
    assert!(b.delete_space(personal_id, t0).is_some());
    assert_eq!(log.borrow().cleared_stores, vec![(StoreRef::Default, 0)]);
    assert_eq!(b.spaces().len(), 1);
    assert_eq!(b.space().name, "Work");
    assert_eq!(b.space().store, StoreRef::Identified(work_uuid));

    // Space terakhir TIDAK boleh dihapus!
    let last_id = b.space().id;
    assert!(b.delete_space(last_id, t0).is_none());
    assert_eq!(b.spaces().len(), 1);
}

#[test]
fn reopen_closed_tab_restores_in_original_space_and_store() {
    let initial = SpacesFile::default_spaces();
    let work_store = initial.spaces[1].store.clone();
    let (mut b, log, t0) = setup(Some(&initial));

    let p = b.open_tab("https://personal.example/doc", true, t0).unwrap();
    b.close_tab(p, t0);

    assert!(b.switch_space(1, t0));
    let w = b.open_tab("https://work.example/secret", true, t0).unwrap();
    b.close_tab(w, t0);

    // Kembali ke Personal lalu tekan ⇧⌘T dua kali.
    assert!(b.switch_space(0, t0));
    log.borrow_mut().created_stores.clear();

    // Pertama: membuka ulang tab Work di Space Work dengan store Work!
    let reopened_w = b.reopen_closed_tab(t0).unwrap();
    assert_eq!(b.active_space_index(), 1);
    assert_eq!(b.tabs().active(), reopened_w);
    assert_eq!(b.tabs().get(reopened_w).unwrap().url.as_ref().unwrap().as_str(), "https://work.example/secret");
    assert_eq!(log.borrow().created_stores, vec![work_store]);

    // Kedua: membuka ulang tab Personal di Space Personal dengan store Default!
    log.borrow_mut().created_stores.clear();
    let reopened_p = b.reopen_closed_tab(t0).unwrap();
    assert_eq!(b.active_space_index(), 0);
    assert_eq!(b.tabs().active(), reopened_p);
    assert_eq!(b.tabs().get(reopened_p).unwrap().url.as_ref().unwrap().as_str(), "https://personal.example/doc");
    assert_eq!(log.borrow().created_stores, vec![StoreRef::Default]);

    // Jika Space dihapus setelah tab-nya ditutup, entri itu dibuang dari stack tutup.
    assert!(b.switch_space(1, t0));
    let w_active = b.tabs().active();
    b.close_tab(w_active, t0);
    let work_id = b.space().id;
    assert!(b.delete_space(work_id, t0).is_some());
    assert!(b.reopen_closed_tab(t0).is_none());
}

#[test]
fn move_tab_to_space_reopens_today_in_target_store_and_moves_pinned_or_favorite_slot() {
    let initial = SpacesFile::default_spaces();
    let work_id = initial.spaces[1].id;
    let work_store = initial.spaces[1].store.clone();
    let (mut b, log, t0) = setup(Some(&initial));

    // Siapkan tab tetap di Personal, plus Today, Pinned (berpindah dari saved_url), dan Favorite (unloaded).
    let stay_id = b.open_tab("https://stay.example/", true, t0).unwrap();
    let today_id = b.open_tab("https://today.example/", true, t0).unwrap();
    let pin_id = b.open_tab("https://mail.example/inbox", true, t0).unwrap();
    b.handle_event(pin_id, PageEvent::TitleChanged("Mail".into()), t0);
    assert!(b.toggle_pin(pin_id));
    assert!(b.navigate_url(pin_id, u("https://mail.example/thread/42"), false, t0));

    let fav_id = b.open_tab("https://fav.example/", true, t0).unwrap();
    assert!(b.toggle_favorite(fav_id));
    b.close_tab(fav_id, t0); // unload favorite (tetap jadi slot tidur)
    assert!(!b.tabs().get(fav_id).unwrap().awake);
    b.activate(stay_id, t0);

    // 1. Pindahkan tab Today ke Work: dibuka ulang dengan store Work dan dihapus dari Personal.
    log.borrow_mut().created_stores.clear();
    let moved_today = b.move_tab_to_space(today_id, work_id, t0).unwrap();
    assert!(b.tab(today_id).is_none());
    assert!(b.page(today_id).is_none());
    assert_eq!(log.borrow().created_stores, vec![work_store.clone()]);
    let (space, tab) = b.tab(moved_today).unwrap();
    assert_eq!(space.id, work_id);
    assert_eq!(tab.kind, TabKind::Today);
    assert_eq!(tab.url.as_ref().unwrap().as_str(), "https://today.example/");
    assert!(tab.awake);

    // 2. Pindahkan slot Pinned (yang sedang bangun) ke Work: slot pindah utuh, hilang dari Personal!
    log.borrow_mut().created_stores.clear();
    let moved_pin = b.move_tab_to_space(pin_id, work_id, t0).unwrap();
    assert!(b.tab(pin_id).is_none(), "slot Pinned tidak boleh tertinggal di Space asal");
    assert_eq!(log.borrow().created_stores, vec![work_store.clone()]);
    let (space, tab) = b.tab(moved_pin).unwrap();
    assert_eq!(space.id, work_id);
    assert_eq!(tab.kind, TabKind::Pinned);
    assert_eq!(tab.url.as_ref().unwrap().as_str(), "https://mail.example/thread/42");
    assert_eq!(tab.saved_url.as_ref().unwrap().as_str(), "https://mail.example/inbox");
    assert_eq!(tab.saved_title, "Mail");

    // 3. Pindahkan slot Favorite (yang sedang unload/tidur) ke Work: tetap unload sampai dibuka di Work.
    log.borrow_mut().created_stores.clear();
    let moved_fav = b.move_tab_to_space(fav_id, work_id, t0).unwrap();
    assert!(b.tab(fav_id).is_none());
    assert!(log.borrow().created_stores.is_empty(), "slot unloaded tidak langsung bangun saat dipindah");
    let (_, tab) = b.tab(moved_fav).unwrap();
    assert_eq!(tab.kind, TabKind::Favorite);
    assert!(!tab.awake);

    // Mengaktifkan slot Favorite itu berpindah ke Work dan membangunkannya di store Work.
    b.activate(moved_fav, t0);
    assert_eq!(b.active_space_index(), 1);
    assert_eq!(log.borrow().created_stores, vec![work_store]);

    // Pindah ke Space yang sama ditolak.
    assert!(b.move_tab_to_space(moved_fav, work_id, t0).is_none());
}

#[test]
fn global_sleep_counts_awake_tabs_across_all_spaces_and_sleeps_inactive_space_tabs() {
    let initial = SpacesFile::default_spaces();
    let (mut b, log, t0) = setup(Some(&initial)); // max_awake = 3, sleep_idle_secs = 300

    // Personal: 2 tab bangun (p1 lama, p2 lebih baru).
    let p1 = b.open_tab("https://p1.example/", true, t0).unwrap();
    let p2 = b.open_tab("https://p2.example/", true, t0 + secs(10)).unwrap();

    // Pindah ke Work pada t0 + 20s: buka w1 dan w2 (total 4 tab bangun > max_awake 3!).
    assert!(b.switch_space(1, t0 + secs(20)));
    let _w1 = b.open_tab("https://w1.example/", true, t0 + secs(20)).unwrap();
    let _w2 = b.open_tab("https://w2.example/", true, t0 + secs(30)).unwrap();

    // p1 (paling lama tidak dilihat di Personal) langsung ditandai sleep_pending karena batas global 3.
    assert!(b.tab(p1).unwrap().1.sleep_pending);
    b.handle_event(p1, PageEvent::Activity { media: false, draft: false }, t0 + secs(30));
    assert!(!b.tab(p1).unwrap().1.awake);
    assert_eq!(log.borrow().live, 3);

    // Setelah lewat idle_after (300s) sejak meninggalkan Personal (t0 + 20s),
    // p2 (tab aktif di Space tidak aktif) ikut ditidurkan!
    let later = t0 + secs(330);
    b.tick(later, Pressure::Normal);
    assert!(b.tab(p2).unwrap().1.sleep_pending, "tab aktif di Space latar tetap dihitung unseen");
    b.handle_event(p2, PageEvent::Activity { media: false, draft: false }, later);
    assert!(!b.tab(p2).unwrap().1.awake);
}

#[test]
fn per_space_history_isolation_dirty_tracking_and_cross_space_search() {
    let initial = SpacesFile::default_spaces();
    let (mut b, _log, t0) = setup(Some(&initial));
    let clock_val = Rc::new(std::cell::Cell::new(1_000u64));
    let c = clock_val.clone();
    b.set_clock(Box::new(move || c.get()));

    // Kunjungan di Personal (t=1000).
    let p = b.open_tab("https://personal.example/recipe", true, t0).unwrap();
    b.handle_event(p, PageEvent::TitleChanged("Nasi Goreng".into()), t0);
    b.handle_event(p, PageEvent::LoadFinished, t0);

    // Pindah ke Work, kunjungan di Work (t=2000).
    assert!(b.switch_space(1, t0));
    clock_val.set(2_000);
    let w = b.open_tab("https://work.example/roadmap", true, t0).unwrap();
    b.handle_event(w, PageEvent::TitleChanged("Q4 Roadmap".into()), t0);
    b.handle_event(w, PageEvent::LoadFinished, t0);

    // Kembali ke Personal: event LoadFinished dari tab Work di latar tetap masuk ke riwayat Work!
    assert!(b.switch_space(0, t0));
    clock_val.set(3_000);
    assert!(b.navigate_tab(w, "https://work.example/spec", t0));
    b.handle_event(w, PageEvent::TitleChanged("Design Spec".into()), t0);
    b.handle_event(w, PageEvent::LoadFinished, t0);

    // Riwayat masing-masing Space terpisah.
    assert_eq!(b.history().len(), 1);
    assert_eq!(b.history().entries()[0].url, "https://personal.example/recipe");
    let work_id = b.spaces()[1].id;
    assert_eq!(b.history_for_space(work_id).unwrap().len(), 2);

    // Saran address bar di Personal TIDAK membocorkan riwayat atau tab Work.
    let s = b.suggest("roadmap", true);
    assert!(s.rows.iter().all(|item| item.url.as_ref().is_none_or(|url| !url.as_str().contains("work.example"))));

    // Penyimpanan dirty per Space menghasilkan berkas yang tepat.
    let dirty = b.history_bytes_if_dirty_for_spaces();
    assert_eq!(dirty.len(), 2);
    assert_eq!(dirty[0].0.history_filename(), "history.json");
    assert_eq!(dirty[1].0.history_filename(), "history-2.json");
    assert!(b.history_bytes_if_dirty_for_spaces().is_empty());

    // Pencarian lintas Space bawaan: semua Space, terbaru dulu, dengan nama Space.
    let (hits, total) = b.search_history_across_spaces("", None, None, 0, 10).unwrap();
    assert_eq!(total, 3);
    assert_eq!(
        hits.iter().map(|(s, e)| (*s, e.url.as_str())).collect::<Vec<_>>(),
        vec![
            ("Work", "https://work.example/spec"),
            ("Work", "https://work.example/roadmap"),
            ("Personal", "https://personal.example/recipe"),
        ]
    );

    // Format JSON MCP menyertakan field `space`.
    let json_out = crate::history::search_json_with_space(&hits, total, |_| 0);
    assert_eq!(json_out["entries"][0]["space"], "Work");
    assert_eq!(json_out["entries"][2]["space"], "Personal");

    // Filter satu Space (case-insensitive) & tolak Space tidak dikenal.
    let (work_hits, work_total) = b.search_history_across_spaces("roadmap", Some("work"), None, 0, 10).unwrap();
    assert_eq!(work_total, 1);
    assert_eq!(work_hits[0].0, "Work");
    assert!(b.search_history_across_spaces("", Some("TidakAda"), None, 0, 10).is_err());

    // Clear History hanya menghapus Space aktif (Personal); riwayat Work tetap utuh!
    assert_eq!(b.clear_history_since(None), 1);
    assert!(b.history().is_empty());
    assert_eq!(b.history_for_space(work_id).unwrap().len(), 2);
}

#[test]
fn mcp_open_tab_in_space_activate_cross_space_and_all_tabs() {
    let initial = SpacesFile::default_spaces();
    let work_store = initial.spaces[1].store.clone();
    let (mut b, log, t0) = setup(Some(&initial));

    let p = b.open_tab("https://personal.example/", true, t0).unwrap();
    log.borrow_mut().created_stores.clear();

    // open_tab_in_space dengan activate=false di Work: tidak pindah Space, tapi pakai store Work.
    let w = b.open_tab_in_space(Some("Work"), "https://work.example/", false, t0).unwrap().unwrap();
    assert_eq!(b.active_space_index(), 0);
    assert_eq!(log.borrow().created_stores, vec![work_store]);

    // open_tab_in_space dengan Space tidak dikenal menghasilkan error.
    assert!(b.open_tab_in_space(Some("Ghost"), "https://x.example/", true, t0).is_err());

    // all_tabs melaporkan semua tab lintas Space dengan hanya satu tab aktif global.
    let all: Vec<(&str, TabId, bool)> = b.all_tabs().map(|(s, t, active)| (s.name.as_str(), t.id, active)).collect();
    assert!(all.contains(&("Personal", p, true)));
    assert!(all.contains(&("Work", w, false)));
    assert_eq!(all.iter().filter(|(_, _, a)| *a).count(), 1);

    // activate tab di Space lain otomatis berpindah ke Space tersebut.
    b.activate(w, t0);
    assert_eq!(b.active_space_index(), 1);
    assert_eq!(b.tabs().active(), w);
}

#[test]
fn multi_space_roundtrip_wakes_only_active_tab_of_active_space() {
    let initial = SpacesFile::default_spaces();
    let work_store = initial.spaces[1].store.clone();
    let (mut b, _log, t0) = setup(Some(&initial));

    b.open_tab("https://p1.example/", true, t0).unwrap();
    b.switch_space(1, t0);
    b.open_tab("https://w1.example/", true, t0).unwrap();
    b.open_tab("https://w2.example/", true, t0).unwrap();

    let saved = b.spaces_file();
    assert_eq!(saved.active_space, 1);
    assert_eq!(saved.spaces.len(), 2);

    let (b2, log2, _t0) = setup(Some(&saved));
    assert_eq!(b2.active_space_index(), 1);
    assert_eq!(b2.space().name, "Work");
    assert_eq!(log2.borrow().live, 1, "hanya tab aktif di Space aktif yang bangun saat restore");
    assert_eq!(log2.borrow().created_stores, vec![work_store]);
    assert!(has(&log2, Call::Load("https://w2.example/".into())));
}

#[test]
fn browser_recovers_orphaned_stores_and_clears_history_by_space_id() {
    let initial = SpacesFile::default_spaces();
    let StoreRef::Identified(work_uuid) = initial.spaces[1].store.clone() else { panic!() };
    let (mut b, _log, t0) = setup(Some(&initial));
    b.set_clock(Box::new(|| 5_000));
    b.take_changes();

    // Pemulihan store yatim melewati UUID yang sudah dipakai dan UUID rusak.
    let orphan = crate::spaces_file::new_store_uuid();
    let added =
        b.recover_orphaned_stores(&[work_uuid.to_ascii_uppercase(), orphan.to_ascii_uppercase(), "nope".into()], t0);
    assert_eq!(added, 1);
    assert_eq!(b.spaces().len(), 3);
    assert_eq!(b.spaces()[2].name, "Recovered Space 1");
    assert_eq!(b.spaces()[2].store, StoreRef::Identified(orphan));
    assert!(b.take_changes().contains(&UiChange::Space));

    // Hapus riwayat Space tertentu lewat space_id walaupun Space lain sedang aktif.
    let personal_id = b.spaces()[0].id;
    let p = b.open_tab("https://personal.example/", true, t0).unwrap();
    b.handle_event(p, PageEvent::LoadFinished, t0);
    assert!(b.switch_space(1, t0));
    let w = b.open_tab("https://work.example/", true, t0).unwrap();
    b.handle_event(w, PageEvent::LoadFinished, t0);

    assert_eq!(b.clear_history_for_space_since(personal_id, None), 1);
    assert!(b.history_for_space(personal_id).unwrap().is_empty());
    assert_eq!(b.history().len(), 1);
    let (meta, bytes) = b.history_bytes_for_space(personal_id).unwrap();
    assert_eq!(meta.history_filename(), "history.json");
    assert!(!bytes.is_empty());
}

#[test]
fn wake_forgets_http3_hints_after_create_page_and_before_load() {
    let initial = SpacesFile::default_spaces();
    let (mut b, log, t0) = setup(Some(&initial));
    assert!(b.switch_space(1, t0));
    log.borrow_mut().trace.clear();

    // Pertama kali membangunkan halaman di store Work:
    // create_page membuka store Work dulu -> forget_http3 -> load.
    assert!(b.open_tab("https://work.example/", true, t0).is_some());
    let trace = log.borrow().trace.clone();
    let create_pos = trace.iter().position(|e| e == "create_page").expect("create_page dipanggil");
    let load_pos = trace.iter().position(|e| e == "load:https://work.example/").expect("load dipanggil");
    assert!(
        trace[create_pos + 1..load_pos].iter().any(|e| e == "forget_http3"),
        "forget_http3 harus dipanggil setelah create_page dan sebelum load: {trace:?}"
    );
}

#[test]
fn move_tab_into_active_space_emits_ui_changes_and_wakes_if_active() {
    let initial = SpacesFile::default_spaces();
    let work_id = initial.spaces[1].id;
    let work_store = initial.spaces[1].store.clone();
    let (mut b, log, t0) = setup(Some(&initial));

    // Siapkan slot Favorite (unloaded) di Personal.
    let fav_id = b.open_tab("https://fav.example/", true, t0).unwrap();
    assert!(b.toggle_favorite(fav_id));
    b.close_tab(fav_id, t0);
    assert!(!b.tab(fav_id).unwrap().1.awake);

    // Pindah ke Work (masih kosong / blank tab aktif).
    assert!(b.switch_space(1, t0));
    b.take_changes();
    log.borrow_mut().created_stores.clear();

    // Pindahkan slot Favorite unloaded dari Personal (tidak aktif) MASUK ke Work (aktif & kosong):
    // menjadi tab aktif Work, bangun di store Work, dan memicu Tabs + Active + Nav.
    let moved = b.move_tab_to_space(fav_id, work_id, t0).unwrap();
    assert_eq!(b.tabs().active(), moved);
    assert!(b.tabs().get(moved).unwrap().awake);
    assert_eq!(log.borrow().created_stores, vec![work_store]);
    let changes = b.take_changes();
    assert!(changes.contains(&UiChange::Tabs));
    assert!(changes.contains(&UiChange::Active));
    assert!(changes.contains(&UiChange::Nav));
}

#[test]
fn command_bar_tabs_orders_active_space_first_and_respects_exclude_active() {
    let initial = SpacesFile::default_spaces();
    let (mut b, _log, t0) = setup(Some(&initial));

    // Buka 2 tab di Personal (p2 aktif) dan 2 tab di Work (w2 terakhir aktif di Work).
    let p1 = b.open_tab("https://p1.example/", true, t0).unwrap();
    let p2 = b.open_tab("https://p2.example/", true, t0).unwrap();
    assert!(b.switch_space(1, t0));
    let w1 = b.open_tab("https://w1.example/", true, t0).unwrap();
    let w2 = b.open_tab("https://w2.example/", true, t0).unwrap();
    // Kembali ke Personal: p2 aktif, Space Personal juga masih punya blank placeholder.
    assert!(b.switch_space(0, t0));
    assert_eq!(b.tabs().active(), p2);

    // exclude_active = true: p2 dilewati, p1 di depan, lalu w2 & w1 dari Work (tanpa tab blank).
    let excluded = b.command_bar_tabs(true);
    let summary: Vec<(TabId, bool, &str)> = excluded.iter().map(|t| (t.id, t.is_active_space, t.space_name)).collect();
    assert_eq!(summary, vec![(p1, true, "Personal"), (w2, false, "Work"), (w1, false, "Work")],);

    // exclude_active = false: p2 ikut muncul di Space aktif.
    let included = b.command_bar_tabs(false);
    let summary_all: Vec<(TabId, bool, &str)> =
        included.iter().map(|t| (t.id, t.is_active_space, t.space_name)).collect();
    assert_eq!(
        summary_all,
        vec![(p2, true, "Personal"), (p1, true, "Personal"), (w2, false, "Work"), (w1, false, "Work")],
    );
}

#[test]
fn activate_tab_across_spaces_switches_space_and_wakes_sleeping_tab() {
    let initial = SpacesFile::default_spaces();
    let work_store = initial.spaces[1].store.clone();
    let (mut b, log, t0) = setup(Some(&initial));

    let p1 = b.open_tab("https://personal.example/", true, t0).unwrap();
    assert!(b.switch_space(1, t0));
    let w1 = b.open_tab("https://work.example/one", true, t0).unwrap();
    let w2 = b.open_tab("https://work.example/two", true, t0).unwrap();

    // Tidurkan w1 (tab latar di Work), lalu kembali ke Personal.
    assert!(b.request_sleep(w1));
    b.handle_event(w1, PageEvent::Activity { media: false, draft: false }, t0);
    assert!(!b.tab(w1).unwrap().1.awake);
    assert!(b.switch_space(0, t0));
    assert_eq!(b.tabs().active(), p1);
    b.take_changes();
    log.borrow_mut().created_stores.clear();

    // Tab tidak dikenal mengembalikan false tanpa mengubah Space.
    assert!(!b.activate_tab_across_spaces(TabId(99_999), t0));
    assert_eq!(b.active_space_index(), 0);

    // Mengaktifkan w1 dari Personal: berpindah ke Work, membangunkan w1 di store Work.
    assert!(b.activate_tab_across_spaces(w1, t0));
    assert_eq!(b.active_space_index(), 1);
    assert_eq!(b.tabs().active(), w1);
    assert_ne!(b.tabs().active(), w2);
    assert!(b.tabs().get(w1).unwrap().awake);
    assert_eq!(log.borrow().created_stores, vec![work_store]);
    let changes = b.take_changes();
    assert!(changes.contains(&UiChange::Space));
    assert!(changes.contains(&UiChange::Active));
    assert!(changes.contains(&UiChange::Tabs));
    assert!(changes.contains(&UiChange::Nav));
    assert!(changes.contains(&UiChange::History));
}

#[test]
fn suggest_command_bar_combines_cross_space_tabs_with_active_space_history_and_commands() {
    let initial = SpacesFile::default_spaces();
    let (mut b, _log, t0) = setup(Some(&initial));

    // Buka tab & riwayat di Personal.
    let p_tab = b.open_tab("https://personal.example/docs", true, t0).unwrap();
    b.handle_event(p_tab, PageEvent::TitleChanged("Personal Docs".into()), t0);
    b.handle_event(p_tab, PageEvent::LoadFinished, t0);

    // Pindah ke Work: buka tab dan catat riwayat khusus Work.
    assert!(b.switch_space(1, t0));
    let w_tab = b.open_tab("https://work.example/docs", true, t0).unwrap();
    b.handle_event(w_tab, PageEvent::TitleChanged("Work Docs".into()), t0);
    b.handle_event(w_tab, PageEvent::LoadFinished, t0);
    let w_hist = b.open_tab("https://work.example/secret-docs", true, t0).unwrap();
    b.handle_event(w_hist, PageEvent::TitleChanged("Work Secret Docs".into()), t0);
    b.handle_event(w_hist, PageEvent::LoadFinished, t0);
    b.close_tab(w_hist, t0);

    // Kembali ke Personal.
    assert!(b.switch_space(0, t0));

    // Input kosong di NewTab mode tidak menampilkan baris.
    let cmds = [CommandCandidate { id: 7, title: "Docs Help", shortcut: "⌘?" }];
    let arch_url = u("https://archived.example/docs");
    let archived = [ArchivedCandidate { title: "Archived Docs", url: &arch_url }];
    assert!(b.suggest_command_bar("", CommandBarMode::NewTab, &archived, &cmds, true).rows.is_empty());

    // Query "docs" di NewTab mode:
    // - Open Tabs menampilkan Personal Docs dulu lalu Work Docs (dengan detail "Work · ...").
    // - History TIDAK boleh membocorkan "Work Secret Docs" dari riwayat Work!
    // - Archived dan Commands masuk pada bagiannya masing-masing.
    let s = b.suggest_command_bar("docs", CommandBarMode::NewTab, &archived, &cmds, false);
    let open_tabs: Vec<&Suggestion> = s.rows.iter().filter(|r| r.section == SuggestionSection::OpenTabs).collect();
    assert_eq!(open_tabs.len(), 2);
    assert_eq!(open_tabs[0].kind, SuggestionKind::SwitchTab(p_tab));
    assert_eq!(open_tabs[1].kind, SuggestionKind::SwitchTab(w_tab));
    assert_eq!(open_tabs[1].detail, "Work · work.example/docs");
    assert!(s.rows.iter().all(|r| r.title != "Work Secret Docs"), "riwayat Work tidak boleh bocor ke Personal");
    assert!(s.rows.iter().any(|r| r.section == SuggestionSection::Archived && r.kind == SuggestionKind::Archived));
    assert!(s.rows.iter().any(|r| r.section == SuggestionSection::Commands && r.kind == SuggestionKind::Command(7)));

    // Di CurrentTab mode, tab aktif p_tab tidak ditawarkan sebagai SwitchTab, tapi w_tab tetap ditawarkan.
    let cur = b.suggest_command_bar("docs", CommandBarMode::CurrentTab, &[], &[], false);
    let cur_tabs: Vec<SuggestionKind> =
        cur.rows.iter().filter(|r| r.section == SuggestionSection::OpenTabs).map(|r| r.kind.clone()).collect();
    assert_eq!(cur_tabs, vec![SuggestionKind::SwitchTab(w_tab)]);
}

#[test]
fn open_suggestion_in_new_tab_and_address_in_new_tab() {
    let initial = SpacesFile::default_spaces();
    let (mut b, _log, t0) = setup(Some(&initial));

    let p1 = b.open_tab("https://p1.example/", true, t0).unwrap();
    assert!(b.switch_space(1, t0));
    let w1 = b.open_tab("https://w1.example/", true, t0).unwrap();
    assert!(b.switch_space(0, t0));

    // Buka saran History di tab baru: tab baru Today di Space aktif, dihitung sebagai ketikan.
    let hist_row = Suggestion {
        section: SuggestionSection::History,
        kind: SuggestionKind::History,
        title: "Docs".into(),
        detail: "docs.rs/url".into(),
        url: Some(u("https://docs.rs/url")),
        fill: "https://docs.rs/url".into(),
    };
    assert!(b.open_suggestion_in_new_tab(&hist_row, t0));
    let new_tab = b.tabs().active();
    assert_ne!(new_tab, p1);
    b.handle_event(new_tab, PageEvent::LoadFinished, t0);
    assert_eq!(hist(&b), vec![("https://docs.rs/url".into(), String::new(), 1, 1)]);

    // Command tidak dinavigasi oleh Browser.
    let cmd_row = Suggestion {
        section: SuggestionSection::Commands,
        kind: SuggestionKind::Command(1),
        title: "Toggle Sidebar".into(),
        detail: "⌘S".into(),
        url: None,
        fill: "Toggle Sidebar".into(),
    };
    assert!(!b.open_suggestion(&cmd_row, t0));
    assert!(!b.open_suggestion_in_new_tab(&cmd_row, t0));

    // open_from_address_in_new_tab membuka alamat ketikan di tab baru Space aktif.
    let typed_id = b.open_from_address_in_new_tab("example.org/hello", t0).unwrap();
    assert_eq!(b.tabs().active(), typed_id);
    b.handle_event(typed_id, PageEvent::LoadFinished, t0);
    assert!(hist(&b).iter().any(|(url, _, _, typed)| url == "https://example.org/hello" && *typed == 1));

    // SwitchTab pada open_suggestion_in_new_tab berpindah ke tab lintas Space (tidak membuka tab baru).
    let switch_row = Suggestion {
        section: SuggestionSection::OpenTabs,
        kind: SuggestionKind::SwitchTab(w1),
        title: "Work".into(),
        detail: "Work · w1.example".into(),
        url: Some(u("https://w1.example/")),
        fill: "https://w1.example/".into(),
    };
    assert!(b.open_suggestion_in_new_tab(&switch_row, t0));
    assert_eq!(b.active_space_index(), 1);
    assert_eq!(b.tabs().active(), w1);
}

// ---- Test Roadmap Features: Zoom, Reload Ignoring Cache, Clear Website Data, Private Window ----

#[test]
fn zoom_steps_clamp_apply_and_reapply_on_wake() {
    let (mut b, log, t0) = setup(None);
    let (a, b_tab) = two_tabs(&mut b, t0);
    assert!((b.active_zoom() - 1.0).abs() < f64::EPSILON);

    // Step up on tab B: 1.0 -> 1.1 -> 1.25
    b.take_changes();
    log.borrow_mut().calls.clear();
    assert!((b.zoom_in() - 1.1).abs() < 1e-9);
    assert_eq!(b.take_changes(), vec![UiChange::Notice("Zoom: 110%".into())]);
    assert!((b.zoom_in() - 1.25).abs() < 1e-9);
    assert_eq!(b.take_changes(), vec![UiChange::Notice("Zoom: 125%".into())]);
    assert_eq!(log.borrow().calls, vec![Call::Zoom(1.1), Call::Zoom(1.25)]);

    // Tab A still has independent zoom 1.0.
    b.activate(a, t0);
    assert!((b.active_zoom() - 1.0).abs() < f64::EPSILON);

    // Put tab B to sleep, then wake it: zoom 1.25 must be re-applied automatically.
    assert!(b.request_sleep(b_tab));
    b.handle_event(b_tab, PageEvent::Activity { media: false, draft: false }, t0);
    assert!(!b.tabs().get(b_tab).unwrap().awake);
    log.borrow_mut().calls.clear();
    b.activate(b_tab, t0);
    assert!(b.tabs().get(b_tab).unwrap().awake);
    assert!((b.active_zoom() - 1.25).abs() < 1e-9);
    let calls = log.borrow().calls.clone();
    let zoom_pos = calls.iter().position(|c| *c == Call::Zoom(1.25)).expect("zoom re-applied on wake");
    let load_pos = calls.iter().position(|c| matches!(c, Call::Load(_))).expect("page loaded");
    assert!(zoom_pos < load_pos, "zoom applied before load");

    // Step up to max and verify clamping at 3.0.
    for _ in 0..20 {
        b.zoom_in();
    }
    assert!((b.active_zoom() - 3.0).abs() < 1e-9);
    assert!((b.zoom_in() - 3.0).abs() < 1e-9);

    // Reset back to 1.0.
    b.take_changes();
    assert!((b.zoom_reset() - 1.0).abs() < 1e-9);
    assert_eq!(b.take_changes(), vec![UiChange::Notice("Zoom: 100%".into())]);

    // Step down to min and verify clamping at 0.5.
    assert!((b.zoom_out() - 0.9).abs() < 1e-9);
    for _ in 0..20 {
        b.zoom_out();
    }
    assert!((b.active_zoom() - 0.5).abs() < 1e-9);
    assert!((b.zoom_out() - 0.5).abs() < 1e-9);

    // Waking a tab with default zoom 1.0 must NOT emit an unnecessary set_zoom call.
    b.zoom_reset();
    b.activate(a, t0);
    assert!(b.request_sleep(b_tab));
    b.handle_event(b_tab, PageEvent::Activity { media: false, draft: false }, t0);
    log.borrow_mut().calls.clear();
    b.activate(b_tab, t0);
    assert!(!log.borrow().calls.iter().any(|c| matches!(c, Call::Zoom(_))));
}

#[test]
fn reload_ignoring_cache_calls_reload_from_origin_or_wakes_sleeping_tab() {
    let (mut b, log, t0) = setup(None);
    let (_a, active) = two_tabs(&mut b, t0);
    log.borrow_mut().calls.clear();

    // Awake tab calls reload_from_origin.
    b.reload_ignoring_cache();
    assert_eq!(log.borrow().calls, vec![Call::ReloadFromOrigin]);

    // Sleeping active tab (no live page) is woken and loaded.
    b.pages.remove(&active);
    b.spaces[0].tabs.get_mut(active).unwrap().awake = false;
    log.borrow_mut().calls.clear();
    b.reload_ignoring_cache();
    assert!(b.tabs().get(active).unwrap().awake);
    assert!(has(&log, Call::Load("https://b.com/".into())));

    // Blank tab (no URL, no page) is a safe no-op.
    b.new_tab(t0);
    log.borrow_mut().calls.clear();
    b.reload_ignoring_cache();
    assert!(log.borrow().calls.is_empty());
}

#[test]
fn clear_active_space_website_data_clears_store_and_emits_notice() {
    let initial = SpacesFile::default_spaces();
    let work_store = initial.spaces[1].store.clone();
    let (mut b, log, t0) = setup(Some(&initial));
    b.take_changes();

    b.clear_active_space_website_data();
    assert_eq!(log.borrow().cleared_stores, vec![(StoreRef::Default, 0)]);
    assert_eq!(b.take_changes(), vec![UiChange::Notice("Website data cleared for Personal".into())]);

    assert!(b.switch_space(1, t0));
    b.take_changes();
    b.clear_active_space_website_data();
    assert_eq!(log.borrow().cleared_stores.last(), Some(&(work_store, 0)));
    assert_eq!(b.take_changes(), vec![UiChange::Notice("Website data cleared for Work".into())]);
}

#[test]
fn private_browser_uses_ephemeral_store_and_never_records_history_or_marks_dirty() {
    let log = Shared::default();
    let t0 = Instant::now();
    let settings = Settings { history_enabled: true, ..Settings::default() };
    let mut b = Browser::new_private(FakeEngine(log.clone()), settings, Box::new(|_| Box::new(|_| {})), t0);

    assert!(b.is_private());
    assert_eq!(b.spaces().len(), 1);
    assert_eq!(b.space().name, "Private");
    assert_eq!(b.space().theme, "private");
    assert_eq!(b.space().store, StoreRef::Ephemeral);
    assert!(b.session_if_dirty().is_none());
    assert!(b.history_bytes_if_dirty().is_none());
    assert!(b.history_bytes_if_dirty_for_spaces().is_empty());

    // Navigating creates pages with StoreRef::Ephemeral and records zero history.
    assert!(b.navigate_from_address("https://secret.example/page", t0));
    let tab = b.tabs().active();
    assert_eq!(log.borrow().created_stores, vec![StoreRef::Ephemeral]);

    b.handle_event(tab, PageEvent::TitleChanged("Secret Title".into()), t0);
    b.handle_event(tab, PageEvent::LoadFinished, t0);
    b.handle_event(tab, PageEvent::SameDocumentNavigation(u("https://secret.example/spa")), t0);
    b.handle_event(tab, PageEvent::TitleChanged("SPA Secret".into()), t0);
    b.handle_event(tab, PageEvent::Number { tag: JsTag::ScrollY, value: Some(250.0) }, t0);

    assert!(b.history().is_empty());
    assert!(b.session_if_dirty().is_none());
    assert!(b.history_bytes_if_dirty().is_none());
    assert!(b.history_bytes_if_dirty_for_spaces().is_empty());

    // Opening/closing tabs and clearing website data still work without dirtying persistence.
    let second = b.open_tab("https://another.example/", true, t0).unwrap();
    b.handle_event(second, PageEvent::LoadFinished, t0);
    b.close_tab(second, t0);
    assert!(b.history().is_empty());
    assert!(b.session_if_dirty().is_none());
    assert!(b.history_bytes_if_dirty_for_spaces().is_empty());

    // Space mutations are disabled in private mode; theme stays "private".
    assert!(b.create_space("Work", "work", t0).is_none());
    assert!(!b.rename_space(1, "Renamed"));
    assert!(!b.set_space_theme(1, "ocean"));
    assert_eq!(b.cycle_theme().id, "private");
    assert_eq!(b.space().theme, "private");

    // Clear website data targets StoreRef::Ephemeral.
    b.take_changes();
    b.clear_active_space_website_data();
    assert_eq!(log.borrow().cleared_stores.len(), 1);
    assert_eq!(log.borrow().cleared_stores[0].0, StoreRef::Ephemeral);
    assert_eq!(b.take_changes(), vec![UiChange::Notice("Website data cleared for Private".into())]);
}

#[test]
fn per_tab_reload_ignoring_cache_handles_awake_sleeping_and_missing_tabs() {
    let (mut b, log, t0) = setup(None);
    let (a, _b_tab) = two_tabs(&mut b, t0);
    // `a` is an awake background tab while `_b_tab` is active.
    log.borrow_mut().calls.clear();
    b.reload_ignoring_cache_in(a);
    assert_eq!(log.borrow().calls, vec![Call::ReloadFromOrigin]);

    // Put `a` to sleep; reload_ignoring_cache_in wakes and loads it.
    assert!(b.request_sleep(a));
    b.handle_event(a, PageEvent::Activity { media: false, draft: false }, t0);
    assert!(!b.tabs().get(a).unwrap().awake);
    log.borrow_mut().calls.clear();
    b.reload_ignoring_cache_in(a);
    assert!(b.tabs().get(a).unwrap().awake);
    assert!(has(&log, Call::Load("https://a.com/".into())));

    // Nonexistent TabId is a safe no-op.
    log.borrow_mut().calls.clear();
    b.reload_ignoring_cache_in(TabId(99_999));
    assert!(log.borrow().calls.is_empty());
}

#[test]
fn per_tab_zoom_helpers_clamp_apply_and_work_on_background_and_sleeping_tabs() {
    let (mut b, log, t0) = setup(None);
    let (a, active) = two_tabs(&mut b, t0);

    // Nonexistent tab returns None for all helpers.
    let missing = TabId(99_999);
    assert_eq!(b.set_zoom_in(missing, 1.5), None);
    assert_eq!(b.zoom_in_tab(missing), None);
    assert_eq!(b.zoom_out_tab(missing), None);
    assert_eq!(b.zoom_reset_tab(missing), None);

    // Non-finite factors are rejected.
    assert_eq!(b.set_zoom_in(active, f64::NAN), None);
    assert_eq!(b.set_zoom_in(active, f64::INFINITY), None);
    assert_eq!(b.set_zoom_in(active, f64::NEG_INFINITY), None);

    // Direct factor clamping on awake background tab `a` (no Notice emitted since not active).
    b.take_changes();
    log.borrow_mut().calls.clear();
    assert_eq!(b.set_zoom_in(a, 5.0), Some(3.0));
    assert_eq!(b.set_zoom_in(a, 0.1), Some(0.5));
    assert_eq!(b.set_zoom_in(a, 1.5), Some(1.5));
    assert_eq!(log.borrow().calls, vec![Call::Zoom(3.0), Call::Zoom(0.5), Call::Zoom(1.5)]);
    assert!(b.take_changes().is_empty(), "background tab zoom should not emit active notice");
    assert!((b.tab(a).unwrap().1.zoom - 1.5).abs() < 1e-9);
    assert!((b.active_zoom() - 1.0).abs() < 1e-9);

    // Step in / out / reset on background tab `a`.
    assert_eq!(b.zoom_in_tab(a), Some(1.75));
    assert_eq!(b.zoom_out_tab(a), Some(1.5));
    assert_eq!(b.zoom_reset_tab(a), Some(1.0));

    // Sleeping tab stores zoom without calling page.set_zoom, and re-applies on wake.
    assert!(b.request_sleep(a));
    b.handle_event(a, PageEvent::Activity { media: false, draft: false }, t0);
    assert!(!b.tabs().get(a).unwrap().awake);
    log.borrow_mut().calls.clear();
    assert_eq!(b.set_zoom_in(a, 1.25), Some(1.25));
    assert!(log.borrow().calls.is_empty(), "sleeping tab has no live page");
    assert!((b.tab(a).unwrap().1.zoom - 1.25).abs() < 1e-9);

    b.activate(a, t0);
    assert!(has(&log, Call::Zoom(1.25)));

    // Active tab emits Zoom notice.
    b.take_changes();
    assert_eq!(b.set_zoom_in(a, 2.0), Some(2.0));
    assert_eq!(b.take_changes(), vec![UiChange::Notice("Zoom: 200%".into())]);
}

#[test]
fn page_cannot_open_local_or_script_urls_in_new_tab() {
    let (mut b, log, t0) = setup(None);
    let a = b.tabs().active();
    assert!(b.navigate("a.com", t0));
    let before = b.tabs().iter().count();
    for bad in ["file:///etc/passwd", "data:text/html,hi", "javascript:alert(1)"] {
        b.handle_event(a, PageEvent::OpenInNewTab(u(bad)), t0);
        assert!(!has(&log, Call::Load(bad.into())), "{bad} dimuat");
    }
    assert_eq!(b.tabs().iter().count(), before);
    assert_eq!(b.tabs().active(), a);
}

#[test]
fn long_page_title_is_capped() {
    let (mut b, _log, t0) = setup(None);
    let a = b.tabs().active();
    assert!(b.navigate("a.com", t0));
    b.handle_event(a, PageEvent::TitleChanged("x\n".repeat(10_000)), t0);
    let title = &b.tabs().iter().find(|t| t.id == a).unwrap().title;
    assert_eq!(title.chars().count(), crate::engine::MAX_PAGE_TITLE);
    assert!(!title.contains('\n'));
}
