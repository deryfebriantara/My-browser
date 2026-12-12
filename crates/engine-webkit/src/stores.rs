//! Pengelola `WKWebsiteDataStore` per Space (bawaan untuk Personal,
//! teridentifikasi lewat UUID untuk Space lain).

use block2::RcBlock;
use browser_core::spaces_file::StoreRef;
use objc2::rc::Retained;
use objc2::{AnyThread, MainThreadMarker};
use objc2_foundation::{NSArray, NSDate, NSError, NSRunLoop, NSSet, NSString, NSTimer, NSUUID};
use objc2_web_kit::WKWebsiteDataStore;
use std::cell::RefCell;
use std::collections::HashMap;
use std::ptr::NonNull;
use std::rc::Rc;

/// Nama tipe data WebKit untuk petunjuk HTTP/3 (`_WKWebsiteDataTypeAlternativeServices`).
const ALTERNATIVE_SERVICES: &str = "_WKWebsiteDataTypeAlternativeServices";

/// UUID nol ditolak oleh `WKWebsiteDataStore.dataStoreForIdentifier:` dengan
/// pengecualian ObjC, jadi harus disaring sebelum dipanggil.
const ZERO_UUID: &str = "00000000-0000-0000-0000-000000000000";

/// Batas percobaan ulang `removeDataStoreForIdentifier:` ketika proses jaringan
/// WebKit masih menutup sesi secara asinkron tepat setelah `WKWebsiteDataStore`
/// dan `WKWebView`-nya dilepas (30 × 100 ms = 3 detik).
const REMOVE_MAX_RETRIES: u8 = 30;
const REMOVE_RETRY_DELAY_SECS: f64 = 0.1;

/// Callback opsional saat penghapusan data store selesai.
pub type StoreRemovalCallback = Box<dyn FnOnce(Result<(), String>)>;

type IdentifiedMap = Rc<RefCell<HashMap<String, Retained<WKWebsiteDataStore>>>>;

/// Menyimpan cache `WKWebsiteDataStore` yang sedang dipakai agar setiap Space
/// memakai instans store yang konsisten dan operasi global (seperti hapus
/// petunjuk HTTP/3) menjangkau semua store aktif.
pub(crate) struct StoreRegistry {
    mtm: MainThreadMarker,
    default: RefCell<Option<Retained<WKWebsiteDataStore>>>,
    ephemeral: RefCell<Option<Retained<WKWebsiteDataStore>>>,
    identified: IdentifiedMap,
}

impl StoreRegistry {
    pub(crate) fn new(mtm: MainThreadMarker) -> Self {
        Self { mtm, default: RefCell::new(None), ephemeral: RefCell::new(None), identified: Rc::default() }
    }

    /// Mengambil atau membuat `WKWebsiteDataStore` untuk `store`.
    ///
    /// Bila UUID pada `StoreRef::Identified` tidak valid atau bernilai nol,
    /// jatuh kembali ke `nonPersistentDataStore` (bukan `defaultDataStore`)
    /// agar login Space lain tidak pernah bocor.
    pub(crate) fn get(&self, store: &StoreRef) -> Retained<WKWebsiteDataStore> {
        match store {
            StoreRef::Default => self.default_store(),
            StoreRef::Ephemeral => self.ephemeral_store(),
            StoreRef::Identified(uuid) => {
                let Some((nsuuid, key)) = parse_uuid(uuid) else {
                    eprintln!("my-browser: UUID data store tidak valid ({uuid:?}); memakai store sementara");
                    return objc2::rc::autoreleasepool(|_| unsafe {
                        WKWebsiteDataStore::nonPersistentDataStore(self.mtm)
                    });
                };
                if let Some(existing) = self.identified.borrow().get(&key) {
                    return existing.clone();
                }
                let created = objc2::rc::autoreleasepool(|_| unsafe {
                    WKWebsiteDataStore::dataStoreForIdentifier(&nsuuid, self.mtm)
                });
                self.identified.borrow_mut().insert(key, created.clone());
                created
            }
        }
    }

