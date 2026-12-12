//! Socket kontrol untuk server MCP. Thread latar menerima koneksi; setiap
//! permintaan dijalankan di main thread lewat antrean utama GCD, lalu
//! balasannya ditulis kembali ke koneksi.
//!
//! Setiap koneksi dikenali dari kernel (pid peer dan lokasi program) dan
//! setiap permintaan dicek izinnya (`mcp_access`): program yang belum
//! diizinkan memunculkan dialog, panel Tanya Claude hanya boleh membaca.

use crate::control;
use crate::procinfo::{self, Client};
use crate::state::AppState;
use browser_core::control::{ControlRequest, ControlResponse};
use browser_core::mcp_access::ClientKind;
use dispatch2::DispatchQueue;
use std::cell::RefCell;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::time::Duration;

/// Batas panjang satu baris permintaan. Permintaan normal hanya beberapa KB;
/// tanpa batas, proses lokal mana pun bisa membuat browser menampung baris
/// tanpa ujung sebelum izinnya dicek.
const MAX_REQUEST_LINE: usize = 4 * 1024 * 1024;
/// Batas koneksi yang dilayani bersamaan (satu thread per koneksi).
const MAX_CONNECTIONS: usize = 32;
/// Socket di path kontrol dibuat oleh instance ini.
static BOUND: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static OPEN_CONNECTIONS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Batas waktu satu permintaan (script halaman yang macet, dialog terbuka).
const REQUEST_TIMEOUT: Duration = Duration::from_secs(40);
/// Lama menunggu pengguna menjawab dialog izin, sedikit di bawah batas
/// baca server MCP (45 detik) supaya balasannya masih sampai.
const APPROVAL_WAIT: Duration = Duration::from_secs(35);

const UNIDENTIFIED: &str = "Nesaia tidak bisa mengenali program yang tersambung (berkas programnya tidak \
ditemukan). Mulai ulang program itu (mis. sesi Claude Code), lalu coba lagi.";

static NEXT_CONNECTION: AtomicU64 = AtomicU64::new(0);

thread_local! {
    /// Hanya diisi dan dibaca di main thread.
    static STATE: RefCell<Weak<AppState>> = const { RefCell::new(Weak::new()) };
}

/// Membuat socket di `path`. Folder data dibuat dulu kalau belum ada
/// (peluncuran pertama), dan socket lama (sisa browser yang tertutup tidak
/// wajar) dihapus.
fn bind(path: &Path) -> std::io::Result<UnixListener> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    // Socket yang masih menjawab milik instance Nesaia lain yang hidup:
    // jangan dihapus, supaya instance itu tidak kehilangan socket kontrolnya.
    if UnixStream::connect(path).is_ok() {
        return Err(std::io::Error::new(std::io::ErrorKind::AddrInUse, "socket kontrol dipakai instance lain"));
    }
    let _ = std::fs::remove_file(path);
    let listener = UnixListener::bind(path)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    Ok(listener)
}

/// Mulai mendengarkan di `path`.
pub fn start(state: &Rc<AppState>, path: PathBuf) {
    STATE.with(|s| *s.borrow_mut() = Rc::downgrade(state));
    let listener = match bind(&path) {
        Ok(l) => {
            BOUND.store(true, Ordering::Release);
            l
        }
        Err(e) => {
            eprintln!("nesaia: socket kontrol {} tidak bisa dibuat: {e}", path.display());
            return;
        }
    };
    std::thread::spawn(move || {
        for conn in listener.incoming().flatten() {
            if !same_user(&conn) {
                continue;
            }
            if OPEN_CONNECTIONS.fetch_add(1, Ordering::AcqRel) >= MAX_CONNECTIONS {
                OPEN_CONNECTIONS.fetch_sub(1, Ordering::AcqRel);
                continue;
            }
            std::thread::spawn(move || {
                serve(conn);
                OPEN_CONNECTIONS.fetch_sub(1, Ordering::AcqRel);
            });
        }
    });
}

/// Menghapus file socket saat aplikasi keluar.
pub fn stop(path: &Path) {
    // Hanya socket milik instance ini; kalau bind gagal karena instance lain
    // masih hidup, socket itu bukan milik kita.
    if BOUND.load(Ordering::Acquire) {
        let _ = std::fs::remove_file(path);
    }
}

/// Hanya proses milik pengguna yang sama yang boleh mengontrol browser.
fn same_user(conn: &UnixStream) -> bool {
    let (mut uid, mut gid) = (0, 0);
    let rc = unsafe { libc::getpeereid(conn.as_raw_fd(), &mut uid, &mut gid) };
    rc == 0 && uid == unsafe { libc::getuid() }
}

