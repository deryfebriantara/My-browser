//! Penerima pesan dari penangkap login (content world password).
//!
//! Handler hanya terdaftar di content world password, jadi script halaman
//! tidak bisa mengirim pesan palsu. Origin selalu diambil dari
//! `WKFrameInfo.securityOrigin` (bukan dari JS), dan hanya origin `http`/`https`
//! yang diterima — baik dari frame utama maupun iframe.

use crate::emitter::Emitter;
use browser_core::engine::{PageEvent, Secret};
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_foundation::{NSObject, NSObjectProtocol, NSString};
use objc2_web_kit::{WKFrameInfo, WKScriptMessage, WKScriptMessageHandler, WKUserContentController};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use url::Url;

/// Subframe yang melaporkan keberadaan kolom login untuk keperluan autofill.
pub(crate) struct SubframeEntry {
    pub(crate) origin: String,
    pub(crate) frame: Retained<WKFrameInfo>,
}

/// Peta subframe login aktif di halaman ini, dikunci dengan `frame_key`.
/// Dikosongkan saat main frame berpindah dokumen atau proses WebContent mati.
pub(crate) type SubframeMap = Rc<RefCell<HashMap<String, SubframeEntry>>>;

/// Memformat `WKSecurityOrigin` menjadi origin kanonis `scheme://host[:port]`,
/// hanya untuk skema `http`/`https` dengan host tidak kosong.
pub(crate) fn format_security_origin(scheme: &str, host: &str, port: isize) -> Option<String> {
    let scheme_lower = scheme.to_ascii_lowercase();
    if (scheme_lower != "http" && scheme_lower != "https") || host.is_empty() {
        return None;
    }
    let host_lower = host.to_ascii_lowercase();
    let host_fmt =
        if host_lower.contains(':') && !host_lower.starts_with('[') { format!("[{host_lower}]") } else { host_lower };
    let default_port = (scheme_lower == "http" && port == 80) || (scheme_lower == "https" && port == 443);
    if port <= 0 || default_port {
        Some(format!("{scheme_lower}://{host_fmt}"))
    } else {
        Some(format!("{scheme_lower}://{host_fmt}:{port}"))
    }
}

/// Mengambil origin `http`/`https` terpercaya dari `WKFrameInfo.securityOrigin`.
pub(crate) fn frame_origin(frame: &WKFrameInfo) -> Option<String> {
    let security = unsafe { frame.securityOrigin() };
    let (scheme, host, port) =
        unsafe { (security.protocol().to_string(), security.host().to_string(), security.port()) };
    format_security_origin(&scheme, &host, port)
}

/// Mengambil origin kanonis `http`/`https` dari sebuah URL string.
pub(crate) fn url_origin(raw: &str) -> Option<String> {
    let parsed = Url::parse(raw).ok()?;
    if parsed.scheme() != "http" && parsed.scheme() != "https" {
        return None;
    }
    let origin = parsed.origin().ascii_serialization();
    (origin != "null").then_some(origin)
}

/// Kunci stabil untuk membedakan iframe satu dengan yang lain pada satu halaman.
/// Memakai `_handle.frameID` bila tersedia (diperiksa dulu dengan
/// `respondsToSelector:`), dengan cadangan origin + URL request.
pub(crate) fn frame_key(frame: &WKFrameInfo) -> String {
    let has_handle: bool = unsafe { msg_send![frame, respondsToSelector: sel!(_handle)] };
    if has_handle {
        let handle: Option<Retained<AnyObject>> = unsafe { msg_send![frame, _handle] };
        if let Some(handle) = handle {
            let has_id: bool = unsafe { msg_send![&*handle, respondsToSelector: sel!(frameID)] };
            if has_id {
                let id: u64 = unsafe { msg_send![&*handle, frameID] };
                if id != 0 {
                    return format!("frame:{id}");
                }
            }
        }
    }
    let security = unsafe { frame.securityOrigin() };
    let (scheme, host, port) =
        unsafe { (security.protocol().to_string(), security.host().to_string(), security.port()) };
    let url =
        unsafe { frame.request() }.URL().and_then(|u| u.absoluteString()).map(|s| s.to_string()).unwrap_or_default();
    format!("{scheme}://{host}:{port}|{url}")
}