    /// Menghapus data store teridentifikasi dari cache dan dari disk WebKit.
    /// Semua `WKWebView` yang memakai store ini harus sudah dilepas sebelum
    /// dipanggil. Bila store pernah aktif di sesi ini, isinya dikosongkan
    /// dulu lewat `removeDataOfTypes` agar cache cookie di proses jaringan
    /// ikut terbuang sebelum `removeDataStoreForIdentifier:` menghapus
    /// direktorinya. Bila proses jaringan masih menutup sesi secara asinkron,
    /// penghapusan dicoba ulang secara non-blocking lewat `NSTimer`.
    pub(crate) fn remove_store(&self, uuid: &str, on_done: Option<StoreRemovalCallback>) {
        let Some((nsuuid, key)) = parse_uuid(uuid) else {
            let msg = format!("UUID data store tidak valid: {uuid}");
            if let Some(cb) = on_done {
                defer_main(move || cb(Err(msg)));
            } else {
                eprintln!("my-browser: {msg}");
            }
            return;
        };

        let evicted = self.identified.borrow_mut().remove(&key);
        if let Some(ds) = evicted {
            let mtm = self.mtm;
            let identified = self.identified.clone();
            let types = objc2::rc::autoreleasepool(|_| unsafe { WKWebsiteDataStore::allWebsiteDataTypes(mtm) });
            let ds_call = ds.clone();
            let ds_slot = RefCell::new(Some(ds));
            let cb_slot = RefCell::new(on_done);
            let on_cleared = RcBlock::new(move || {
                objc2::rc::autoreleasepool(|_| {
                    // Lepas referensi `WKWebsiteDataStore` setelah datanya kosong
                    // agar `~WebsiteDataStore` segera memicu `destroySession`.
                    drop(ds_slot.borrow_mut().take());
                });
                let cb = cb_slot.borrow_mut().take();
                if identified.borrow().contains_key(&key) {
                    if let Some(cb) = cb {
                        cb(Err(format!("data store {key} dibuka kembali saat penghapusan")));
                    }
                    return;
                }
                remove_store_attempt(mtm, identified.clone(), nsuuid.clone(), key.clone(), REMOVE_MAX_RETRIES, cb);
            });
            objc2::rc::autoreleasepool(|_| {
                unsafe {
                    ds_call.removeDataOfTypes_modifiedSince_completionHandler(
                        &types,
                        &NSDate::distantPast(),
                        &on_cleared,
                    );
                }
                drop(ds_call);
            });
            return;
        }

        remove_store_attempt(self.mtm, self.identified.clone(), nsuuid, key, REMOVE_MAX_RETRIES, on_done);
    }

    /// Menghapus seluruh data situs (cookie, localStorage, cache, dll.) di
    /// `store` sejak `distantPast`.
    pub(crate) fn clear_store(&self, store: &StoreRef, on_done: Option<Box<dyn FnOnce()>>) {
        let ds = match store {
            StoreRef::Default => self.default_store(),
            StoreRef::Ephemeral => {
                let Some(existing) = self.ephemeral.borrow().clone() else {
                    if let Some(cb) = on_done {
                        defer_main(cb);
                    }
                    return;
                };
                existing
            }
            StoreRef::Identified(uuid) => {
                if parse_uuid(uuid).is_none() {
                    eprintln!("my-browser: UUID data store tidak valid untuk clear_store ({uuid:?})");
                    if let Some(cb) = on_done {
                        defer_main(cb);
                    }
                    return;
                }
                self.get(store)
            }
        };
        let types = objc2::rc::autoreleasepool(|_| unsafe { WKWebsiteDataStore::allWebsiteDataTypes(self.mtm) });
        let cb = RefCell::new(on_done);
        let block = RcBlock::new(move || {
            objc2::rc::autoreleasepool(|_| {
                if let Some(cb) = cb.borrow_mut().take() {
                    cb();
                }
            });
        });
        unsafe { ds.removeDataOfTypes_modifiedSince_completionHandler(&types, &NSDate::distantPast(), &block) };
    }

    /// Menghapus data "Alternative Services" (petunjuk HTTP/3 dari header
    /// `Alt-Svc`) di setiap data store yang sedang aktif (bawaan dan semua
    /// store teridentifikasi yang sudah dibuka), di memory proses jaringan
    /// maupun di `AlternativeService.sqlite`.
    pub(crate) fn forget_http3_hints(&self) {
        let mut stores = Vec::with_capacity(2 + self.identified.borrow().len());
        stores.push(self.default_store());
        if let Some(ephemeral) = self.ephemeral.borrow().as_ref() {
            stores.push(ephemeral.clone());
        }
        stores.extend(self.identified.borrow().values().cloned());

        let kind = NSString::from_str(ALTERNATIVE_SERVICES);
        let types = NSSet::from_slice(&[&*kind]);
        let since = NSDate::distantPast();
        let done = RcBlock::new(|| {});
        for store in stores {
            // SAFETY: dipanggil di main thread; blok penyelesaian tidak memakai apa pun.
            unsafe { store.removeDataOfTypes_modifiedSince_completionHandler(&types, &since, &done) };
        }
    }

    /// Mengambil semua UUID data store teridentifikasi yang dikenal WebKit
    /// (dalam huruf kecil kanonis), untuk pemulihan store yatim bila
    /// `spaces.json` rusak.
    pub(crate) fn fetch_all_identifiers(&self, reply: Box<dyn FnOnce(Vec<String>)>) {
        let reply = RefCell::new(Some(reply));
        let block = RcBlock::new(move |ids: NonNull<NSArray<NSUUID>>| {
            objc2::rc::autoreleasepool(|_| {
                let Some(reply) = reply.borrow_mut().take() else { return };
                let list =
                    unsafe { ids.as_ref() }.iter().map(|u| u.UUIDString().to_string().to_ascii_lowercase()).collect();
                reply(list);
            });
        });
        unsafe { WKWebsiteDataStore::fetchAllDataStoreIdentifiers(&block, self.mtm) };
    }

