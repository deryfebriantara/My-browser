//! Implementasi mesin di atas WKWebView.

mod blocker;
mod delegates;
mod download_names;
mod downloads;
mod emitter;
mod observer;
mod page;
mod panel;
mod passwords;
mod scripts;
mod stores;
pub mod user_agent;

use blocker::Blocker;
use browser_core::engine::{Engine, PageEvent};
use browser_core::spaces_file::StoreRef;
use downloads::DownloadCenter;
use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2_foundation::NSString;
use std::cell::Cell;
use std::path::Path;
use std::rc::Rc;
use stores::StoreRegistry;

pub use page::{WebKitPage, dropped_webviews_alive};
pub use panel::PanelView;
pub use stores::StoreRemovalCallback;

pub struct WebKitEngine {
    mtm: MainThreadMarker,
    app_name: Retained<NSString>,
    mobile_user_agent: Retained<NSString>,
    blocker: Rc<Blocker>,
    downloads: Retained<DownloadCenter>,
    stores: StoreRegistry,
    inspectable: Cell<bool>,
}

impl WebKitEngine {
    pub fn new(mtm: MainThreadMarker) -> Self {
        let version =
            user_agent::installed_safari_version().unwrap_or_else(|| user_agent::FALLBACK_SAFARI_VERSION.to_string());
        Self {
            mtm,
            app_name: NSString::from_str(&user_agent::safari_application_name(&version)),
            mobile_user_agent: NSString::from_str(&user_agent::iphone_user_agent(&version)),
            blocker: Rc::default(),
            downloads: DownloadCenter::new(mtm),
            stores: StoreRegistry::new(mtm),
            inspectable: Cell::new(true),
        }
    }

    /// Mengatur apakah halaman baru mengizinkan Safari Web Inspector (`setInspectable`).
    pub fn set_inspectable(&self, enabled: bool) {
        self.inspectable.set(enabled);
    }

    /// Memuat `blocklist-*.json` dari `dir` (asinkron). Page yang sudah dan akan
    /// dibuat dipasangi daftar begitu siap.
    pub fn load_blocklists(&self, dir: &Path) {
        self.blocker.load(self.mtm, dir);
    }

    /// Membuat halaman baru di dalam data store milik `store`.
    pub fn create_page_in_store(&self, store: &StoreRef, on_event: Box<dyn Fn(PageEvent)>) -> WebKitPage {
        let ds = self.stores.get(store);
        WebKitPage::new(
            self.mtm,
            page::PageOptions {
                app_name: &self.app_name,
                mobile_user_agent: self.mobile_user_agent.clone(),
                store: &ds,
                blocker: self.blocker.clone(),
                downloads: self.downloads.clone(),
                inspectable: self.inspectable.get(),
            },
            on_event,
        )
    }

    /// Menghapus data store teridentifikasi dari cache dan disk WebKit.
    /// Semua halaman yang memakai store ini harus sudah dilepas terlebih dahulu.
    pub fn remove_store(&self, uuid: &str, on_done: Option<StoreRemovalCallback>) {
        self.stores.remove_store(uuid, on_done);
    }

    /// Menghapus seluruh data situs (cookie, localStorage, cache, dll.) di `store`.
    pub fn clear_store(&self, store: &StoreRef, on_done: Option<Box<dyn FnOnce()>>) {
        self.stores.clear_store(store, on_done);
    }

    /// Mengambil semua UUID data store teridentifikasi yang dikenal WebKit
    /// (dalam huruf kecil kanonis), untuk pemulihan store yatim bila
    /// `spaces.json` rusak.
    pub fn fetch_all_store_identifiers(&self, reply: Box<dyn FnOnce(Vec<String>)>) {
        self.stores.fetch_all_identifiers(reply);
    }
}

impl Engine for WebKitEngine {
    type Page = WebKitPage;

    fn create_page(&self, store: &StoreRef, on_event: Box<dyn Fn(PageEvent)>) -> WebKitPage {
        self.create_page_in_store(store, on_event)
    }

    fn set_blocker_exceptions(&self, hosts: &[String]) {
        self.blocker.set_exceptions(hosts);
    }

    fn set_global_sink(&self, sink: Box<dyn Fn(PageEvent)>) {
        self.downloads.set_sink(sink);
    }

    /// Menghapus data "Alternative Services" (petunjuk HTTP/3 dari header
    /// `Alt-Svc`) di setiap data store yang sedang dipakai.
    fn forget_http3_hints(&self) {
        self.stores.forget_http3_hints();
    }

    fn remove_store(&self, uuid: &str) {
        self.remove_store(uuid, None);
    }

    fn clear_store(&self, store: &StoreRef) {
        self.clear_store(store, None);
    }
}