fn serve(conn: UnixStream) {
    let id = NEXT_CONNECTION.fetch_add(1, Ordering::Relaxed) + 1;
    let me = std::process::id() as libc::pid_t;
    // Program yang tidak bisa dikenali tidak dilayani, tetapi diberi tahu
    // alasannya (tanpa ini koneksi putus diam-diam).
    let Some(client) = procinfo::peer_pid(&conn).and_then(|pid| procinfo::identify(pid, me, id)) else {
        let mut conn = conn;
        let response = ControlResponse::Error(UNIDENTIFIED.into());
        if let Ok(text) = serde_json::to_string(&response) {
            let _ = writeln!(conn, "{text}");
        }
        return;
    };
    let Ok(reader) = conn.try_clone() else { return };
    let mut writer = conn;
    let mut reader = BufReader::new(reader);
    loop {
        let line = match read_request_line(&mut reader) {
            Ok(Some(line)) => line,
            Ok(None) => break,
            Err(e) => {
                // Baris terlalu panjang atau bukan UTF-8: beri tahu lalu tutup,
                // tanpa menampung seluruh baris di memory.
                if let Ok(text) = serde_json::to_string(&ControlResponse::Error(e)) {
                    let _ = writeln!(writer, "{text}");
                }
                break;
            }
        };
        let response = match serde_json::from_str::<ControlRequest>(&line) {
            Ok(request) => match authorize(&client) {
                Ok(()) => dispatch(request, client.kind.clone()),
                Err(e) => ControlResponse::Error(e),
            },
            Err(e) => ControlResponse::Error(format!("Permintaan tidak valid: {e}")),
        };
        let Ok(text) = serde_json::to_string(&response) else { break };
        if writeln!(writer, "{text}").and_then(|_| writer.flush()).is_err() {
            break;
        }
    }
    DispatchQueue::main().exec_async(move || {
        if let Some(state) = STATE.with(|s| s.borrow().upgrade()) {
            state.mcp_access.disconnected(id);
        }
    });
}

/// Satu baris permintaan, paling panjang `MAX_REQUEST_LINE` byte. `Ok(None)`
/// berarti koneksi ditutup.
fn read_request_line(reader: &mut impl BufRead) -> Result<Option<String>, String> {
    let mut buf = Vec::new();
    let n = reader
        .take(MAX_REQUEST_LINE as u64 + 1)
        .read_until(b'\n', &mut buf)
        .map_err(|e| format!("Koneksi gagal dibaca: {e}"))?;
    if n == 0 {
        return Ok(None);
    }
    if buf.last() == Some(&b'\n') {
        buf.pop();
    } else if buf.len() > MAX_REQUEST_LINE {
        return Err(format!("Permintaan lebih dari {MAX_REQUEST_LINE} byte"));
    }
    String::from_utf8(buf).map(Some).map_err(|_| "Permintaan bukan UTF-8".to_string())
}

/// Izin untuk satu permintaan. Kalau pengguna perlu ditanya, menunggu
/// jawabannya paling lama `APPROVAL_WAIT`; jawaban yang datang belakangan
/// tetap berlaku untuk permintaan berikutnya.
fn authorize(client: &Client) -> Result<(), String> {
    let (tx, rx) = mpsc::channel();
    let client = client.clone();
    DispatchQueue::main().exec_async(move || {
        let state = STATE.with(|s| s.borrow().upgrade());
        match state {
            Some(state) => state.mcp_access.request(&state, client, tx),
            None => {
                let _ = tx.send(Err("my-browser sedang ditutup.".into()));
            }
        }
    });
    rx.recv_timeout(APPROVAL_WAIT).unwrap_or_else(|_| {
        Err("Menunggu izin di my-browser: setujui dialog yang muncul di browser, lalu coba lagi.".into())
    })
}

fn dispatch(request: ControlRequest, kind: ClientKind) -> ControlResponse {
    let (tx, rx) = mpsc::channel();
    DispatchQueue::main().exec_async(move || {
        let state = STATE.with(|s| s.borrow().upgrade());
        let Some(state) = state else {
            let _ = tx.send(ControlResponse::Error("my-browser sedang ditutup.".into()));
            return;
        };
        objc2::rc::autoreleasepool(|_| {
            control::handle(
                &state,
                request,
                &kind,
                Box::new(move |response| {
                    let _ = tx.send(response);
                }),
            );
        });
    });
    rx.recv_timeout(REQUEST_TIMEOUT)
        .unwrap_or_else(|_| ControlResponse::Error("my-browser tidak menjawab dalam 40 detik.".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bind_creates_missing_data_dir_and_replaces_stale_socket() {
        let base = std::env::temp_dir().join(format!("mb-sock-{}", std::process::id()));
        let path = base.join("data").join("control.sock");
        let _ = std::fs::remove_dir_all(&base);
        let first = bind(&path).expect("folder data yang belum ada dibuat");
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        drop(first);
        let _second = bind(&path).expect("socket sisa dihapus lalu dibuat ulang");
        assert!(UnixStream::connect(&path).is_ok());
        assert!(bind(&path).is_err(), "socket yang masih hidup tidak dihapus");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn request_lines_are_bounded() {
        let mut input = std::io::Cursor::new(b"{\"cmd\":\"list_tabs\"}\n".to_vec());
        assert_eq!(read_request_line(&mut input).unwrap().as_deref(), Some("{\"cmd\":\"list_tabs\"}"));
        assert_eq!(read_request_line(&mut input).unwrap(), None);
        let mut huge = std::io::Cursor::new(vec![b'a'; MAX_REQUEST_LINE + 10]);
        assert!(read_request_line(&mut huge).is_err());
        let mut last = std::io::Cursor::new(b"tanpa-newline".to_vec());
        assert_eq!(read_request_line(&mut last).unwrap().as_deref(), Some("tanpa-newline"));
    }
}
