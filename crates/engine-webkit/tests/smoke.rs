//! Smoke test WebKitEngine dengan WKWebView sungguhan. Berjalan di main thread
//! (harness = false) karena AppKit dan WebKit mewajibkannya.

use browser_core::engine::{Engine, JsTag, Page, PageEvent};
use browser_core::spaces_file::StoreRef;
use engine_webkit::WebKitEngine;
use objc2::MainThreadMarker;
use objc2_app_kit::NSApplication;
use objc2_foundation::{NSDate, NSDefaultRunLoopMode, NSRunLoop};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};
use url::Url;

/// Tempat balasan gambar dari callback mesin.
type ImageSlot = Rc<RefCell<Option<Result<Vec<u8>, String>>>>;

const PAGE: &str = "data:text/html,%3Ctitle%3Ehalo%3C/title%3E%3Cp%3Ex%3C/p%3E";

fn spin_until(timeout: Duration, mut done: impl FnMut() -> bool) -> bool {
    let start = Instant::now();
    while start.elapsed() < timeout {
        // Sengaja tanpa autorelease pool per putaran: NSApplication yang diam
        // (tanpa event dari pengguna) juga tidak mengosongkan pool-nya, jadi
        // callback mesin wajib membungkus dirinya sendiri dengan pool.
        unsafe {
            NSRunLoop::currentRunLoop()
                .runMode_beforeDate(NSDefaultRunLoopMode, &NSDate::dateWithTimeIntervalSinceNow(0.05));
        }
        if done() {
            return true;
        }
    }
    false
}

/// Halaman tiruan player YouTube. Tombol skip mengganti judul saat diklik.
fn fake_player(ad_showing: bool, skip_button: bool) -> String {
    let class = if ad_showing { "html5-video-player ad-showing" } else { "html5-video-player" };
    let button = if skip_button {
        r#"<button class="ytp-skip-ad-button" onclick="document.title='skipped'">Skip</button>"#
    } else {
        ""
    };
    format!(
        r#"<title>start</title><div id="movie_player" class="{class}"><video></video><div class="video-ads ytp-ad-module">{button}</div></div>"#
    )
}

fn load_and_wait(page: &engine_webkit::WebKitPage, events: &Rc<RefCell<Vec<PageEvent>>>, html: &str, base: &str) {
    events.borrow_mut().clear();
    page.load_html(html, &Url::parse(base).unwrap());
    let loaded = spin_until(Duration::from_secs(10), || events.borrow().contains(&PageEvent::LoadFinished));
    assert!(loaded, "halaman tiruan tidak selesai dimuat");
}

fn number(page: &engine_webkit::WebKitPage, events: &Rc<RefCell<Vec<PageEvent>>>, js: &str) -> Option<f64> {
    events.borrow_mut().clear();
    page.request_number(JsTag::ScrollY, js);
    spin_until(Duration::from_secs(5), || events.borrow().iter().any(|e| matches!(e, PageEvent::Number { .. })));
    events.borrow().iter().find_map(|e| match e {
        PageEvent::Number { value, .. } => *value,
        _ => None,
    })
}

fn title_becomes(events: &Rc<RefCell<Vec<PageEvent>>>, title: &str, within: Duration) -> bool {
    spin_until(within, || events.borrow().contains(&PageEvent::TitleChanged(title.into())))
}

/// Pemblokir bawaan melewati iklan YouTube: tombol "Lewati" diklik, iklan
/// yang tidak bisa dilewati dibisukan dan dipercepat, lalu keadaan video
/// pengguna dikembalikan. Hanya di YouTube, dan ikut mati bersama
/// pengecualian pemblokir.
fn youtube_ad_skip(engine: &WebKitEngine) {
    const YT: &str = "https://www.youtube.com/watch?v=abc";
    let events: Rc<RefCell<Vec<PageEvent>>> = Rc::default();
    let sink = events.clone();
    let page = engine.create_page(&StoreRef::Default, Box::new(move |e| sink.borrow_mut().push(e)));

    load_and_wait(&page, &events, &fake_player(true, true), "https://example.com/");
    assert!(!title_becomes(&events, "skipped", Duration::from_secs(2)), "skip iklan aktif di luar YouTube");
    println!("ok: skip iklan tidak aktif di luar YouTube");

    load_and_wait(&page, &events, &fake_player(true, true), YT);
    assert!(title_becomes(&events, "skipped", Duration::from_secs(3)), "tombol Lewati tidak diklik");
    assert_eq!(
        evaluate(&page, "typeof window.__mbAdSkip").unwrap(),
        "undefined",
        "script skip iklan tidak boleh terlihat oleh script halaman YouTube"
    );
    println!("ok: tombol Lewati diklik otomatis di content world terpisah (stealth)");

    // Pre-roll: halaman sudah dalam status ad-showing sejak awal (sebelum state
    // pengguna sempat tercatat). Setelah iklan selesai, video tidak boleh terkunci mute.
    let preroll =
        r#"<title>pre</title><div id="movie_player" class="html5-video-player ad-showing"><video></video></div>"#;
    load_and_wait(&page, &events, preroll, YT);
    spin_until(Duration::from_millis(500), || false);
    let state =
        "(function(){var v=document.querySelector('#movie_player video');return v.playbackRate*10+(v.muted?1:0)})()";
    assert_eq!(number(&page, &events, state), Some(161.0), "pre-roll ad tidak dibisukan dan dipercepat 16x");
    page.run_script("document.getElementById('movie_player').classList.remove('ad-showing')");
    spin_until(Duration::from_millis(500), || false);
    assert_eq!(number(&page, &events, state), Some(10.0), "video utama terkunci mute setelah pre-roll ad");
    println!("ok: pre-roll ad mengembalikan suara dan kecepatan 1x tanpa terkunci mute");

    // Multi-player + ad-interrupting: preview player di awal DOM tidak boleh
    // menghalangi skip pada #movie_player.
    let multi = r#"<title>multi</title>
        <div id="inline-preview-player" class="html5-video-player"><video></video></div>
        <div id="movie_player" class="html5-video-player ad-interrupting"><video></video>
          <div class="video-ads ytp-ad-module"><button id="skip-button:1" onclick="document.title='multi-skipped'">Skip</button></div>
        </div>"#;
    load_and_wait(&page, &events, multi, YT);
    assert!(
        title_becomes(&events, "multi-skipped", Duration::from_secs(3)),
        "skip gagal saat ada preview player sebelum #movie_player atau kelas ad-interrupting"
    );
    println!("ok: multi-player (#inline-preview-player + #movie_player) dan ad-interrupting");

    load_and_wait(&page, &events, &fake_player(false, false), YT);
    page.run_script("var v=document.querySelector('video');v.playbackRate=1.5;v.muted=false;");
    spin_until(Duration::from_secs(1), || false);
    page.run_script("document.getElementById('movie_player').classList.add('ad-showing')");
    spin_until(Duration::from_secs(1), || false);
    assert_eq!(
        number(&page, &events, state),
        Some(161.0),
        "iklan tanpa tombol Lewati tidak dibisukan dan dipercepat 16x"
    );
    page.run_script("document.getElementById('movie_player').classList.remove('ad-showing')");
    spin_until(Duration::from_secs(1), || false);
    assert_eq!(number(&page, &events, state), Some(15.0), "kecepatan 1,5x dan suara pengguna tidak dikembalikan");
    println!("ok: iklan tanpa tombol Lewati dibisukan dan dipercepat, lalu dikembalikan");

    engine.set_blocker_exceptions(&["youtube.com".to_string()]);
    load_and_wait(&page, &events, &fake_player(true, true), YT);
    assert!(
        !title_becomes(&events, "skipped", Duration::from_secs(2)),
        "skip iklan tetap aktif saat pemblokir dimatikan untuk YouTube"
    );
    engine.set_blocker_exceptions(&[]);
    load_and_wait(&page, &events, &fake_player(true, true), YT);
    assert!(
        title_becomes(&events, "skipped", Duration::from_secs(3)),
        "skip iklan tidak aktif lagi setelah pengecualian dicabut"
    );
    println!("ok: skip iklan ikut pengecualian pemblokir");
}

fn evaluate(page: &engine_webkit::WebKitPage, script: &str) -> Result<String, String> {
    let slot: Rc<RefCell<Option<Result<String, String>>>> = Rc::default();
    let sink = slot.clone();
    page.evaluate(script, Box::new(move |r| *sink.borrow_mut() = Some(r)));
    assert!(slot.borrow().is_none(), "balasan evaluate tidak boleh sinkron");
    assert!(spin_until(Duration::from_secs(5), || slot.borrow().is_some()), "evaluate tidak dibalas");
    slot.borrow_mut().take().unwrap()
}

fn json(page: &engine_webkit::WebKitPage, script: &str) -> serde_json::Value {
    let text = evaluate(page, script).expect("script berhasil");
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("bukan JSON ({e}): {text}"))
}

fn evaluate_async(page: &engine_webkit::WebKitPage, body: &str) -> Result<String, String> {
    let slot: Rc<RefCell<Option<Result<String, String>>>> = Rc::default();
    let sink = slot.clone();
    page.evaluate_async(body, Box::new(move |r| *sink.borrow_mut() = Some(r)));
    assert!(slot.borrow().is_none(), "balasan evaluate_async tidak boleh sinkron");
    assert!(spin_until(Duration::from_secs(10), || slot.borrow().is_some()), "evaluate_async tidak dibalas");
    slot.borrow_mut().take().unwrap()
}

fn json_async(page: &engine_webkit::WebKitPage, body: &str) -> serde_json::Value {
    let text = evaluate_async(page, body).expect("script berhasil");
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("bukan JSON ({e}): {text}"))
}

fn messages(logs: &serde_json::Value) -> Vec<String> {
    logs["entries"].as_array().unwrap().iter().map(|e| e["message"].as_str().unwrap().to_string()).collect()
}