    fn default_store(&self) -> Retained<WKWebsiteDataStore> {
        if let Some(existing) = self.default.borrow().as_ref() {
            return existing.clone();
        }
        let store = objc2::rc::autoreleasepool(|_| unsafe { WKWebsiteDataStore::defaultDataStore(self.mtm) });
        *self.default.borrow_mut() = Some(store.clone());
        store
    }

    fn ephemeral_store(&self) -> Retained<WKWebsiteDataStore> {
        if let Some(existing) = self.ephemeral.borrow().as_ref() {
            return existing.clone();
        }
        let store = objc2::rc::autoreleasepool(|_| unsafe { WKWebsiteDataStore::nonPersistentDataStore(self.mtm) });
        *self.ephemeral.borrow_mut() = Some(store.clone());
        store
    }
}

/// Satu percobaan `removeDataStoreForIdentifier:`. Bila WebKit melapor store
/// masih dipakai (biasanya karena proses jaringan belum selesai menutup sesi
/// tepat setelah `WKWebView` dan `WKWebsiteDataStore` dilepas), jadwalkan ulang
/// secara non-blocking di main run loop selama store belum dibuka lagi.
fn remove_store_attempt(
    mtm: MainThreadMarker,
    identified: IdentifiedMap,
    nsuuid: Retained<NSUUID>,
    key: String,
    retries_left: u8,
    on_done: Option<StoreRemovalCallback>,
) {
    let cb = RefCell::new(on_done);
    let nsuuid_retry = nsuuid.clone();
    let block = RcBlock::new(move |error: *mut NSError| {
        objc2::rc::autoreleasepool(|_| {
            let result = match unsafe { error.as_ref() } {
                None => Ok(()),
                Some(err) => Err(err.localizedDescription().to_string()),
            };
            if let Err(ref msg) = result
                && retries_left > 0
                && msg.to_ascii_lowercase().contains("in use")
                && !identified.borrow().contains_key(&key)
            {
                let next_cb = cb.borrow_mut().take();
                let next_cb = RefCell::new(next_cb);
                let identified = identified.clone();
                let nsuuid = nsuuid_retry.clone();
                let key = key.clone();
                let timer_block = RcBlock::new(move |_timer: NonNull<NSTimer>| {
                    if identified.borrow().contains_key(&key) {
                        if let Some(cb) = next_cb.borrow_mut().take() {
                            cb(Err(format!("data store {key} dibuka kembali saat penghapusan")));
                        }
                        return;
                    }
                    remove_store_attempt(
                        mtm,
                        identified.clone(),
                        nsuuid.clone(),
                        key.clone(),
                        retries_left - 1,
                        next_cb.borrow_mut().take(),
                    );
                });
                // SAFETY: dipanggil di main thread; timer berjalan di main run loop yang sama.
                let _ = unsafe {
                    NSTimer::scheduledTimerWithTimeInterval_repeats_block(REMOVE_RETRY_DELAY_SECS, false, &timer_block)
                };
                return;
            }
            if let Some(cb) = cb.borrow_mut().take() {
                cb(result);
            } else if let Err(msg) = result {
                eprintln!("my-browser: gagal menghapus data store {key}: {msg}");
            }
        });
    });
    unsafe { WKWebsiteDataStore::removeDataStoreForIdentifier_completionHandler(&nsuuid, &block, mtm) };
}

/// Mengurai string UUID RFC 4122 menjadi `NSUUID` dan kunci huruf kecil
/// kanonis. Menolak string rusak dan UUID nol (`00000000-...`).
fn parse_uuid(raw: &str) -> Option<(Retained<NSUUID>, String)> {
    let nsuuid = NSUUID::initWithUUIDString(NSUUID::alloc(), &NSString::from_str(raw))?;
    let canonical = nsuuid.UUIDString().to_string().to_ascii_lowercase();
    if canonical == ZERO_UUID {
        return None;
    }
    Some((nsuuid, canonical))
}

/// Menjadwalkan callback ke putaran run loop main thread berikutnya agar tidak
/// pernah dipanggil sinkron dari dalam method mesin.
pub(crate) fn defer_main(f: impl FnOnce() + 'static) {
    let slot = RefCell::new(Some(f));
    let block = RcBlock::new(move || {
        objc2::rc::autoreleasepool(|_| {
            if let Some(f) = slot.borrow_mut().take() {
                f();
            }
        });
    });
    // SAFETY: hanya dipanggil dari main thread dan dieksekusi di main run loop.
    unsafe { NSRunLoop::mainRunLoop().performBlock(&block) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_uuid_normalizes_case_and_rejects_invalid_or_zero() {
        let (_, lower) = parse_uuid("E621E1F8-C36C-495A-93FC-0C247A3E6E5F").expect("UUID huruf besar valid");
        assert_eq!(lower, "e621e1f8-c36c-495a-93fc-0c247a3e6e5f");

        let (_, same) = parse_uuid("e621e1f8-c36c-495a-93fc-0c247a3e6e5f").expect("UUID huruf kecil valid");
        assert_eq!(same, lower);

        assert!(parse_uuid(ZERO_UUID).is_none(), "UUID nol harus ditolak");
        assert!(parse_uuid("").is_none());
        assert!(parse_uuid("bukan-uuid").is_none());
    }
}