pub(crate) struct BridgeIvars {
    emitter: Emitter,
    subframes: SubframeMap,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "MBPasswordBridge"]
    #[ivars = BridgeIvars]
    pub(crate) struct PasswordBridge;

    unsafe impl NSObjectProtocol for PasswordBridge {}

    unsafe impl WKScriptMessageHandler for PasswordBridge {
        #[unsafe(method(userContentController:didReceiveScriptMessage:))]
        fn did_receive(&self, _controller: &WKUserContentController, message: &WKScriptMessage) {
            objc2::rc::autoreleasepool(|_| {
                let frame = unsafe { message.frameInfo() };
                let is_main = unsafe { frame.isMainFrame() };
                let Ok(body) = unsafe { message.body() }.downcast::<NSString>() else { return };
                let Ok(value) = serde_json::from_str::<serde_json::Value>(&body.to_string()) else { return };

                if let Some(kind) = value["kind"].as_str() {
                    if is_main {
                        return;
                    }
                    let key = frame_key(&frame);
                    match kind {
                        "frame" => {
                            let Some(origin) = frame_origin(&frame) else { return };
                            self.ivars().subframes.borrow_mut().insert(key, SubframeEntry { origin, frame });
                        }
                        "frame_gone" => {
                            self.ivars().subframes.borrow_mut().remove(&key);
                        }
                        _ => {}
                    }
                    return;
                }

                // Origin wajib berasal dari `WKFrameInfo.securityOrigin` dan harus http(s).
                let Some(origin) = frame_origin(&frame) else { return };
                if !is_main {
                    self.ivars()
                        .subframes
                        .borrow_mut()
                        .insert(frame_key(&frame), SubframeEntry { origin: origin.clone(), frame });
                }
                let Some(password) = value["password"].as_str().filter(|p| !p.is_empty()) else { return };
                let username = value["username"].as_str().unwrap_or_default().to_string();
                self.ivars().emitter.emit(PageEvent::CredentialSubmitted {
                    origin,
                    username,
                    password: Secret::new(password.to_string()),
                });
            });
        }
    }
);

impl PasswordBridge {
    pub(crate) fn new(mtm: MainThreadMarker, emitter: Emitter, subframes: SubframeMap) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(BridgeIvars { emitter, subframes });
        unsafe { msg_send![super(this), init] }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_security_origin_accepts_http_https_and_rejects_others() {
        assert_eq!(format_security_origin("https", "example.com", 0).as_deref(), Some("https://example.com"));
        assert_eq!(format_security_origin("HTTPS", "Example.COM", 443).as_deref(), Some("https://example.com"));
        assert_eq!(format_security_origin("http", "127.0.0.1", 8080).as_deref(), Some("http://127.0.0.1:8080"));
        assert_eq!(format_security_origin("http", "example.com", 80).as_deref(), Some("http://example.com"));
        assert_eq!(format_security_origin("http", "::1", 3000).as_deref(), Some("http://[::1]:3000"));

        assert!(format_security_origin("file", "", 0).is_none());
        assert!(format_security_origin("data", "example.com", 0).is_none());
        assert!(format_security_origin("javascript", "example.com", 0).is_none());
        assert!(format_security_origin("about", "blank", 0).is_none());
        assert!(format_security_origin("https", "", 0).is_none());
    }

    #[test]
    fn url_origin_matches_http_https_only() {
        assert_eq!(url_origin("https://example.com/login?a=1").as_deref(), Some("https://example.com"));
        assert_eq!(url_origin("http://127.0.0.1:8080/x").as_deref(), Some("http://127.0.0.1:8080"));
        assert!(url_origin("data:text/html,hi").is_none());
        assert!(url_origin("about:blank").is_none());
        assert!(url_origin("file:///tmp/a.html").is_none());
    }
}