/// Alat developer: console_logs, network_log, wait_for, inspect_element.
fn developer_tools(engine: &WebKitEngine) {
    use browser_core::control::{LogLevel, WaitState};
    use browser_core::page_scripts as js;
    let events: Rc<RefCell<Vec<PageEvent>>> = Rc::default();
    let sink = events.clone();
    let page = engine.create_page(&StoreRef::Default, Box::new(move |e| sink.borrow_mut().push(e)));
    let html = r#"<title>dev</title>
        <div id="box" class="kartu utama" style="width:120px;height:40px;color:rgb(255, 0, 0);display:flex">Kotak</div>
        <script>
          console.log('halo', {a: 1});
          console.warn('awas');
          fetch('data:application/json,{"ok":true}');
          fetch('http://127.0.0.1:9/api').catch(function(){});
          var x = new XMLHttpRequest(); x.open('GET', 'data:text/plain,xhr-ok'); x.send();
          setTimeout(function(){ Promise.reject(new Error('janji gagal')); fungsiTidakAda(); }, 50);
          setTimeout(function(){ var p = document.createElement('p'); p.id = 'telat'; p.textContent = 'Muncul belakangan'; document.body.appendChild(p); }, 3000);
        </script>"#;
    load_and_wait(&page, &events, html, "http://localhost:8000/");
    spin_until(Duration::from_secs(2), || false);

    let logs = json(&page, &js::console_logs(LogLevel::All, 0, 100));
    let all = messages(&logs);
    assert!(all.contains(&r#"halo {"a":1}"#.to_string()), "{all:?}");
    assert!(all.contains(&"awas".to_string()), "{all:?}");
    assert!(all.iter().any(|m| m.contains("fungsiTidakAda")), "error tak tertangkap: {all:?}");
    assert!(all.iter().any(|m| m.contains("Unhandled promise rejection") && m.contains("janji gagal")), "{all:?}");
    let errors = json(&page, &js::console_logs(LogLevel::Error, 0, 100));
    assert!(errors["entries"].as_array().unwrap().iter().all(|e| e["level"] == "error"));
    assert!(errors["returned"].as_u64().unwrap() >= 2);
    let last = logs["last_seq"].as_u64().unwrap();
    assert_eq!(json(&page, &js::console_logs(LogLevel::All, last, 100))["returned"], 0);
    println!("ok: console_logs (console, error tak tertangkap, promise gagal, filter level dan since)");

    let net = json(&page, &js::network_log(false, None, false, 50));
    let entries = net["entries"].as_array().unwrap();
    let data_fetch = entries
        .iter()
        .find(|e| e["type"] == "fetch" && e["url"].as_str().unwrap().starts_with("data:"))
        .expect("fetch data tercatat");
    assert_eq!(data_fetch["status"], 200);
    assert!(
        data_fetch["body"].as_str().unwrap_or_default().contains("ok"),
        "isi respons situs lokal disimpan: {data_fetch}"
    );
    let xhr = entries.iter().find(|e| e["type"] == "xhr").expect("xhr tercatat");
    assert_eq!(xhr["body"], "xhr-ok", "{xhr}");
    let failed = json(&page, &js::network_log(true, None, false, 50));
    assert_eq!(failed["returned"], 1, "{failed}");
    assert!(failed["entries"][0]["url"].as_str().unwrap().contains("127.0.0.1:9"));
    assert!(failed["entries"][0]["error"].is_string());
    assert_eq!(json(&page, &js::network_log(false, Some("127.0.0.1"), false, 50))["returned"], 1);
    println!("ok: network_log (fetch, xhr, gagal, filter, isi respons lokal)");

    let found = json_async(&page, &js::wait_for(Some("#telat"), None, WaitState::Visible, 5000));
    assert_eq!(found["found"], true, "{found}");
    assert!(found["waited_ms"].as_u64().unwrap() > 200, "seharusnya benar-benar menunggu: {found}");
    assert_eq!(json_async(&page, &js::wait_for(None, Some("Kotak"), WaitState::Visible, 1000))["found"], true);
    let missing = json_async(&page, &js::wait_for(Some("#tidak-ada"), None, WaitState::Present, 300));
    assert!(missing["error"].as_str().unwrap().contains("Waktu habis"), "{missing}");
    let invalid = json_async(&page, &js::wait_for(Some("##"), None, WaitState::Present, 300));
    assert!(invalid["error"].as_str().unwrap().contains("Selector tidak valid"), "{invalid}");
    println!("ok: wait_for (muncul belakangan, teks, waktu habis, selector rusak)");

    let info = json(&page, &js::inspect_element(Some("#box"), None, None));
    assert_eq!(info["element"], "div#box.kartu.utama", "{info}");
    assert_eq!(info["box"]["width"], 120);
    assert_eq!(info["styles"]["color"], "rgb(255, 0, 0)");
    assert_eq!(info["styles"]["display"], "flex");
    assert!(info["outer_html"].as_str().unwrap().contains(r#"id="box""#));
    assert!(json(&page, &js::inspect_element(Some("#tidak-ada"), None, None))["error"].is_string());
    println!("ok: inspect_element");

    let remote = r#"<title>remote</title><script>fetch('data:application/json,{"rahasia":1}');</script>"#;
    engine.set_blocker_exceptions(&["example.com".to_string()]);
    load_and_wait(&page, &events, remote, "https://example.com/");
    spin_until(Duration::from_secs(1), || false);
    let net = json(&page, &js::network_log(false, None, false, 50));
    assert!(net["entries"][0].get("body").is_none(), "isi respons situs biasa tidak boleh disimpan: {net}");
    assert!(net["note"].is_string());
    engine.set_blocker_exceptions(&[]);
    println!("ok: situs biasa: tanpa isi respons, dan pencatat tetap ada saat pemblokir dimatikan");
}

/// Script kontrol Claude di halaman sungguhan: baca teks, daftar elemen,
/// ketik, klik, run_js, error JS, screenshot, dan pid proses halaman.
fn page_scripts(engine: &WebKitEngine) {
    use browser_core::page_scripts as js;
    let events: Rc<RefCell<Vec<PageEvent>>> = Rc::default();
    let sink = events.clone();
    let page = engine.create_page(&StoreRef::Default, Box::new(move |e| sink.borrow_mut().push(e)));
    let html = r#"<title>form</title><p>Halo dunia</p>
        <input id="q" placeholder="Cari"><input type="password" value="rahasia">
        <button onclick="document.title='klik:'+document.getElementById('q').value">Kirim</button>
        <a href="https://example.com/x">Tautan</a><div style="display:none"><button>Tersembunyi</button></div>"#;
    load_and_wait(&page, &events, html, "https://example.com/");

    let read = json(&page, &js::read_page(5));
    assert_eq!(read["title"], "form");
    assert_eq!(read["text"], "Halo ");
    assert_eq!(read["truncated"], true);
    println!("ok: read_page");

    let list = json(&page, js::LIST_ELEMENTS);
    assert_eq!(list["count"], 4, "{list}");
    assert!(!list.to_string().contains("rahasia"), "nilai password tidak boleh dikirim: {list}");
    assert!(!list.to_string().contains("Tersembunyi"));
    assert_eq!(list["elements"][2]["text"], "Kirim");
    println!("ok: list_elements (tanpa nilai password dan elemen tersembunyi)");

    assert_eq!(json(&page, &js::type_text(1, "kopi \"susu\"", false))["typed"], 1);
    assert_eq!(json(&page, &js::click(3))["clicked"], 3);
    assert!(title_becomes(&events, "klik:kopi \"susu\"", Duration::from_secs(3)), "klik tidak menjalankan onclick");
    assert!(json(&page, &js::click(99))["error"].is_string());
    println!("ok: type_text dan click");

    let blocked = json_async(&page, &js::run_js("document.querySelector('input[type=password]').value"));
    assert!(
        blocked["error"].as_str().unwrap().contains("password"),
        "run_js harus diblokir selama password terisi: {blocked}"
    );
    page.run_script("document.querySelector('input[type=password]').value = ''");
    println!("ok: run_js diblokir di halaman dengan kolom password terisi");
    assert_eq!(json_async(&page, &js::run_js("document.title.length"))["result"], 16);
    assert_eq!(json_async(&page, &js::run_js("Promise.resolve(41 + 1)"))["result"], 42, "Promise harus ditunggu");
    assert!(json_async(&page, &js::run_js("nggak_ada()"))["error"].as_str().unwrap().contains("ReferenceError"));
    let err = evaluate(&page, "(function(){throw new Error('rusak')})()").unwrap_err();
    assert!(err.contains("rusak"), "{err}");
    println!("ok: run_js dan error JavaScript");

    let pid = page.process_id();
    assert!(pid.is_some_and(|p| p > 0), "pid proses halaman: {pid:?}");
    println!("ok: process_id");

    page.view().setFrameSize(objc2_foundation::NSSize::new(800.0, 600.0));
    let shot: ImageSlot = Rc::default();
    let sink = shot.clone();
    page.snapshot(400.0, Box::new(move |r| *sink.borrow_mut() = Some(r)));
    assert!(spin_until(Duration::from_secs(10), || shot.borrow().is_some()), "snapshot tidak dibalas");
    let bytes = shot.borrow_mut().take().unwrap().expect("snapshot berhasil");
    assert_eq!(&bytes[..2], &[0xFF, 0xD8], "bukan JPEG");
    println!("ok: snapshot JPEG {} byte", bytes.len());
}

/// Interaksi ala manusia: hover, press_key, select_option (<select> dan
/// checkbox), dan click_at (klik kiri, double click, klik kanan, koordinat non-finite).
fn human_interaction_scripts(engine: &WebKitEngine) {
    use browser_core::page_scripts as js;
    let events: Rc<RefCell<Vec<PageEvent>>> = Rc::default();
    let sink = events.clone();
    let page = engine.create_page(&StoreRef::Default, Box::new(move |e| sink.borrow_mut().push(e)));
    page.view().setFrameSize(objc2_foundation::NSSize::new(800.0, 600.0));

    let html = r#"<title>interaksi</title>
        <style>
          body { margin: 0; }
          #menu { width: 120px; height: 32px; }
          #target-box { position: fixed; left: 400px; top: 200px; width: 120px; height: 60px; }
        </style>
        <button id="hover-btn">Sorot Saya</button>
        <div id="menu">Menu Utama</div>
        <form id="search-form">
          <input id="search" placeholder="Cari">
        </form>
        <select id="plan">
          <option value="free">Free</option>
          <option value="pro">Pro</option>
          <option value="ent">Enterprise</option>
        </select>
        <label for="agree"><input id="agree" type="checkbox">Setuju</label>
        <div id="target-box" tabindex="0">Target</div>
        <script>
          window.__log = { hovers: [], keys: [], submits: 0, changes: [], clicks: [] };
          ['hover-btn', 'menu'].forEach(function(id) {
            var el = document.getElementById(id);
            ['pointerover', 'mouseover'].forEach(function(type) {
              el.addEventListener(type, function() { window.__log.hovers.push(id + ':' + type); });
            });
          });
          document.addEventListener('keydown', function(e) {
            window.__log.keys.push({
              target: e.target ? e.target.id || e.target.tagName.toLowerCase() : '',
              key: e.key,
              shiftKey: e.shiftKey
            });
          });
          document.getElementById('search-form').addEventListener('submit', function(e) {
            e.preventDefault();
            window.__log.submits += 1;
          });
          document.getElementById('plan').addEventListener('change', function(e) {
            window.__log.changes.push('plan:' + e.target.value);
          });
          document.getElementById('agree').addEventListener('change', function(e) {
            window.__log.changes.push('agree:' + e.target.checked);
          });
          var box = document.getElementById('target-box');
          ['click', 'dblclick', 'contextmenu'].forEach(function(type) {
            box.addEventListener(type, function(e) {
              e.preventDefault();
              window.__log.clicks.push({
                type: type,
                target: e.target.id,
                button: e.button,
                detail: e.detail,
                x: e.clientX,
                y: e.clientY
              });
            });
          });
        </script>"#;
    load_and_wait(&page, &events, html, "https://example.com/");

    // Daftar elemen supaya setiap elemen interaktif mendapat nomor data-mb-ref.
    let list = json(&page, js::LIST_ELEMENTS);
    let elements = list["elements"].as_array().unwrap();
    let hover_btn_ref = elements
        .iter()
        .find(|item| item["tag"] == "button" && item["text"] == "Sorot Saya")
        .unwrap_or_else(|| panic!("tombol hover tidak ditemukan di {list}"))["element"]
        .as_u64()
        .unwrap() as u32;
    let search_ref = elements
        .iter()
        .find(|item| item["tag"] == "input" && item["text"] == "Cari")
        .unwrap_or_else(|| panic!("input cari tidak ditemukan di {list}"))["element"]
        .as_u64()
        .unwrap() as u32;
    let select_ref = elements
        .iter()
        .find(|item| item["tag"] == "select")
        .unwrap_or_else(|| panic!("elemen select tidak ditemukan di {list}"))["element"]
        .as_u64()
        .unwrap() as u32;
    let checkbox_ref = elements
        .iter()
        .find(|item| item["tag"] == "input" && item["type"] == "checkbox")
        .unwrap_or_else(|| panic!("elemen checkbox tidak ditemukan di {list}"))["element"]
        .as_u64()
        .unwrap() as u32;

    // 1. hover(Some(el), None) dan hover(None, Some("#menu")).
    let hovered_el = json(&page, &js::hover(Some(hover_btn_ref), None));
    assert_eq!(hovered_el["hovered"], true, "{hovered_el}");
    assert_eq!(hovered_el["tag"], "button", "{hovered_el}");
    assert_eq!(hovered_el["text"], "Sorot Saya", "{hovered_el}");

    let hovered_sel = json(&page, &js::hover(None, Some("#menu")));
    assert_eq!(hovered_sel["hovered"], true, "{hovered_sel}");
    assert_eq!(hovered_sel["tag"], "div", "{hovered_sel}");
    assert_eq!(hovered_sel["text"], "Menu Utama", "{hovered_sel}");

    let hovers = json(&page, "JSON.stringify(window.__log.hovers)");
    let hover_list: Vec<&str> = hovers.as_array().unwrap().iter().map(|v| v.as_str().unwrap()).collect();
    assert!(hover_list.contains(&"hover-btn:pointerover"), "{hover_list:?}");
    assert!(hover_list.contains(&"hover-btn:mouseover"), "{hover_list:?}");
    assert!(hover_list.contains(&"menu:pointerover"), "{hover_list:?}");
    assert!(hover_list.contains(&"menu:mouseover"), "{hover_list:?}");
    println!("ok: hover lewat element ref dan selector (pointerover & mouseover)");

    // 2. press_key("Enter", &[], Some(el)) dan press_key("Escape", &["shift"], None).
    let pressed_enter = json(&page, &js::press_key("Enter", &[], Some(search_ref)));
    assert_eq!(pressed_enter["pressed"], true, "{pressed_enter}");
    assert_eq!(pressed_enter["key"], "Enter", "{pressed_enter}");
    assert_eq!(pressed_enter["target"], "input#search", "{pressed_enter}");

    let pressed_esc = json(&page, &js::press_key("Escape", &["shift".into()], None));
    assert_eq!(pressed_esc["pressed"], true, "{pressed_esc}");
    assert_eq!(pressed_esc["key"], "Escape", "{pressed_esc}");
    assert_eq!(pressed_esc["target"], "input#search", "{pressed_esc}");

    let keys = json(&page, "JSON.stringify(window.__log.keys)");
    let key_list = keys.as_array().unwrap();
    assert_eq!(key_list.len(), 2, "{key_list:?}");
    assert_eq!(key_list[0]["target"], "search", "{key_list:?}");
    assert_eq!(key_list[0]["key"], "Enter", "{key_list:?}");
    assert_eq!(key_list[0]["shiftKey"], false, "{key_list:?}");
    assert_eq!(key_list[1]["target"], "search", "{key_list:?}");
    assert_eq!(key_list[1]["key"], "Escape", "{key_list:?}");
    assert_eq!(key_list[1]["shiftKey"], true, "{key_list:?}");
    let submits = evaluate(&page, "String(window.__log.submits)").unwrap();
    assert_eq!(submits, "1", "Enter pada input dalam form harus memicu submit tepat sekali");

    // Pastikan preventDefault() pada keydown mencegah submit.
    evaluate(
        &page,
        "document.getElementById('search').addEventListener('keydown', function(e) { e.preventDefault(); }, { once: true }); 'ok'",
    )
    .unwrap();
    let prevented_enter = json(&page, &js::press_key("Enter", &[], Some(search_ref)));
    assert_eq!(prevented_enter["pressed"], true, "{prevented_enter}");
    let submits_after_prevent = evaluate(&page, "String(window.__log.submits)").unwrap();
    assert_eq!(submits_after_prevent, "1", "keydown preventDefault() tidak boleh memicu submit");
    println!("ok: press_key (Enter submit 1x + preventDefault + Escape dengan shiftKey)");

    // 3. select_option: value, label, dan toggle checkbox.
    let sel_val = json(&page, &js::select_option(select_ref, Some("pro"), None));
    assert_eq!(sel_val["selected"], true, "{sel_val}");
    assert_eq!(sel_val["value"], "pro", "{sel_val}");
    assert_eq!(sel_val["label"], "Pro", "{sel_val}");
    assert_eq!(evaluate(&page, "document.getElementById('plan').value").unwrap(), "pro");

    let sel_lbl = json(&page, &js::select_option(select_ref, None, Some("Enterprise")));
    assert_eq!(sel_lbl["selected"], true, "{sel_lbl}");
    assert_eq!(sel_lbl["value"], "ent", "{sel_lbl}");
    assert_eq!(sel_lbl["label"], "Enterprise", "{sel_lbl}");
    assert_eq!(evaluate(&page, "document.getElementById('plan').value").unwrap(), "ent");

    let chk_on = json(&page, &js::select_option(checkbox_ref, None, None));
    assert_eq!(chk_on["selected"], true, "{chk_on}");
    assert_eq!(chk_on["value"], "true", "{chk_on}");
    assert_eq!(evaluate(&page, "String(document.getElementById('agree').checked)").unwrap(), "true");

    let chk_off = json(&page, &js::select_option(checkbox_ref, None, None));
    assert_eq!(chk_off["selected"], true, "{chk_off}");
    assert_eq!(chk_off["value"], "false", "{chk_off}");
    assert_eq!(evaluate(&page, "String(document.getElementById('agree').checked)").unwrap(), "false");

    let changes = json(&page, "JSON.stringify(window.__log.changes)");
    assert_eq!(
        changes,
        serde_json::json!(["plan:pro", "plan:ent", "agree:true", "agree:false"]),
        "event change harus terpicu untuk setiap perubahan select dan checkbox"
    );
    println!("ok: select_option (<select> lewat value & label + toggle checkbox + event change)");

    // 4. click_at: klik kiri, double click, klik kanan, dan koordinat non-finite.
    let rect = json(&page, "JSON.stringify(document.getElementById('target-box').getBoundingClientRect())");
    let cx = rect["left"].as_f64().unwrap() + rect["width"].as_f64().unwrap() / 2.0;
    let cy = rect["top"].as_f64().unwrap() + rect["height"].as_f64().unwrap() / 2.0;

    let left_click = json(&page, &js::click_at(cx, cy, None, false));
    assert_eq!(left_click["tag"], "div", "{left_click}");
    assert_eq!(left_click["text"], "Target", "{left_click}");
    assert_eq!(left_click["clicked_at"]["x"], cx, "{left_click}");
    assert_eq!(left_click["clicked_at"]["y"], cy, "{left_click}");

    let dbl_click = json(&page, &js::click_at(cx, cy, None, true));
    assert_eq!(dbl_click["tag"], "div", "{dbl_click}");

    let right_click = json(&page, &js::click_at(cx, cy, Some("right"), false));
    assert_eq!(right_click["tag"], "div", "{right_click}");

    let clicks = json(&page, "JSON.stringify(window.__log.clicks)");
    let click_list = clicks.as_array().unwrap();
    assert_eq!(click_list.len(), 5, "{click_list:?}");
    assert_eq!(click_list[0]["type"], "click", "{click_list:?}");
    assert_eq!(click_list[0]["target"], "target-box", "{click_list:?}");
    assert_eq!(click_list[0]["button"], 0, "{click_list:?}");
    assert_eq!(click_list[0]["detail"], 1, "{click_list:?}");
    assert_eq!(click_list[3]["type"], "dblclick", "{click_list:?}");
    assert_eq!(click_list[3]["target"], "target-box", "{click_list:?}");
    assert_eq!(click_list[3]["detail"], 2, "{click_list:?}");
    assert_eq!(click_list[4]["type"], "contextmenu", "{click_list:?}");
    assert_eq!(click_list[4]["target"], "target-box", "{click_list:?}");
    assert_eq!(click_list[4]["button"], 2, "{click_list:?}");

    let nan_err = json(&page, &js::click_at(f64::NAN, cy, None, false));
    assert!(nan_err["error"].is_string(), "NaN harus menghasilkan JSON error: {nan_err}");
    let inf_err = json(&page, &js::click_at(cx, f64::INFINITY, None, false));
    assert!(inf_err["error"].is_string(), "Infinity harus menghasilkan JSON error: {inf_err}");
    println!("ok: click_at (kiri, double click -> dblclick, kanan -> contextmenu, dan error non-finite)");
}

fn capture(page: &engine_webkit::WebKitPage, area: browser_core::engine::Rect, scale: f64) -> Vec<u8> {
    let shot: ImageSlot = Rc::default();
    let sink = shot.clone();
    page.capture(area, scale, Box::new(move |r| *sink.borrow_mut() = Some(r)));
    assert!(shot.borrow().is_none(), "balasan capture tidak boleh sinkron");
    assert!(spin_until(Duration::from_secs(10), || shot.borrow().is_some()), "capture tidak dibalas");
    shot.borrow_mut().take().unwrap().expect("capture berhasil")
}

/// Ukuran (piksel) dan warna satu piksel JPEG, dibulatkan ke 0/255 per kanal.
fn decode(jpeg: &[u8]) -> objc2::rc::Retained<objc2_app_kit::NSBitmapImageRep> {
    assert_eq!(&jpeg[..2], &[0xFF, 0xD8], "bukan JPEG");
    let data = objc2_foundation::NSData::with_bytes(jpeg);
    objc2_app_kit::NSBitmapImageRep::imageRepWithData(&data).expect("JPEG bisa dibaca")
}

fn size(jpeg: &[u8]) -> (isize, isize) {
    let rep = decode(jpeg);
    (rep.pixelsWide(), rep.pixelsHigh())
}

fn color(jpeg: &[u8], x: isize, y: isize) -> &'static str {
    let rep = decode(jpeg);
    let space = objc2_app_kit::NSColorSpace::deviceRGBColorSpace();
    let c = rep.colorAtX_y(x, y).and_then(|c| c.colorUsingColorSpace(&space)).expect("warna piksel");
    let bit = |v: f64| v > 0.5;
    match (bit(c.redComponent()), bit(c.greenComponent()), bit(c.blueComponent())) {
        (true, false, false) => "merah",
        (true, true, false) => "kuning",
        (false, true, false) => "hijau",
        (false, false, true) => "biru",
        (true, false, true) => "magenta",
        (true, true, true) => "putih",
        (false, false, false) => "hitam",
        _ => "lain",
    }
}

fn mouse(page: &engine_webkit::WebKitPage, kind: &str, x: f64, y: f64) {
    let js = format!(
        "document.elementFromPoint({x},{y}).dispatchEvent(new MouseEvent('{kind}',{{bubbles:true,cancelable:true,clientX:{x},clientY:{y}}}));'ok'"
    );
    evaluate(page, &js).expect("event mouse terkirim");
}

/// Alat developer bawaan: DOM tree, inspectAt, edit inline style, Console
/// REPL dengan `$0`, capture network headers/payload/body di semua origin,
/// redaksi MCP non-lokal, dan `is_inspectable()`.
fn devtools_inspector(engine: &WebKitEngine) {
    use browser_core::devtools_scripts as ds;
    use browser_core::page_scripts as ps;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let server = std::thread::spawn(move || {
        for _ in 0..4 {
            let Ok((mut stream, _)) = listener.accept() else { break };
            let mut buf = [0u8; 4096];
            let n = stream.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]);
            if req.starts_with("OPTIONS ") {
                let resp = "HTTP/1.1 204 No Content\r\n\
                     Access-Control-Allow-Origin: *\r\n\
                     Access-Control-Allow-Methods: POST, GET, OPTIONS\r\n\
                     Access-Control-Allow-Headers: *\r\n\
                     Content-Length: 0\r\n\
                     Connection: close\r\n\r\n";
                let _ = stream.write_all(resp.as_bytes());
                continue;
            }
            let body = r#"{"hello":"devtools","count":7}"#;
            let resp = format!(
                "HTTP/1.1 200 OK\r\n\
                 Content-Type: application/json\r\n\
                 Access-Control-Allow-Origin: *\r\n\
                 Access-Control-Allow-Headers: *\r\n\
                 Access-Control-Expose-Headers: X-Test-Header\r\n\
                 X-Test-Header: mb-ok\r\n\
                 Content-Length: {}\r\n\
                 Connection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(resp.as_bytes());
            break;
        }
    });

    let events: Rc<RefCell<Vec<PageEvent>>> = Rc::default();
    let sink = events.clone();
    let page = engine.create_page(&StoreRef::Default, Box::new(move |e| sink.borrow_mut().push(e)));
    assert!(page.is_inspectable(), "WKWebView seharusnya inspectable secara default");
    page.view().setFrameSize(objc2_foundation::NSSize::new(800.0, 600.0));

    let html = format!(
        r#"<title>DevTools Test</title>
        <style>body{{margin:0}} .card{{width:200px;height:80px;padding:10px;margin:20px;color:rgb(10, 20, 30);}}</style>
        <div id="hero" class="card">Halo DevTools</div>
        <script>
          console.log('halo', {{a: 1, b: [2, 3]}});
          console.warn('peringatan-uji');
          fetch('http://{addr}/api/ping', {{
            method: 'POST',
            headers: {{'Content-Type': 'text/plain', 'X-Req': 'abc'}},
            body: 'payload-uji'
          }}).catch(function(){{}});
        </script>"#
    );
    // Muat sebagai origin non-lokal untuk menguji capture penuh DevTools
    // sekaligus memastikan MCP network_log tetap meredaksi situs non-lokal.
    load_and_wait(&page, &events, &html, "http://example.com/app");

    // Tunggu respons fetch tercatat di window.__mbDev.
    let got_net = spin_until(Duration::from_secs(5), || {
        let p = json(&page, &ds::poll_updates(0, 0));
        p["net"]
            .as_array()
            .is_some_and(|arr| arr.iter().any(|e| e["status"].as_u64() == Some(200) && e["body"].is_string()))
    });
    assert!(got_net, "fetch response body & headers tidak tertangkap di __mbDev");
    let _ = server.join();

    let polled = json(&page, &ds::poll_updates(0, 0));
    let logs = polled["logs"].as_array().unwrap();
    assert!(logs.iter().any(|l| l["level"] == "log" && l["args"].as_array().is_some_and(|a| a.len() == 2)));
    assert!(logs.iter().any(|l| l["level"] == "warn" && l["message"].as_str().unwrap().contains("peringatan-uji")));

    let net = polled["net"].as_array().unwrap();
    let ping = net.iter().find(|e| e["url"].as_str().unwrap_or("").contains("/api/ping")).unwrap();
    assert_eq!(ping["method"], "POST");
    assert_eq!(ping["req_body"], "payload-uji");
    assert_eq!(ping["req_headers"]["X-Req"], "abc");
    assert!(ping["body"].as_str().unwrap().contains("devtools"));

    // Pastikan MCP network_log tetap menjaga privasi untuk situs non-lokal.
    let mcp_net = json(&page, &ps::network_log(false, Some("/api/ping"), false, 20));
    let mcp_entry = &mcp_net["entries"].as_array().unwrap()[0];
    assert!(mcp_entry.get("body").is_none(), "MCP tidak boleh menerima body situs non-lokal: {mcp_entry}");
    assert!(mcp_entry.get("req_headers").is_none(), "MCP tidak boleh menerima req_headers: {mcp_entry}");

    // DOM tree + inspectAt + matched rules + box model.
    let root = json(&page, &ds::dom_root());
    assert_eq!(root["root"]["tag"], "html");
    let revealed = json(&page, &ds::dom_inspect_at(60.0, 50.0));
    let hero_id = revealed["selected_id"].as_u64().expect("selected_id ada") as u32;
    assert_eq!(revealed["detail"]["selector"], "#hero", "{revealed}");
    assert_eq!(revealed["detail"]["box_model"]["padding"]["t"], 10.0);
    assert!(
        revealed["detail"]["matched_rules"]
            .as_array()
            .is_some_and(|r| r.iter().any(|rule| rule["selector"].as_str().unwrap_or("").contains(".card"))),
        "matched_rules harus berisi .card: {revealed}"
    );

    // Edit inline style live.
    let mutated = json(&page, &ds::dom_set_style(hero_id, "color", "rgb(255, 0, 0)"));
    assert!(mutated["detail"]["inline_styles"].as_array().is_some_and(|s| !s.is_empty()));
    assert_eq!(evaluate(&page, "getComputedStyle(document.getElementById('hero')).color").unwrap(), "rgb(255, 0, 0)");

    // Console REPL dengan $0 dan await.
    let r1 = json_async(&page, &ds::console_eval("$0.id"));
    assert_eq!(r1["ok"], true, "{r1}");
    assert_eq!(r1["value"]["v"], "hero", "{r1}");
    let r2 = json_async(&page, &ds::console_eval("await Promise.resolve({ ok: 42 })"));
    assert_eq!(r2["ok"], true, "{r2}");
    assert_eq!(r2["value"]["t"], "object", "{r2}");

    // Search & cleanup.
    let found = json(&page, &ds::dom_search("#hero"));
    assert_eq!(found["matches"].as_array().unwrap().len(), 1);
    let cleaned = json(&page, &ds::dom_cleanup());
    assert_eq!(cleaned["ok"], true);
    println!(
        "ok: DevTools (DOM inspectAt, live style edit, Console REPL $0, Network headers/body, privasi MCP, isInspectable)"
    );
}

/// Alat visual: screenshot halaman penuh dan elemen (termasuk di luar
/// layar), mode gelap/terang, user agent HP, dan mode Pick Element.
fn visual_tools(engine: &WebKitEngine) {
    use browser_core::capture;
    use browser_core::engine::{ColorScheme, Rect};
    use browser_core::page_scripts as js;
    let events: Rc<RefCell<Vec<PageEvent>>> = Rc::default();
    let sink = events.clone();
    let page = engine.create_page(&StoreRef::Default, Box::new(move |e| sink.borrow_mut().push(e)));
    page.view().setFrameSize(objc2_foundation::NSSize::new(800.0, 600.0));
    // Scrollbar disembunyikan: tanpa trackpad (mis. runner CI) macOS memakai
    // scrollbar klasik yang memakan 15 px lebar halaman.
    let html = r#"<title>warna</title><style>body{margin:0}div{height:600px}::-webkit-scrollbar{display:none}</style>
        <div style="height:300px;background:#f00"></div><div style="height:300px;background:#ff0"></div>
        <div style="background:#0f0"></div><div style="background:#00f;position:relative">
        <span id="tombol" style="position:absolute;left:100px;top:300px;width:120px;height:40px;background:#f0f"></span></div>"#;
    load_and_wait(&page, &events, html, "http://localhost:8000/");

    let doc = json(&page, &js::document_size());
    assert_eq!((doc["width"].as_f64(), doc["height"].as_f64()), (Some(800.0), Some(1800.0)), "{doc}");
    let plan = capture::full_page(800.0, 1800.0);
    assert_eq!(plan.tiles.len(), 2);
    let first = capture(&page, plan.tiles[0], plan.scale);
    let second = capture(&page, plan.tiles[1], plan.scale);
    assert_eq!(size(&first), (800, 1600));
    assert_eq!(size(&second), (800, 200));
    assert_eq!(
        [color(&first, 10, 10), color(&first, 10, 450), color(&first, 10, 1000), color(&second, 10, 100)],
        ["merah", "kuning", "hijau", "biru"],
        "isi potongan halaman penuh (termasuk di luar layar) salah"
    );
    println!("ok: screenshot halaman penuh dipotong per 1600 px, bagian di luar layar ikut tergambar");

    let b = json(&page, &js::element_box("#tombol"));
    let area = Rect {
        x: b["x"].as_f64().unwrap(),
        y: b["y"].as_f64().unwrap(),
        width: b["width"].as_f64().unwrap(),
        height: b["height"].as_f64().unwrap(),
    };
    assert_eq!(area, Rect { x: 100.0, y: 1500.0, width: 120.0, height: 40.0 });
    let plan = capture::element(area);
    let shot = capture(&page, plan.tiles[0], plan.scale);
    assert_eq!(size(&shot), (272, 112), "elemen kecil diperbesar 2x plus padding");
    assert_eq!((color(&shot, 136, 56), color(&shot, 4, 4)), ("magenta", "biru"));
    assert!(json(&page, &js::element_box("#tidak-ada"))["error"].is_string());
    println!("ok: screenshot elemen di luar layar, diperbesar 2x");

    // Di dalam jendela, seperti tab aktif di aplikasi: AppKit baru menghitung
    // ulang tampilan view setelah appearance dilepas kalau view ada di jendela
    // (tab latar dihitung ulang saat dipasang ke jendela).
    let mtm = MainThreadMarker::new().unwrap();
    let window = unsafe {
        objc2_app_kit::NSWindow::initWithContentRect_styleMask_backing_defer(
            objc2::MainThreadOnly::alloc(mtm),
            objc2_foundation::NSRect::new(
                objc2_foundation::NSPoint::new(0.0, 0.0),
                objc2_foundation::NSSize::new(800.0, 600.0),
            ),
            objc2_app_kit::NSWindowStyleMask::Titled,
            objc2_app_kit::NSBackingStoreType::Buffered,
            false,
        )
    };
    unsafe { window.setReleasedWhenClosed(false) };
    window.contentView().unwrap().addSubview(&page.view());
    let dark = "String(matchMedia('(prefers-color-scheme: dark)').matches)";
    let system = evaluate(&page, dark).unwrap();
    page.set_color_scheme(ColorScheme::Light);
    assert!(spin_until(Duration::from_secs(2), || evaluate(&page, dark).unwrap() == "false"), "mode terang");
    page.set_color_scheme(ColorScheme::Dark);
    assert!(spin_until(Duration::from_secs(2), || evaluate(&page, dark).unwrap() == "true"), "mode gelap");
    page.set_color_scheme(ColorScheme::System);
    assert!(spin_until(Duration::from_secs(2), || evaluate(&page, dark).unwrap() == system), "kembali ke sistem");
    page.view().removeFromSuperview();
    window.close();
    println!("ok: prefers-color-scheme terang/gelap/sistem per tab");

    page.set_mobile_user_agent(true);
    let agent = evaluate(&page, "navigator.userAgent").unwrap();
    assert!(agent.contains("iPhone") && agent.contains("Mobile/"), "{agent}");
    page.set_mobile_user_agent(false);
    assert!(evaluate(&page, "navigator.userAgent").unwrap().contains("Macintosh"));
    println!("ok: user agent Safari iPhone bisa dipasang dan dilepas");

    let menu = r#"<title>menu</title><style>body{margin:0}a{display:block;height:40px}</style>
        <ul class="menu"><li><a class="item" href="javascript:void 0">Satu</a></li>
        <li><a class="item" href="javascript:void 0" onclick="document.title='diklik'">Dua</a></li></ul>"#;
    load_and_wait(&page, &events, menu, "http://localhost:8000/");
    let target = json(&page, "JSON.stringify(document.querySelectorAll('a.item')[1].getBoundingClientRect())");
    let (x, y) = (target["x"].as_f64().unwrap() + 5.0, target["y"].as_f64().unwrap() + 5.0);
    assert!(json(&page, &js::picked_element(None))["error"].as_str().unwrap().contains("Pick Element for Claude"));

    page.run_script(js::ELEMENT_PICKER);
    spin_until(Duration::from_millis(200), || false);
    mouse(&page, "mousemove", x, y);
    mouse(&page, "mousedown", x, y);
    mouse(&page, "click", x, y);
    let overlay = "String(!!document.querySelector('[data-mb-overlay]'))";
    assert_eq!(evaluate(&page, overlay).unwrap(), "true", "tanda Terpilih tampil sebentar setelah memilih");
    let picked = json(&page, &js::picked_element(None));
    assert_eq!(evaluate(&page, overlay).unwrap(), "false", "tanda Terpilih harus dibuang sebelum elemen difoto");
    let selector = picked["selector"].as_str().expect("selector").to_string();
    assert_eq!(picked["text"], "Dua", "{picked}");
    assert!(picked["document_box"]["width"].as_f64().unwrap() > 0.0);
    let same = format!("String(document.querySelector({:?})===document.querySelectorAll('a.item')[1])", selector);
    assert_eq!(evaluate(&page, &same).unwrap(), "true", "selector {selector} tidak menunjuk elemen yang dipilih");
    assert!(
        !title_becomes(&events, "diklik", Duration::from_millis(300)),
        "klik saat memilih tidak boleh sampai ke halaman"
    );
    println!("ok: Pick Element: elemen terpilih, selector unik ({selector}), klik tidak sampai ke halaman");

    page.run_script("var li=document.querySelectorAll('li')[1];li.innerHTML=li.innerHTML;");
    assert_eq!(
        json(&page, &js::picked_element(None))["text"],
        "Dua",
        "elemen yang dirender ulang dicari lewat selector"
    );

    page.run_script(js::ELEMENT_PICKER);
    spin_until(Duration::from_millis(200), || false);
    mouse(&page, "click", x, y);
    assert!(
        spin_until(Duration::from_secs(3), || evaluate(&page, overlay).unwrap() == "false"),
        "tanda Terpilih tidak hilang sendiri"
    );

    page.run_script(js::ELEMENT_PICKER);
    spin_until(Duration::from_millis(200), || false);
    page.run_script("dispatchEvent(new KeyboardEvent('keydown',{key:'Escape',bubbles:true,cancelable:true}))");
    spin_until(Duration::from_millis(200), || false);
    mouse(&page, "click", x, y);
    assert!(title_becomes(&events, "diklik", Duration::from_secs(2)), "setelah Esc, klik harus sampai ke halaman lagi");
    assert_eq!(evaluate(&page, "String(!document.querySelector('[data-mb-overlay]'))").unwrap(), "true");
    println!("ok: Esc membatalkan mode Pick Element");
}

fn credentials(events: &Rc<RefCell<Vec<PageEvent>>>) -> Vec<(String, String, String)> {
    events
        .borrow()
        .iter()
        .filter_map(|e| match e {
            PageEvent::CredentialSubmitted { origin, username, password } => {
                Some((origin.clone(), username.clone(), password.expose().to_string()))
            }
            _ => None,
        })
        .collect()
}

/// Pengelola password: penangkap login dan pengisi di content world
/// terpisah. Script halaman tidak bisa memalsukan pesan, origin berasal dari
/// frame, dan pengisian menolak origin lain.
fn password_scripts(engine: &WebKitEngine) {
    use browser_core::engine::Secret;
    let events: Rc<RefCell<Vec<PageEvent>>> = Rc::default();
    let sink = events.clone();
    let page = engine.create_page(&StoreRef::Default, Box::new(move |e| sink.borrow_mut().push(e)));
    let html = r#"<title>login</title>
        <form id="f" action="javascript:void 0">
          <input id="u" name="user" autocomplete="username">
          <input id="p" type="password">
          <button id="b" type="submit">Masuk</button>
        </form>
        <script>window.inputs = 0; document.getElementById('p').addEventListener('input', function(){ window.inputs++; });</script>"#;
    load_and_wait(&page, &events, html, "https://example.com/login");

    let reach = "typeof (window.webkit && webkit.messageHandlers && webkit.messageHandlers.mbPassword)";
    assert_eq!(evaluate(&page, reach).unwrap(), "undefined", "script halaman tidak boleh melihat handler password");
    page.run_script("try { webkit.messageHandlers.mbPassword.postMessage('{\"password\":\"palsu\"}'); } catch (e) {}");
    spin_until(Duration::from_millis(500), || false);
    assert!(credentials(&events).is_empty(), "pesan palsu dari halaman diterima");
    println!("ok: password: handler tidak terlihat dan tidak bisa dipalsukan script halaman");

    page.run_script("document.getElementById('u').value='dery'; document.getElementById('p').value='rahasia-1'; document.getElementById('b').click();");
    assert!(spin_until(Duration::from_secs(3), || !credentials(&events).is_empty()), "login tidak tertangkap");
    spin_until(Duration::from_millis(400), || false);
    assert_eq!(
        credentials(&events),
        vec![("https://example.com".into(), "dery".into(), "rahasia-1".into())],
        "satu kali saja (klik dan submit)"
    );
    let shown = format!("{:?}", events.borrow());
    assert!(!shown.contains("rahasia-1"), "password tercetak lewat Debug");
    println!("ok: password: login tertangkap sekali dengan origin dari frame, tidak tercetak di log");

    let fill = |origin: &str, user: &str, pass: &str| {
        let slot: Rc<RefCell<Option<Result<String, String>>>> = Rc::default();
        let sink = slot.clone();
        page.fill_login(origin, user, &Secret::new(pass.into()), Box::new(move |r| *sink.borrow_mut() = Some(r)));
        assert!(spin_until(Duration::from_secs(5), || slot.borrow().is_some()), "fill_login tidak dibalas");
        let text = slot.borrow_mut().take().unwrap().expect("script pengisi berjalan");
        serde_json::from_str::<serde_json::Value>(&text).unwrap()
    };
    page.run_script("document.getElementById('u').value=''; document.getElementById('p').value=''; window.inputs=0;");
    let wrong = fill("https://evil.example", "x", "bocor");
    assert!(wrong["error"].is_string(), "{wrong}");
    assert_eq!(evaluate(&page, "document.getElementById('p').value").unwrap(), "", "terisi di origin lain");
    let filled = fill("https://example.com", "baru", "isi-2");
    assert_eq!(
        (filled["filled_password"].clone(), filled["filled_username"].clone()),
        (serde_json::json!(true), serde_json::json!(true))
    );
    assert_eq!(
        evaluate(&page, "document.getElementById('u').value + '|' + document.getElementById('p').value").unwrap(),
        "baru|isi-2"
    );
    assert_eq!(evaluate(&page, "String(window.inputs > 0)").unwrap(), "true", "event input untuk framework");
    println!("ok: password: diisi hanya di origin yang sama, dengan event input");

    let steps = r#"<title>bertahap</title><div id="step"><input id="email" type="email"><button id="next">Berikutnya</button></div>
        <script>document.getElementById('next').onclick = function(){
          document.getElementById('step').innerHTML = '<input id="pw" type="password"><div role="button" id="go">Masuk</div>';
        };</script>"#;
    events.borrow_mut().clear();
    load_and_wait(&page, &events, steps, "https://accounts.example/signin");
    page.run_script("var e=document.getElementById('email'); e.value='dery@mail'; e.dispatchEvent(new Event('change',{bubbles:true})); document.getElementById('next').click();");
    spin_until(Duration::from_millis(300), || false);
    page.run_script("document.getElementById('pw').value='rahasia-3'; document.getElementById('go').click();");
    assert!(spin_until(Duration::from_secs(3), || !credentials(&events).is_empty()), "login bertahap tidak tertangkap");
    assert_eq!(credentials(&events)[0], ("https://accounts.example".into(), "dery@mail".into(), "rahasia-3".into()));
    println!("ok: password: login bertahap (username lalu password) tertangkap");
}

/// Panel HTML lokal: pesan dua arah, tidak bisa berpindah halaman, dan
/// webview-nya bebas setelah panel dilepas.
/// Navigasi dalam dokumen (pushState, #fragment) dilaporkan sebagai
/// `SameDocumentNavigation` tanpa `LoadFinished`; muat halaman tetap `UrlChanged`.
fn same_document_navigation(engine: &WebKitEngine) {
    let events: Rc<RefCell<Vec<PageEvent>>> = Rc::default();
    let sink = events.clone();
    let page = engine.create_page(&StoreRef::Default, Box::new(move |e| sink.borrow_mut().push(e)));
    load_and_wait(&page, &events, "<title>A</title><p>a</p>", "https://mb-history.test/a");
    let url = |s: &str| Url::parse(s).unwrap();

    events.borrow_mut().clear();
    evaluate(&page, "history.pushState({},'','/b');'ok'").unwrap();
    let b = PageEvent::SameDocumentNavigation(url("https://mb-history.test/b"));
    assert!(spin_until(Duration::from_secs(5), || events.borrow().contains(&b)), "pushState: {:?}", events.borrow());
    spin_until(Duration::from_millis(300), || false);
    assert!(!events.borrow().contains(&PageEvent::LoadFinished), "pushState tidak boleh LoadFinished");
    assert!(!events.borrow().iter().any(|e| matches!(e, PageEvent::UrlChanged(_))), "pushState bukan UrlChanged");
    println!("ok: pushState -> SameDocumentNavigation");

    events.borrow_mut().clear();
    evaluate(&page, "location.hash='bagian';'ok'").unwrap();
    let hash = PageEvent::SameDocumentNavigation(url("https://mb-history.test/b#bagian"));
    assert!(spin_until(Duration::from_secs(5), || events.borrow().contains(&hash)), "#fragment: {:?}", events.borrow());
    println!("ok: #fragment -> SameDocumentNavigation");

    load_and_wait(&page, &events, "<title>C</title><p>c</p>", "https://mb-history.test/c");
    let ev = events.borrow();
    assert!(ev.contains(&PageEvent::UrlChanged(url("https://mb-history.test/c"))), "muat halaman: {ev:?}");
    assert!(
        !ev.iter().any(|e| matches!(e, PageEvent::SameDocumentNavigation(_))),
        "muat halaman bukan SameDocumentNavigation: {ev:?}"
    );
    println!("ok: muat halaman baru -> UrlChanged");
}

/// Jawaban `request_activity` berikutnya: (media, draft).
fn activity(page: &engine_webkit::WebKitPage, events: &Rc<RefCell<Vec<PageEvent>>>) -> (bool, bool) {
    events.borrow_mut().clear();
    page.request_activity();
    let replied =
        spin_until(Duration::from_secs(5), || events.borrow().iter().any(|e| matches!(e, PageEvent::Activity { .. })));
    assert!(replied, "request_activity tidak dibalas");
    events
        .borrow()
        .iter()
        .find_map(|e| match e {
            PageEvent::Activity { media, draft } => Some((*media, *draft)),
            _ => None,
        })
        .unwrap()
}

/// Pelacak teks yang belum dikirim: hanya ketikan sungguhan yang dihitung,
/// dan draft hilang setelah dikirim, dikosongkan, atau kolomnya dibuang.
fn drafts(engine: &WebKitEngine) {
    let events: Rc<RefCell<Vec<PageEvent>>> = Rc::default();
    let sink = events.clone();
    let page = engine.create_page(&StoreRef::Default, Box::new(move |e| sink.borrow_mut().push(e)));
    let html = r#"<title>draft</title>
        <form id="f" onsubmit="event.preventDefault()"><textarea id="komentar"></textarea><input id="cari" type="text"><input id="rahasia" type="password"></form>
        <div id="editor" contenteditable="true"></div>"#;
    load_and_wait(&page, &events, html, "http://localhost:8000/artikel");
    let check = |what: &str, expected: bool| {
        let (media, draft) = activity(&page, &events);
        assert!(!media, "{what}: media seharusnya tidak aktif");
        assert_eq!(draft, expected, "{what}");
        println!("ok: draft {what} -> {draft}");
    };
    // execCommand('insertText') lewat jalur editing WebKit, jadi event input-nya
    // isTrusted seperti ketikan keyboard.
    let type_into = |id: &str, text: &str| {
        let js =
            format!("document.getElementById('{id}').focus();document.execCommand('insertText',false,'{text}');'ok'");
        evaluate(&page, &js).expect("mengetik");
    };

    check("halaman baru", false);
    evaluate(&page, "const t=document.getElementById('komentar');t.value='diisi script';t.dispatchEvent(new Event('input',{bubbles:true}));'ok'").unwrap();
    check("isian dari script halaman tidak dihitung", false);

    evaluate(&page, "document.getElementById('komentar').value='';'ok'").unwrap();
    type_into("komentar", "komentar panjang");
    check("textarea yang diketik", true);
    evaluate(&page, "document.getElementById('komentar').value='   ';'ok'").unwrap();
    check("textarea dikosongkan", false);

    type_into("rahasia", "hunter2");
    check("password tidak dihitung", false);

    type_into("komentar", "lagi");
    evaluate(&page, "document.getElementById('f').requestSubmit();'ok'").unwrap();
    check("form dikirim", false);

    type_into("editor", "draft editor");
    check("editor contenteditable", true);
    evaluate(&page, "document.getElementById('editor').remove();'ok'").unwrap();
    check("editor dibuang (pesan terkirim)", false);

    type_into("cari", "lofi");
    check("kolom satu baris", true);
    evaluate(&page, "history.pushState({},'','/hasil?q=lofi');'ok'").unwrap();
    check("kolom satu baris setelah halaman berpindah", false);

    type_into("komentar", "ditinggal");
    evaluate(&page, "history.pushState({},'','/lain');'ok'").unwrap();
    check("textarea tetap dihitung setelah halaman berpindah", true);

    let hidden = evaluate(&page, "typeof window.__mbDraft").unwrap();
    assert_eq!(hidden, "undefined", "pelacak terlihat oleh script halaman");
    println!("ok: pelacak draft tidak terlihat dari halaman");
}

fn panel_bridge(mtm: MainThreadMarker) {
    let html = r#"<script>
        function post(o){ webkit.messageHandlers.mb.postMessage(JSON.stringify(o)); }
        window.mbReceive = function(m){
          if (m.t === 'go') { location.href = 'https://example.com/'; setTimeout(function(){ post({t:'href', href: location.href}); }, 800); }
          else post({t:'echo', got: m.text});
        };
        post({t:'ready'});
    </script>"#;
    let inbox: Rc<RefCell<Vec<serde_json::Value>>> = Rc::default();
    let sink = inbox.clone();
    // Pool per langkah, seperti event loop AppKit di aplikasi: objek yang
    // di-autorelease saat membuat webview harus dikuras supaya bisa bebas.
    let panel = objc2::rc::autoreleasepool(|_| {
        engine_webkit::PanelView::new(
            mtm,
            html,
            Box::new(move |text| sink.borrow_mut().push(serde_json::from_str(&text).unwrap())),
        )
    });
    let has = |t: &str| inbox.borrow().iter().any(|m| m["t"] == t);
    assert!(spin_until(Duration::from_secs(10), || has("ready")), "panel tidak mengirim ready");
    objc2::rc::autoreleasepool(|_| {
        panel.send(&serde_json::json!({"t": "echo", "text": "halo \u{2028} \"kutip\" </script>"}).to_string())
    });
    assert!(spin_until(Duration::from_secs(5), || has("echo")), "pesan ke panel tidak sampai");
    assert_eq!(inbox.borrow().iter().find(|m| m["t"] == "echo").unwrap()["got"], "halo \u{2028} \"kutip\" </script>");
    println!("ok: panel: pesan dua arah (termasuk U+2028, kutip, dan </script>)");

    objc2::rc::autoreleasepool(|_| panel.send(r#"{"t":"go"}"#));
    assert!(spin_until(Duration::from_secs(5), || has("href")), "panel tidak melapor");
    assert_eq!(
        inbox.borrow().iter().find(|m| m["t"] == "href").unwrap()["href"],
        "about:blank",
        "panel tidak boleh berpindah halaman"
    );
    println!("ok: panel: navigasi ke situs lain diblokir");

    let weak = objc2::rc::autoreleasepool(|_| objc2::rc::Weak::from(&*panel.view()));
    objc2::rc::autoreleasepool(|_| drop(panel));
    assert!(spin_until(Duration::from_secs(5), || weak.load().is_none()), "webview panel masih hidup setelah dilepas");
    println!("ok: panel: webview dibebaskan setelah ditutup");
}

fn favicon_candidates(engine: &WebKitEngine) {
    use browser_core::favicon::ICON_CANDIDATES_JS;
    let events: Rc<RefCell<Vec<PageEvent>>> = Rc::default();
    let sink = events.clone();
    let page = engine.create_page(&StoreRef::Default, Box::new(move |e| sink.borrow_mut().push(e)));
    let html = r#"<title>ikon</title><link rel="icon" sizes="32x32" href="/a.png">
        <script>document.querySelectorAll = () => []; Array.from = () => [];</script>"#;
    load_and_wait(&page, &events, html, "https://example.com/");
    let slot: Rc<RefCell<Option<Result<String, String>>>> = Rc::default();
    let reply = slot.clone();
    page.evaluate_isolated(ICON_CANDIDATES_JS, Box::new(move |r| *reply.borrow_mut() = Some(r)));
    assert!(slot.borrow().is_none(), "balasan evaluate_isolated tidak boleh sinkron");
    assert!(spin_until(Duration::from_secs(5), || slot.borrow().is_some()), "evaluate_isolated tidak dibalas");
    let text = slot.borrow_mut().take().unwrap().expect("script berhasil");
    assert!(text.contains("https://example.com/a.png"), "kandidat ikon tidak terbaca: {text}");
    println!("ok: kandidat favicon dibaca di dunia script terpisah");
}

/// Server HTTP mini di 127.0.0.1:0 untuk menguji isolasi cookie & localStorage
/// antar `WKWebsiteDataStore` sungguhan.
struct LocalHttpServer {
    port: u16,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl LocalHttpServer {
    fn start() -> Self {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind 127.0.0.1:0");
        let port = listener.local_addr().unwrap().port();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = stop.clone();

        let handle = std::thread::spawn(move || {
            for stream in listener.incoming() {
                if stop_bg.load(Ordering::Relaxed) {
                    break;
                }
                let Ok(mut stream) = stream else { continue };
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                let mut buf = [0u8; 4096];
                let mut req = Vec::new();
                loop {
                    match stream.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            req.extend_from_slice(&buf[..n]);
                            if req.windows(4).any(|w| w == b"\r\n\r\n") || req.len() >= 16384 {
                                break;
                            }
                        }
                    }
                }
                let text = String::from_utf8_lossy(&req);
                let path = text.lines().next().and_then(|l| l.split_whitespace().nth(1)).unwrap_or("/");
                let cookie_header = text
                    .lines()
                    .skip(1)
                    .find_map(|line| {
                        let (k, v) = line.split_once(':')?;
                        k.eq_ignore_ascii_case("cookie").then(|| v.trim().to_string())
                    })
                    .unwrap_or_default();

                let mut extra_headers = String::new();
                if let Some(pair) = path.strip_prefix("/set-cookie?pair=") {
                    extra_headers.push_str(&format!("Set-Cookie: {pair}; Path=/\r\n"));
                }

                let cookie_json = serde_json::to_string(&cookie_header).unwrap();
                let body = format!(
                    "<!doctype html><title>store-test</title>\
                     <a id=\"popup\" href=\"/child\" target=\"_blank\">Child</a>\
                     <script>window.__serverCookie = {cookie_json};</script>"
                );
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\n\
                     Content-Length: {}\r\n{extra_headers}Connection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
            }
        });

        Self { port, stop, handle: Some(handle) }
    }

    fn url(&self, path: &str) -> Url {
        Url::parse(&format!("http://127.0.0.1:{}{path}", self.port)).unwrap()
    }
}

impl Drop for LocalHttpServer {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        let _ = std::net::TcpStream::connect(("127.0.0.1", self.port));
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn load_url_and_wait(page: &engine_webkit::WebKitPage, events: &Rc<RefCell<Vec<PageEvent>>>, url: &Url) {
    events.borrow_mut().clear();
    objc2::rc::autoreleasepool(|_| page.load(url));
    let loaded = spin_until(Duration::from_secs(10), || events.borrow().contains(&PageEvent::LoadFinished));
    assert!(loaded, "URL {url} tidak selesai dimuat; event: {:?}", events.borrow());
}

fn eval_pooled(page: &engine_webkit::WebKitPage, script: &str) -> Result<String, String> {
    let slot: Rc<RefCell<Option<Result<String, String>>>> = Rc::default();
    let sink = slot.clone();
    objc2::rc::autoreleasepool(|_| page.evaluate(script, Box::new(move |r| *sink.borrow_mut() = Some(r))));
    assert!(slot.borrow().is_none(), "balasan evaluate tidak boleh sinkron");
    assert!(spin_until(Duration::from_secs(5), || slot.borrow().is_some()), "evaluate tidak dibalas");
    slot.borrow_mut().take().unwrap()
}

fn fetch_identifiers(engine: &WebKitEngine) -> Vec<String> {
    let slot: Rc<RefCell<Option<Vec<String>>>> = Rc::default();
    let sink = slot.clone();
    objc2::rc::autoreleasepool(|_| {
        engine.fetch_all_store_identifiers(Box::new(move |ids| *sink.borrow_mut() = Some(ids)));
    });
    assert!(
        spin_until(Duration::from_secs(10), || slot.borrow().is_some()),
        "fetch_all_store_identifiers tidak dibalas"
    );
    slot.borrow_mut().take().unwrap()
}

fn remove_store_wait(engine: &WebKitEngine, uuid: &str) -> Result<(), String> {
    let slot: Rc<RefCell<Option<Result<(), String>>>> = Rc::default();
    let sink = slot.clone();
    objc2::rc::autoreleasepool(|_| {
        engine.remove_store(uuid, Some(Box::new(move |r| *sink.borrow_mut() = Some(r))));
    });
    assert!(spin_until(Duration::from_secs(10), || slot.borrow().is_some()), "remove_store tidak dibalas");
    slot.borrow_mut().take().unwrap()
}

fn clear_store_wait(engine: &WebKitEngine, store: &browser_core::spaces_file::StoreRef) {
    let done: Rc<RefCell<bool>> = Rc::default();
    let sink = done.clone();
    objc2::rc::autoreleasepool(|_| {
        engine.clear_store(store, Some(Box::new(move || *sink.borrow_mut() = true)));
    });
    assert!(spin_until(Duration::from_secs(10), || *done.borrow()), "clear_store tidak dibalas");
}

/// Gerbang tahap 2 (§5): isolasi cookie & localStorage antara `StoreRef::Default`
/// dan `StoreRef::Identified(uuid)`, keberlanjutan antar halaman di store yang
/// sama, `clear_store`, `remove_store` setelah halaman dilepas, dan
/// `forget_http3_hints` di semua store aktif.
fn website_data_stores(engine: &WebKitEngine) {
    use browser_core::spaces_file::StoreRef;
    use objc2_foundation::NSUUID;

    let server = LocalHttpServer::start();
    let test_uuid = objc2::rc::autoreleasepool(|_| NSUUID::UUID().UUIDString().to_string().to_ascii_lowercase());
    let default_ref = StoreRef::Default;
    let work_ref = StoreRef::Identified(test_uuid.clone());

    let ev_def: Rc<RefCell<Vec<PageEvent>>> = Rc::default();
    let sink_def = ev_def.clone();
    let page_def = objc2::rc::autoreleasepool(|_| {
        engine.create_page_in_store(&default_ref, Box::new(move |e| sink_def.borrow_mut().push(e)))
    });

    // 1. Tulis cookie (JS + HTTP Set-Cookie) dan localStorage di Default.
    load_url_and_wait(&page_def, &ev_def, &server.url("/set-cookie?pair=mb_smoke_http=default_http"));
    eval_pooled(
        &page_def,
        "document.cookie='mb_smoke_js=default_js; path=/'; localStorage.setItem('mb_smoke_ls','default_val'); 'ok'",
    )
    .unwrap();
    load_url_and_wait(&page_def, &ev_def, &server.url("/"));
    let def_cookie = eval_pooled(&page_def, "document.cookie").unwrap();
    let def_srv = eval_pooled(&page_def, "window.__serverCookie").unwrap();
    let def_ls = eval_pooled(&page_def, "String(localStorage.getItem('mb_smoke_ls'))").unwrap();
    assert!(
        def_cookie.contains("mb_smoke_js=default_js") && def_cookie.contains("mb_smoke_http=default_http"),
        "{def_cookie}"
    );
    assert!(def_srv.contains("mb_smoke_js=default_js") && def_srv.contains("mb_smoke_http=default_http"), "{def_srv}");
    assert_eq!(def_ls, "default_val");

    // 2. Halaman di store teridentifikasi tidak boleh melihat cookie/localStorage Default.
    let ev_w1: Rc<RefCell<Vec<PageEvent>>> = Rc::default();
    let sink_w1 = ev_w1.clone();
    let page_w1 = objc2::rc::autoreleasepool(|_| {
        engine.create_page_in_store(&work_ref, Box::new(move |e| sink_w1.borrow_mut().push(e)))
    });
    load_url_and_wait(&page_w1, &ev_w1, &server.url("/"));
    assert!(
        !eval_pooled(&page_w1, "document.cookie").unwrap().contains("default_"),
        "cookie Default bocor ke store Work"
    );
    assert!(
        !eval_pooled(&page_w1, "window.__serverCookie").unwrap().contains("default_"),
        "header Cookie Default bocor ke Work"
    );
    assert_eq!(
        eval_pooled(&page_w1, "String(localStorage.getItem('mb_smoke_ls'))").unwrap(),
        "null",
        "localStorage Default bocor ke store Work"
    );

    // 3. Tulis cookie & localStorage milik Work, lalu pastikan Default tidak melihatnya.
    load_url_and_wait(&page_w1, &ev_w1, &server.url("/set-cookie?pair=mb_smoke_http=work_http"));
    eval_pooled(
        &page_w1,
        "document.cookie='mb_smoke_js=work_js; path=/'; localStorage.setItem('mb_smoke_ls','work_val'); 'ok'",
    )
    .unwrap();
    load_url_and_wait(&page_def, &ev_def, &server.url("/"));
    let def_cookie = eval_pooled(&page_def, "document.cookie").unwrap();
    let def_srv = eval_pooled(&page_def, "window.__serverCookie").unwrap();
    assert!(
        def_cookie.contains("default_js") && !def_cookie.contains("work_"),
        "cookie Work bocor ke Default: {def_cookie}"
    );
    assert!(
        def_srv.contains("default_http") && !def_srv.contains("work_"),
        "header Cookie Work bocor ke Default: {def_srv}"
    );
    assert_eq!(
        eval_pooled(&page_def, "String(localStorage.getItem('mb_smoke_ls'))").unwrap(),
        "default_val",
        "localStorage Work bocor ke Default"
    );
    println!("ok: isolasi cookie (JS & HTTP) dan localStorage antara Default dan Identified");

    // 4. Halaman kedua di store Work (termasuk tautan target=_blank -> OpenInNewTab)
    // mewarisi cookie dan localStorage store Work.
    ev_w1.borrow_mut().clear();
    eval_pooled(&page_w1, "document.getElementById('popup').click(); 'ok'").unwrap();
    let opened =
        spin_until(Duration::from_secs(5), || ev_w1.borrow().iter().any(|e| matches!(e, PageEvent::OpenInNewTab(_))));
    assert!(opened, "OpenInNewTab tidak terkirim dari target=_blank");
    let child_url = ev_w1
        .borrow()
        .iter()
        .find_map(|e| match e {
            PageEvent::OpenInNewTab(u) => Some(u.clone()),
            _ => None,
        })
        .unwrap();

    let ev_w2: Rc<RefCell<Vec<PageEvent>>> = Rc::default();
    let sink_w2 = ev_w2.clone();
    let page_w2 = objc2::rc::autoreleasepool(|_| {
        engine.create_page_in_store(&work_ref, Box::new(move |e| sink_w2.borrow_mut().push(e)))
    });
    load_url_and_wait(&page_w2, &ev_w2, &child_url);
    let w2_cookie = eval_pooled(&page_w2, "document.cookie").unwrap();
    let w2_srv = eval_pooled(&page_w2, "window.__serverCookie").unwrap();
    assert!(w2_cookie.contains("mb_smoke_js=work_js") && w2_cookie.contains("mb_smoke_http=work_http"), "{w2_cookie}");
    assert!(w2_srv.contains("mb_smoke_js=work_js") && w2_srv.contains("mb_smoke_http=work_http"), "{w2_srv}");
    assert!(!w2_cookie.contains("default_") && !w2_srv.contains("default_"));
    assert_eq!(eval_pooled(&page_w2, "String(localStorage.getItem('mb_smoke_ls'))").unwrap(), "work_val");
    println!("ok: halaman kedua (dan OpenInNewTab) di store yang sama mempertahankan cookie & localStorage");

    // 5. fetch_all_store_identifiers mencantumkan store Work.
    let ids = fetch_identifiers(engine);
    assert!(ids.contains(&test_uuid), "test UUID {test_uuid} tidak ada di fetch_all_store_identifiers: {ids:?}");
    println!("ok: fetch_all_store_identifiers mencantumkan store teridentifikasi");

    // 6. forget_http3_hints berjalan bersih lintas semua store aktif.
    objc2::rc::autoreleasepool(|_| engine.forget_http3_hints());
    spin_until(Duration::from_millis(200), || false);
    println!("ok: forget_http3_hints berjalan bersih lintas semua store aktif");

    // 7. clear_store membersihkan data store Work tanpa menyentuh Default.
    clear_store_wait(engine, &work_ref);
    load_url_and_wait(&page_w2, &ev_w2, &server.url("/"));
    assert!(
        !eval_pooled(&page_w2, "document.cookie").unwrap().contains("work_"),
        "cookie Work tersisa setelah clear_store"
    );
    assert_eq!(
        eval_pooled(&page_w2, "String(localStorage.getItem('mb_smoke_ls'))").unwrap(),
        "null",
        "localStorage Work tersisa setelah clear_store"
    );
    load_url_and_wait(&page_def, &ev_def, &server.url("/"));
    assert_eq!(
        eval_pooled(&page_def, "String(localStorage.getItem('mb_smoke_ls'))").unwrap(),
        "default_val",
        "clear_store Work tidak boleh menghapus Default"
    );
    println!("ok: clear_store membersihkan store target tanpa menyentuh Default");

    // Tulis ulang data ke Work sebelum menguji remove_store, agar pembuktian
    // bahwa store segar setelah remove_store kosong benar-benar bermakna.
    eval_pooled(
        &page_w2,
        "document.cookie='mb_smoke_js=before_remove; path=/'; localStorage.setItem('mb_smoke_ls','before_remove'); 'ok'",
    )
    .unwrap();

    // 8. Lepas semua halaman store Work, lalu hapus store.
    let weak_w1 = objc2::rc::autoreleasepool(|_| objc2::rc::Weak::from(&*page_w1.view()));
    let weak_w2 = objc2::rc::autoreleasepool(|_| objc2::rc::Weak::from(&*page_w2.view()));
    objc2::rc::autoreleasepool(|_| {
        drop(page_w1);
        drop(page_w2);
    });
    assert!(
        spin_until(Duration::from_secs(5), || weak_w1.load().is_none() && weak_w2.load().is_none()),
        "WKWebView store Work belum bebas sebelum remove_store (w1={}, w2={})",
        weak_w1.load().is_some(),
        weak_w2.load().is_some()
    );
    remove_store_wait(engine, &test_uuid).expect("remove_store harus berhasil setelah semua halaman dilepas");
    let ids_after = fetch_identifiers(engine);
    assert!(!ids_after.contains(&test_uuid), "test UUID {test_uuid} masih muncul setelah remove_store: {ids_after:?}");

    // Pastikan membuka ulang UUID yang sama menghasilkan penyimpanan kosong,
    // lalu uji remove_store langsung sesudah drop(page) (seperti alur delete_space).
    let ev_fresh: Rc<RefCell<Vec<PageEvent>>> = Rc::default();
    let sink_fresh = ev_fresh.clone();
    let page_fresh = objc2::rc::autoreleasepool(|_| {
        engine.create_page_in_store(&work_ref, Box::new(move |e| sink_fresh.borrow_mut().push(e)))
    });
    load_url_and_wait(&page_fresh, &ev_fresh, &server.url("/"));
    assert!(!eval_pooled(&page_fresh, "document.cookie").unwrap().contains("before_remove"));
    assert_eq!(eval_pooled(&page_fresh, "String(localStorage.getItem('mb_smoke_ls'))").unwrap(), "null");
    objc2::rc::autoreleasepool(|_| drop(page_fresh));
    remove_store_wait(engine, &test_uuid).expect("remove_store langsung setelah drop(page) harus berhasil");
    let ids_final = fetch_identifiers(engine);
    assert!(!ids_final.contains(&test_uuid), "store test masih tersisa setelah pembersihan akhir: {ids_final:?}");
    println!("ok: remove_store menghapus store setelah halaman dilepas (termasuk langsung sesudah drop)");

    // 9. UUID rusak dan UUID nol ditolak secara aman tanpa crash.
    assert!(remove_store_wait(engine, "bukan-uuid").is_err());
    assert!(remove_store_wait(engine, "00000000-0000-0000-0000-000000000000").is_err());
    println!("ok: UUID tidak valid dan UUID nol ditolak tanpa crash");

    // Bersihkan cookie & localStorage uji yang kita tulis di Default.
    eval_pooled(
        &page_def,
        "document.cookie='mb_smoke_js=; max-age=0; path=/';\
         document.cookie='mb_smoke_http=; max-age=0; path=/';\
         localStorage.removeItem('mb_smoke_ls'); 'ok'",
    )
    .unwrap();
    objc2::rc::autoreleasepool(|_| drop(page_def));
}

/// Server HTTP mini yang bisa merespons berdasarkan path untuk menguji
/// `reload_from_origin`, iframe draft, dan iframe password lintas origin.
struct CustomHttpServer {
    port: u16,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl CustomHttpServer {
    fn start(handler: impl Fn(&str) -> (String, String) + Send + 'static) -> Self {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind 127.0.0.1:0");
        let port = listener.local_addr().unwrap().port();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = stop.clone();

        let handle = std::thread::spawn(move || {
            for stream in listener.incoming() {
                if stop_bg.load(Ordering::Relaxed) {
                    break;
                }
                let Ok(mut stream) = stream else { continue };
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                let mut buf = [0u8; 4096];
                let mut req = Vec::new();
                loop {
                    match stream.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            req.extend_from_slice(&buf[..n]);
                            if req.windows(4).any(|w| w == b"\r\n\r\n") || req.len() >= 16384 {
                                break;
                            }
                        }
                    }
                }
                let text = String::from_utf8_lossy(&req);
                let path = text.lines().next().and_then(|l| l.split_whitespace().nth(1)).unwrap_or("/");
                let (extra_headers, body) = handler(path);
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\n\
                     Content-Length: {}\r\n{extra_headers}Connection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
            }
        });

        Self { port, stop, handle: Some(handle) }
    }

    fn url(&self, path: &str) -> Url {
        Url::parse(&format!("http://127.0.0.1:{}{path}", self.port)).unwrap()
    }

    fn origin(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }
}

impl Drop for CustomHttpServer {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        let _ = std::net::TcpStream::connect(("127.0.0.1", self.port));
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

/// `reload_from_origin` melewati cache HTTP lokal dan `set_zoom` mengubah
/// faktor perbesaran halaman (`pageZoom` dan viewport CSS).
fn reload_and_zoom(engine: &WebKitEngine) {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let hits = Arc::new(AtomicUsize::new(0));
    let hits_srv = hits.clone();
    let server = CustomHttpServer::start(move |path| {
        if path == "/cached" {
            let n = hits_srv.fetch_add(1, Ordering::SeqCst) + 1;
            (
                "Cache-Control: public, max-age=3600\r\n".into(),
                format!("<!doctype html><title>hit-{n}</title><p>ok</p>"),
            )
        } else {
            (String::new(), "<!doctype html><title>other</title>".into())
        }
    });

    let events: Rc<RefCell<Vec<PageEvent>>> = Rc::default();
    let sink = events.clone();
    let page = engine.create_page(&StoreRef::Default, Box::new(move |e| sink.borrow_mut().push(e)));
    page.view().setFrameSize(objc2_foundation::NSSize::new(800.0, 600.0));

    load_url_and_wait(&page, &events, &server.url("/cached"));
    assert_eq!(hits.load(Ordering::SeqCst), 1);
    assert_eq!(evaluate(&page, "document.title").unwrap(), "hit-1");

    events.borrow_mut().clear();
    page.reload_from_origin();
    assert!(
        spin_until(Duration::from_secs(10), || events.borrow().contains(&PageEvent::LoadFinished)),
        "reload_from_origin tidak selesai dimuat"
    );
    assert!(hits.load(Ordering::SeqCst) >= 2, "reload_from_origin seharusnya meminta ulang dari origin");
    assert_eq!(evaluate(&page, "document.title").unwrap(), "hit-2");
    println!("ok: reload_from_origin melewati cache HTTP lokal");

    assert!((page.page_zoom() - 1.0).abs() < 1e-6);
    assert_eq!(evaluate(&page, "String(Math.round(window.innerWidth))").unwrap(), "800");
    page.set_zoom(2.0);
    assert!((page.page_zoom() - 2.0).abs() < 1e-6);
    assert!(
        spin_until(Duration::from_secs(3), || evaluate(&page, "String(Math.round(window.innerWidth))").unwrap()
            == "400"),
        "set_zoom(2.0) tidak memperkecil viewport CSS: {}",
        evaluate(&page, "String(window.innerWidth)").unwrap()
    );
    page.set_zoom(1.0);
    assert!((page.page_zoom() - 1.0).abs() < 1e-6);
    assert!(
        spin_until(Duration::from_secs(3), || evaluate(&page, "String(Math.round(window.innerWidth))").unwrap()
            == "800"),
        "set_zoom(1.0) tidak mengembalikan viewport CSS"
    );
    println!("ok: set_zoom mengubah pageZoom dan ukuran viewport CSS");
}

fn evaluate_isolated(page: &engine_webkit::WebKitPage, script: &str) -> Result<String, String> {
    let slot: Rc<RefCell<Option<Result<String, String>>>> = Rc::default();
    let sink = slot.clone();
    page.evaluate_isolated(script, Box::new(move |r| *sink.borrow_mut() = Some(r)));
    assert!(slot.borrow().is_none(), "balasan evaluate_isolated tidak boleh sinkron");
    assert!(spin_until(Duration::from_secs(5), || slot.borrow().is_some()), "evaluate_isolated tidak dibalas");
    slot.borrow_mut().take().unwrap()
}

/// Find in Page (`find`, `step`, `clear`) di content world terpisah.
fn find_in_page_smoke(engine: &WebKitEngine) {
    use browser_core::find_in_page::{self, FindResult};

    let events: Rc<RefCell<Vec<PageEvent>>> = Rc::default();
    let sink = events.clone();
    let page = engine.create_page(&StoreRef::Default, Box::new(move |e| sink.borrow_mut().push(e)));
    let html = r#"<title>find</title>
        <p>Halo Nesaia pertama</p>
        <p>Ini nesaia kedua dan NESAIA ketiga.</p>
        <div data-mb-overlay>Nesaia di overlay harus dilewati</div>"#;
    load_and_wait(&page, &events, html, "https://example.com/find");

    let run_find = |script: String| -> FindResult {
        let raw = evaluate_isolated(&page, &script).expect("script find_in_page berhasil");
        serde_json::from_str(&raw).unwrap_or_else(|e| panic!("hasil find_in_page bukan JSON ({e}): {raw}"))
    };

    assert_eq!(run_find(find_in_page::find("nesaia")), FindResult { total: 3, current: 1 });
    assert_eq!(
        evaluate(&page, "typeof window.__mbFind").unwrap(),
        "undefined",
        "runtime find_in_page tidak boleh terlihat di page world"
    );
    assert_eq!(run_find(find_in_page::step(true)), FindResult { total: 3, current: 2 });
    assert_eq!(run_find(find_in_page::step(true)), FindResult { total: 3, current: 3 });
    assert_eq!(run_find(find_in_page::step(true)), FindResult { total: 3, current: 1 });
    assert_eq!(run_find(find_in_page::step(false)), FindResult { total: 3, current: 3 });
    assert_eq!(run_find(find_in_page::clear()), FindResult { total: 0, current: 0 });
    assert_eq!(run_find(find_in_page::find("tidak-ada")), FindResult { total: 0, current: 0 });
    println!("ok: find_in_page (find, step maju/mundur melingkar, clear, terisolasi)");
}

/// `StoreRef::Ephemeral`: terisolasi dari `Default`, berbagi antar tab di
/// `WebKitEngine` yang sama, terpisah antar instance `WebKitEngine`, dan
/// mendukung `clear_store` serta `forget_http3_hints`.
fn ephemeral_store(engine: &WebKitEngine, mtm: MainThreadMarker) {
    let server = LocalHttpServer::start();

    let ev_def: Rc<RefCell<Vec<PageEvent>>> = Rc::default();
    let sink_def = ev_def.clone();
    let page_def = objc2::rc::autoreleasepool(|_| {
        engine.create_page_in_store(&StoreRef::Default, Box::new(move |e| sink_def.borrow_mut().push(e)))
    });
    load_url_and_wait(&page_def, &ev_def, &server.url("/set-cookie?pair=mb_eph_def=def_http"));
    eval_pooled(
        &page_def,
        "document.cookie='mb_eph_def_js=def_js; path=/'; localStorage.setItem('mb_eph_ls','def_val'); 'ok'",
    )
    .unwrap();

    let ev_e1: Rc<RefCell<Vec<PageEvent>>> = Rc::default();
    let sink_e1 = ev_e1.clone();
    let page_e1 = objc2::rc::autoreleasepool(|_| {
        engine.create_page_in_store(&StoreRef::Ephemeral, Box::new(move |e| sink_e1.borrow_mut().push(e)))
    });
    load_url_and_wait(&page_e1, &ev_e1, &server.url("/"));
    assert!(
        !eval_pooled(&page_e1, "document.cookie").unwrap().contains("mb_eph_def"),
        "cookie Default bocor ke StoreRef::Ephemeral"
    );
    assert!(
        !eval_pooled(&page_e1, "window.__serverCookie").unwrap().contains("mb_eph_def"),
        "header Cookie Default bocor ke StoreRef::Ephemeral"
    );
    assert_eq!(
        eval_pooled(&page_e1, "String(localStorage.getItem('mb_eph_ls'))").unwrap(),
        "null",
        "localStorage Default bocor ke StoreRef::Ephemeral"
    );

    load_url_and_wait(&page_e1, &ev_e1, &server.url("/set-cookie?pair=mb_eph_priv=priv_http"));
    eval_pooled(
        &page_e1,
        "document.cookie='mb_eph_priv_js=priv_js; path=/'; localStorage.setItem('mb_eph_ls','priv_val'); 'ok'",
    )
    .unwrap();

    // Tab kedua di StoreRef::Ephemeral pada engine yang sama berbagi store non-persisten.
    let ev_e2: Rc<RefCell<Vec<PageEvent>>> = Rc::default();
    let sink_e2 = ev_e2.clone();
    let page_e2 = objc2::rc::autoreleasepool(|_| {
        engine.create_page_in_store(&StoreRef::Ephemeral, Box::new(move |e| sink_e2.borrow_mut().push(e)))
    });
    load_url_and_wait(&page_e2, &ev_e2, &server.url("/"));
    assert!(eval_pooled(&page_e2, "document.cookie").unwrap().contains("mb_eph_priv_js=priv_js"));
    assert!(eval_pooled(&page_e2, "window.__serverCookie").unwrap().contains("mb_eph_priv=priv_http"));
    assert_eq!(eval_pooled(&page_e2, "String(localStorage.getItem('mb_eph_ls'))").unwrap(), "priv_val");

    // Default tidak melihat data Ephemeral.
    load_url_and_wait(&page_def, &ev_def, &server.url("/"));
    assert!(!eval_pooled(&page_def, "document.cookie").unwrap().contains("mb_eph_priv"));
    assert!(!eval_pooled(&page_def, "window.__serverCookie").unwrap().contains("mb_eph_priv"));
    assert_eq!(eval_pooled(&page_def, "String(localStorage.getItem('mb_eph_ls'))").unwrap(), "def_val");

    // Instance WebKitEngine kedua (jendela privat terpisah) punya store ephemeral sendiri.
    let other_engine = WebKitEngine::new(mtm);
    let ev_other: Rc<RefCell<Vec<PageEvent>>> = Rc::default();
    let sink_other = ev_other.clone();
    let page_other = objc2::rc::autoreleasepool(|_| {
        other_engine.create_page_in_store(&StoreRef::Ephemeral, Box::new(move |e| sink_other.borrow_mut().push(e)))
    });
    load_url_and_wait(&page_other, &ev_other, &server.url("/"));
    assert!(!eval_pooled(&page_other, "document.cookie").unwrap().contains("mb_eph_priv"));
    assert_eq!(eval_pooled(&page_other, "String(localStorage.getItem('mb_eph_ls'))").unwrap(), "null");
    objc2::rc::autoreleasepool(|_| drop(page_other));

    objc2::rc::autoreleasepool(|_| engine.forget_http3_hints());
    clear_store_wait(engine, &StoreRef::Ephemeral);
    load_url_and_wait(&page_e2, &ev_e2, &server.url("/"));
    assert!(!eval_pooled(&page_e2, "document.cookie").unwrap().contains("mb_eph_priv"));
    assert_eq!(eval_pooled(&page_e2, "String(localStorage.getItem('mb_eph_ls'))").unwrap(), "null");
    load_url_and_wait(&page_def, &ev_def, &server.url("/"));
    assert_eq!(eval_pooled(&page_def, "String(localStorage.getItem('mb_eph_ls'))").unwrap(), "def_val");

    // Bersihkan data uji di Default.
    eval_pooled(
        &page_def,
        "document.cookie='mb_eph_def=; max-age=0; path=/';\
         document.cookie='mb_eph_def_js=; max-age=0; path=/';\
         localStorage.removeItem('mb_eph_ls'); 'ok'",
    )
    .unwrap();
    objc2::rc::autoreleasepool(|_| {
        drop(page_e1);
        drop(page_e2);
        drop(page_def);
    });
    println!("ok: StoreRef::Ephemeral terisolasi dari Default dan antar jendela privat");
}

/// Perlindungan teks belum terkirim di dalam `<iframe>`: `request_activity`
/// melaporkan `draft: true`, lalu kembali `false` setelah submit, iframe
/// dihapus, atau main frame berpindah halaman.
fn iframe_drafts(engine: &WebKitEngine) {
    let server = CustomHttpServer::start(|path| match path {
        "/" => (String::new(), "<!doctype html><title>host</title><iframe id=\"f\" src=\"/child\"></iframe>".into()),
        "/child" => (
            String::new(),
            "<!doctype html><form id=\"ifrm\" onsubmit=\"event.preventDefault()\">\
             <textarea id=\"msg\"></textarea><button type=\"submit\">Kirim</button></form>"
                .into(),
        ),
        _ => (String::new(), "<!doctype html><title>clean</title><p>bersih</p>".into()),
    });

    let events: Rc<RefCell<Vec<PageEvent>>> = Rc::default();
    let sink = events.clone();
    let page = engine.create_page(&StoreRef::Default, Box::new(move |e| sink.borrow_mut().push(e)));

    let wait_iframe = || {
        assert!(
            spin_until(Duration::from_secs(5), || {
                evaluate(&page, "String(!!(document.getElementById('f') && document.getElementById('f').contentDocument && document.getElementById('f').contentDocument.getElementById('msg')))")
                    .ok()
                    .as_deref()
                    == Some("true")
            }),
            "iframe draft tidak selesai dimuat"
        );
    };
    let type_in_iframe = |text: &str| {
        let js = format!(
            "var d=document.getElementById('f').contentDocument;\
             var el=d.getElementById('msg'); el.focus(); d.execCommand('insertText',false,{:?}); 'ok'",
            text
        );
        evaluate(&page, &js).expect("mengetik di iframe");
        spin_until(Duration::from_millis(200), || false);
    };

    load_url_and_wait(&page, &events, &server.url("/"));
    wait_iframe();
    assert_eq!(activity(&page, &events), (false, false), "iframe baru seharusnya tanpa draft");

    type_in_iframe("pesan belum terkirim");
    assert_eq!(activity(&page, &events), (false, true), "ketikan di iframe harus dilaporkan draft=true");

    evaluate(&page, "document.getElementById('f').contentDocument.getElementById('ifrm').requestSubmit();'ok'")
        .unwrap();
    spin_until(Duration::from_millis(200), || false);
    assert_eq!(activity(&page, &events), (false, false), "submit di iframe harus menghapus status draft");

    type_in_iframe("pesan kedua");
    assert_eq!(activity(&page, &events), (false, true));
    evaluate(&page, "document.getElementById('f').remove();'ok'").unwrap();
    spin_until(Duration::from_millis(200), || false);
    assert_eq!(activity(&page, &events), (false, false), "menghapus iframe harus menghapus status draft");

    load_url_and_wait(&page, &events, &server.url("/"));
    wait_iframe();
    type_in_iframe("pesan ketiga");
    assert_eq!(activity(&page, &events), (false, true));
    load_url_and_wait(&page, &events, &server.url("/clean"));
    assert_eq!(activity(&page, &events), (false, false), "navigasi main frame harus membersihkan draft iframe");
    println!("ok: iframe draft terdeteksi (draft=true) dan bersih setelah submit/hapus/navigasi");
}

/// Penangkapan dan autofill password di iframe (lintas origin & sama origin):
/// origin selalu diambil dari `WKFrameInfo.securityOrigin`, autofill hanya
/// mengisi iframe yang origin-nya cocok persis, dan origin tidak cocok ditolak.
fn iframe_passwords(engine: &WebKitEngine) {
    use browser_core::engine::Secret;

    const LOGIN_FRAME_HTML: &str = r#"<!doctype html><title>idp</title>
        <form id="f" action="javascript:void 0">
          <input id="u" name="user" autocomplete="username">
          <input id="p" type="password">
          <button id="b" type="submit">Masuk</button>
        </form>
        <script>
          window.addEventListener('message', function (e) {
            if (!e.data) return;
            if (e.data.cmd === 'submit') {
              document.getElementById('u').value = e.data.u;
              document.getElementById('p').value = e.data.p;
              document.getElementById('b').click();
            } else if (e.data.cmd === 'clear') {
              document.getElementById('u').value = '';
              document.getElementById('p').value = '';
              e.source.postMessage({ cmd: 'cleared' }, '*');
            } else if (e.data.cmd === 'read') {
              e.source.postMessage({
                cmd: 'values',
                u: document.getElementById('u').value,
                p: document.getElementById('p').value,
              }, '*');
            }
          });
          if (window.parent && window.parent !== window) {
            window.parent.postMessage({ cmd: 'ready' }, '*');
          }
        </script>"#;

    let server_idp = CustomHttpServer::start(|_| (String::new(), LOGIN_FRAME_HTML.into()));
    let idp_login_url = server_idp.url("/login").to_string();
    let idp_origin = server_idp.origin();

    let idp_url_for_host = idp_login_url.clone();
    let server_parent = CustomHttpServer::start(move |path| match path {
        "/host" => (
            String::new(),
            format!(
                r#"<!doctype html><title>host</title>
                <iframe id="idp" src="{idp_url_for_host}" width="400" height="200"></iframe>
                <script>
                  window.__ready = false;
                  window.__cleared = false;
                  window.__vals = null;
                  window.addEventListener('message', function (e) {{
                    if (e.data && e.data.cmd === 'ready') window.__ready = true;
                    if (e.data && e.data.cmd === 'cleared') window.__cleared = true;
                    if (e.data && e.data.cmd === 'values') window.__vals = e.data;
                  }});
                </script>"#
            ),
        ),
        "/same-host" => (
            String::new(),
            r#"<!doctype html><title>same</title>
            <iframe id="same" src="/login" width="400" height="200"></iframe>"#
                .into(),
        ),
        "/login" => (String::new(), LOGIN_FRAME_HTML.into()),
        _ => (String::new(), "<!doctype html><title>empty</title>".into()),
    });
    let parent_origin = server_parent.origin();
    assert_ne!(parent_origin, idp_origin);

    let events: Rc<RefCell<Vec<PageEvent>>> = Rc::default();
    let sink = events.clone();
    let page = engine.create_page(&StoreRef::Default, Box::new(move |e| sink.borrow_mut().push(e)));

    let fill = |origin: &str, user: &str, pass: &str| {
        let slot: Rc<RefCell<Option<Result<String, String>>>> = Rc::default();
        let sink = slot.clone();
        page.fill_login(origin, user, &Secret::new(pass.into()), Box::new(move |r| *sink.borrow_mut() = Some(r)));
        assert!(slot.borrow().is_none(), "fill_login tidak boleh membalas sinkron");
        assert!(spin_until(Duration::from_secs(5), || slot.borrow().is_some()), "fill_login tidak dibalas");
        let text = slot.borrow_mut().take().unwrap().expect("script pengisi berjalan");
        serde_json::from_str::<serde_json::Value>(&text).unwrap()
    };

    // 1. Iframe lintas origin: capture memakai origin iframe (bukan parent).
    load_url_and_wait(&page, &events, &server_parent.url("/host"));
    assert!(
        spin_until(Duration::from_secs(5), || evaluate(&page, "String(!!window.__ready)").ok().as_deref()
            == Some("true")),
        "iframe lintas origin tidak siap"
    );
    spin_until(Duration::from_millis(200), || false);

    events.borrow_mut().clear();
    evaluate(
        &page,
        "document.getElementById('idp').contentWindow.postMessage({cmd:'submit',u:'alice',p:'cross-secret-1'},'*');'ok'",
    )
    .unwrap();
    assert!(
        spin_until(Duration::from_secs(3), || !credentials(&events).is_empty()),
        "login dari iframe lintas origin tidak tertangkap"
    );
    assert_eq!(
        credentials(&events),
        vec![(idp_origin.clone(), "alice".into(), "cross-secret-1".into())],
        "origin harus berasal dari securityOrigin iframe lintas origin"
    );
    println!("ok: password capture di iframe lintas origin memakai securityOrigin iframe");

    // 2. Kosongkan iframe lalu pastikan autofill menolak origin parent dan origin jahat.
    evaluate(
        &page,
        "window.__cleared=false; document.getElementById('idp').contentWindow.postMessage({cmd:'clear'},'*');'ok'",
    )
    .unwrap();
    assert!(spin_until(Duration::from_secs(3), || {
        evaluate(&page, "String(!!window.__cleared)").ok().as_deref() == Some("true")
    }));

    let read_idp_values = || -> (String, String) {
        evaluate(
            &page,
            "window.__vals=null; document.getElementById('idp').contentWindow.postMessage({cmd:'read'},'*');'ok'",
        )
        .unwrap();
        assert!(spin_until(Duration::from_secs(3), || {
            evaluate(&page, "String(window.__vals !== null)").ok().as_deref() == Some("true")
        }));
        let vals = json(&page, "JSON.stringify(window.__vals)");
        (vals["u"].as_str().unwrap().to_string(), vals["p"].as_str().unwrap().to_string())
    };

    let parent_mismatch = fill(&parent_origin, "salah", "bocor-parent");
    assert!(
        parent_mismatch["error"].is_string(),
        "origin parent tidak boleh mengisi iframe lintas origin: {parent_mismatch}"
    );
    let evil_mismatch = fill("https://evil.example", "salah", "bocor-evil");
    assert!(evil_mismatch["error"].is_string(), "origin jahat tidak boleh mengisi iframe: {evil_mismatch}");
    assert_eq!(read_idp_values(), ("".into(), "".into()), "kredensial bocor ke iframe ber-origin beda");

    // 3. Autofill dengan origin yang cocok persis mengisi iframe lintas origin.
    let ok_cross = fill(&idp_origin, "bob", "cross-secret-2");
    assert_eq!(
        (ok_cross["filled_password"].clone(), ok_cross["filled_username"].clone()),
        (serde_json::json!(true), serde_json::json!(true)),
        "autofill iframe lintas origin gagal: {ok_cross}"
    );
    assert_eq!(read_idp_values(), ("bob".into(), "cross-secret-2".into()));
    println!("ok: password autofill di iframe lintas origin (cocok diisi, beda origin ditolak)");

    // 4. Iframe sama origin: autofill mengisi saat main frame tidak punya form login.
    load_url_and_wait(&page, &events, &server_parent.url("/same-host"));
    assert!(
        spin_until(Duration::from_secs(5), || {
            evaluate(&page, "String(!!(document.getElementById('same') && document.getElementById('same').contentDocument && document.getElementById('same').contentDocument.getElementById('p')))")
                .ok()
                .as_deref()
                == Some("true")
        }),
        "iframe sama origin tidak siap"
    );
    spin_until(Duration::from_millis(200), || false);
    let ok_same = fill(&parent_origin, "carol", "same-secret-3");
    assert_eq!(
        (ok_same["filled_password"].clone(), ok_same["filled_username"].clone()),
        (serde_json::json!(true), serde_json::json!(true)),
        "autofill iframe sama origin gagal: {ok_same}"
    );
    let same_vals = evaluate(
        &page,
        "var d=document.getElementById('same').contentDocument; d.getElementById('u').value+'|'+d.getElementById('p').value",
    )
    .unwrap();
    assert_eq!(same_vals, "carol|same-secret-3");
    println!("ok: password autofill di iframe sama origin");

    // 5. Iframe sandbox (origin opaque / non-http(s)) ditolak untuk capture.
    let sandbox_html = r#"<title>sandbox</title>
        <iframe sandbox="allow-scripts" srcdoc="<form id='f' action='javascript:void 0'>
          <input id='u' value='opaque'><input id='p' type='password' value='secret-opaque'>
          <button id='b' type='submit'>Go</button></form>
          <script>setTimeout(function(){ document.getElementById('b').click(); }, 100);</script>"></iframe>"#;
    events.borrow_mut().clear();
    load_and_wait(&page, &events, sandbox_html, "https://example.com/sandbox");
    spin_until(Duration::from_millis(500), || false);
    assert!(
        credentials(&events).is_empty(),
        "origin opaque/non-http(s) tidak boleh ditangkap: {:?}",
        credentials(&events)
    );
    println!("ok: password capture menolak iframe origin opaque/non-http(s)");
}

fn main() {
    let mtm = MainThreadMarker::new().expect("smoke test harus di main thread");
    let _app = NSApplication::sharedApplication(mtm);
    let engine = WebKitEngine::new(mtm);
    let url = Url::parse(PAGE).unwrap();

    let events: Rc<RefCell<Vec<PageEvent>>> = Rc::default();
    let sink = events.clone();
    let page = engine.create_page(&StoreRef::Default, Box::new(move |e| sink.borrow_mut().push(e)));

    page.load(&url);
    assert!(events.borrow().is_empty(), "event tidak boleh dikirim sinkron dari dalam load()");
    println!("ok: tidak ada event sinkron");

    let loaded = spin_until(Duration::from_secs(10), || {
        let ev = events.borrow();
        ev.contains(&PageEvent::TitleChanged("halo".into())) && ev.contains(&PageEvent::LoadFinished)
    });
    assert!(loaded, "TitleChanged(halo) dan LoadFinished tidak datang; event: {:?}", events.borrow());
    assert!(
        events.borrow().iter().any(|e| matches!(e, PageEvent::ProgressChanged(p) if *p > 0.0)),
        "ProgressChanged tidak dikirim saat halaman dimuat: {:?}",
        events.borrow()
    );
    println!("ok: TitleChanged, ProgressChanged, dan LoadFinished");

    page.request_number(JsTag::ScrollY, "1+1");
    let number = spin_until(Duration::from_secs(5), || {
        events.borrow().contains(&PageEvent::Number { tag: JsTag::ScrollY, value: Some(2.0) })
    });
    assert!(number, "request_number tidak dibalas Some(2.0)");
    println!("ok: request_number");

    page.request_activity();
    let idle = PageEvent::Activity { media: false, draft: false };
    let replied = spin_until(Duration::from_secs(5), || events.borrow().contains(&idle));
    assert!(replied, "request_activity tidak dibalas Activity tanpa media dan draft");
    println!("ok: request_activity");
    drop(page);

    for i in 0..3 {
        let done: Rc<RefCell<bool>> = Rc::default();
        let flag = done.clone();
        let p = engine.create_page(
            &StoreRef::Default,
            Box::new(move |e| {
                if e == PageEvent::LoadFinished {
                    *flag.borrow_mut() = true;
                }
            }),
        );
        p.load(&url);
        assert!(spin_until(Duration::from_secs(10), || *done.borrow()), "siklus {i}: LoadFinished tidak datang");
        drop(p);
        spin_until(Duration::from_millis(200), || false);
    }
    println!("ok: tiga siklus buat dan lepas page tanpa crash");

    // Melepas page harus membebaskan WKWebView-nya; kalau tidak, proses
    // WebContent tidak pernah dilepas dan penidur tab tidak menghemat apa pun.
    // Page B dibuat DAN dilepas di dalam callback event (seperti tab baru dari
    // link, lalu ditidurkan). Callback berjalan dari run loop tanpa pool luar,
    // jadi mesin wajib membungkus pengiriman event dengan autorelease pool;
    // kalau tidak, autorelease saat membuat WKWebView bocor dan B tidak pernah
    // dibebaskan.
    let engine = Rc::new(engine);
    let holder: Rc<RefCell<Option<engine_webkit::WebKitPage>>> = Rc::default();
    let b_loaded: Rc<RefCell<bool>> = Rc::default();
    let page_a = objc2::rc::autoreleasepool(|_| {
        let engine_in = engine.clone();
        let slot = holder.clone();
        let flag = b_loaded.clone();
        let a = engine.create_page(
            &StoreRef::Default,
            Box::new(move |e| {
                if e != PageEvent::LoadFinished || slot.borrow().is_some() {
                    return;
                }
                let flag = flag.clone();
                let slot_in = slot.clone();
                let b = engine_in.create_page(
                    &StoreRef::Default,
                    Box::new(move |e| match e {
                        PageEvent::LoadFinished => *flag.borrow_mut() = true,
                        PageEvent::Activity { .. } => drop(slot_in.borrow_mut().take()),
                        _ => {}
                    }),
                );
                b.load(&Url::parse(PAGE).unwrap());
                *slot.borrow_mut() = Some(b);
            }),
        );
        a.load(&url);
        a
    });
    assert!(spin_until(Duration::from_secs(10), || *b_loaded.borrow()), "page B tidak selesai dimuat");
    let weak = objc2::rc::autoreleasepool(|_| objc2::rc::Weak::from(&*holder.borrow().as_ref().unwrap().view()));
    objc2::rc::autoreleasepool(|_| holder.borrow().as_ref().unwrap().request_activity());
    let freed = spin_until(Duration::from_secs(5), || weak.load().is_none());
    assert!(freed, "WKWebView masih hidup setelah page dilepas (retain cycle?)");
    println!("ok: WKWebView dibebaskan setelah page dibuat dan dilepas di dalam callback");
    drop(page_a);

    youtube_ad_skip(&engine);
    page_scripts(&engine);
    human_interaction_scripts(&engine);
    favicon_candidates(&engine);
    website_data_stores(&engine);
    developer_tools(&engine);
    devtools_inspector(&engine);
    visual_tools(&engine);
    panel_bridge(mtm);
    password_scripts(&engine);
    drafts(&engine);
    same_document_navigation(&engine);
    reload_and_zoom(&engine);
    find_in_page_smoke(&engine);
    ephemeral_store(&engine, mtm);
    iframe_drafts(&engine);
    iframe_passwords(&engine);

    // Daftar aturan yang isinya berubah (mis. setelah update-filters.sh)
    // membuat daftar lama di penyimpanan WebKit usang dan dihapus. WebKit
    // memanggil completion handler penghapusan tanpa cek nil, jadi handler
    // kosong membuat proses crash.
    let base = std::env::temp_dir().join(format!("mb-smoke-blocklist-{}", std::process::id()));
    let rule = |sel: &str| {
        format!(r#"[{{"trigger":{{"url-filter":".*"}},"action":{{"type":"css-display-none","selector":"{sel}"}}}}]"#)
    };
    for (name, sel) in [("a", ".mb-smoke-a"), ("b", ".mb-smoke-b")] {
        std::fs::create_dir_all(base.join(name)).unwrap();
        std::fs::write(base.join(name).join("blocklist-0.json"), rule(sel)).unwrap();
    }
    engine.load_blocklists(&base.join("a"));
    spin_until(Duration::from_secs(3), || false);
    engine.load_blocklists(&base.join("b"));
    spin_until(Duration::from_secs(3), || false);
    // Verifikasi mode stealth YouTube: aturan content rule list (.mb-smoke-b)
    // tetap aktif di situs biasa, tetapi dilepas di youtube.com supaya
    // anti-adblock YouTube tidak terpicu.
    {
        let ev: Rc<RefCell<Vec<PageEvent>>> = Rc::default();
        let sink = ev.clone();
        let p = engine.create_page(&StoreRef::Default, Box::new(move |e| sink.borrow_mut().push(e)));
        let bait = r#"<title>bait</title><div class="mb-smoke-b">iklan</div>"#;
        load_and_wait(&p, &ev, bait, "https://example.com/");
        assert_eq!(
            evaluate(&p, "getComputedStyle(document.querySelector('.mb-smoke-b')).display").unwrap(),
            "none",
            "aturan content blocker seharusnya aktif di example.com"
        );
        load_and_wait(&p, &ev, bait, "https://www.youtube.com/watch?v=abc");
        assert_ne!(
            evaluate(&p, "getComputedStyle(document.querySelector('.mb-smoke-b')).display").unwrap(),
            "none",
            "aturan content blocker seharusnya dilepas di youtube.com (mode stealth)"
        );
        println!("ok: mode stealth YouTube melepas content rule list sambil tetap aktif di situs lain");
    }
    let _ = std::fs::remove_dir_all(&base);
    println!("ok: daftar aturan usang dihapus tanpa crash");
    println!("smoke: semua lulus");
}
