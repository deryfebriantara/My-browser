//! Script halaman untuk kontrol dari Claude. Setiap script menghasilkan satu
//! string JSON, berisi data atau `{"error": "..."}`.
//!
//! Elemen yang bisa diklik atau diisi diberi nomor oleh `list_elements`
//! (atribut `data-mb-ref`); `click`, `type_text`, `hover`, `press_key`,
//! `select_option`, dan `inspect_element` memakai nomor itu.
//!
//! `run_js` dan `wait_for` adalah badan fungsi async (dijalankan lewat
//! `Page::evaluate_async`), sisanya ekspresi biasa (`Page::evaluate`).

use crate::control::{LogLevel, ScrollDirection, WaitState, YoutubeAction};

/// Pencatat console dan network untuk alat developer, dipasang di awal
/// setiap dokumen main frame.
pub const DEV_CAPTURE: &str = include_str!("dev_capture.js");

const NO_CAPTURE: &str = "JSON.stringify({error:'Pencatat developer belum ada di halaman ini \
(halaman dibuka sebelum browser diperbarui). Muat ulang halaman lalu coba lagi.'})";

/// Batas maksimum `timeout_ms` untuk `wait_for`.
pub const MAX_WAIT_MS: u64 = 30_000;

/// Batas bawaan panjang teks halaman yang dikirim ke Claude.
pub const DEFAULT_MAX_CHARS: usize = 20_000;

/// String Rust sebagai literal string JavaScript yang aman.
fn js_string(s: &str) -> String {
    // Literal JSON adalah literal JavaScript yang sah, kecuali U+2028/U+2029
    // pada mesin JavaScript lama, jadi keduanya di-escape juga.
    serde_json::to_string(s)
        .expect("string selalu bisa diserialisasi")
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029")
}

pub fn read_page(max_chars: usize) -> String {
    format!(
        "(function(){{var t=document.body?document.body.innerText:'';\
         return JSON.stringify({{title:document.title,url:location.href,length:t.length,\
         truncated:t.length>{max_chars},text:t.slice(0,{max_chars})}});}})()"
    )
}

pub const LIST_ELEMENTS: &str = r#"(function(){
  var sel='a[href],button,input:not([type=hidden]),textarea,select,summary,[role=button],[role=link],[role=tab],[role=menuitem],[role=checkbox],[contenteditable=""],[contenteditable=true]';
  document.querySelectorAll('[data-mb-ref]').forEach(function(e){e.removeAttribute('data-mb-ref');});
  var out=[],els=document.querySelectorAll(sel);
  for(var i=0;i<els.length&&out.length<300;i++){
    var e=els[i],r=e.getBoundingClientRect(),s=getComputedStyle(e);
    if(r.width===0||r.height===0||s.visibility==='hidden'||s.display==='none'||e.disabled)continue;
    var n=out.length+1;e.setAttribute('data-mb-ref',String(n));
    var label=(e.getAttribute('aria-label')||e.innerText||e.placeholder||e.title||e.getAttribute('alt')||e.name||'').trim().replace(/\s+/g,' ').slice(0,80);
    var item={element:n,tag:e.tagName.toLowerCase(),text:label};
    if(e.tagName==='INPUT')item.type=e.type;
    if(e.tagName==='INPUT'&&e.type!=='password'||e.tagName==='TEXTAREA'||e.tagName==='SELECT')item.value=String(e.value).slice(0,80);
    if(e.href)item.href=e.href;
    if(r.bottom<0||r.top>innerHeight)item.offscreen=true;
    out.push(item);
  }
  return JSON.stringify({count:out.length,elements:out});
})()"#;

fn find_element(element: u32) -> String {
    format!(
        "var e=document.querySelector('[data-mb-ref=\"{element}\"]');\
         if(!e)return JSON.stringify({{error:'Elemen {element} tidak ditemukan. Panggil list_elements lagi.'}});"
    )
}

pub fn click(element: u32) -> String {
    format!(
        "(function(){{{find}e.scrollIntoView({{block:'center'}});if(e.focus)e.focus();e.click();\
         return JSON.stringify({{clicked:{element},text:(e.innerText||e.value||e.getAttribute('aria-label')||'').trim().slice(0,80)}});}})()",
        find = find_element(element)
    )
}

pub fn hover(element: Option<u32>, selector: Option<&str>) -> String {
    let find = match (element, selector) {
        (Some(n), _) => find_element(n),
        (None, Some(sel)) => format!(
            "var q={q},e;try{{e=document.querySelector(q);}}\
             catch(x){{return JSON.stringify({{error:'Selector tidak valid: '+x.message}});}}\
             if(!e)return JSON.stringify({{error:'Elemen tidak ditemukan: '+q}});",
            q = js_string(sel)
        ),
        (None, None) => return "JSON.stringify({error:'hover butuh element atau selector.'})".into(),
    };
    format!(
        "(function(){{{find}e.scrollIntoView({{block:'center'}});\
         var r=e.getBoundingClientRect(),cx=r.left+r.width/2,cy=r.top+r.height/2;\
         var PE=window.PointerEvent||MouseEvent;\
         function fire(C,t,b){{e.dispatchEvent(new C(t,{{bubbles:b,cancelable:b,composed:true,view:window,clientX:cx,clientY:cy,pointerType:'mouse'}}));}}\
         fire(PE,'pointerover',true);fire(PE,'pointerenter',false);\
         fire(MouseEvent,'mouseover',true);fire(MouseEvent,'mouseenter',false);fire(MouseEvent,'mousemove',true);\
         return JSON.stringify({{hovered:true,tag:e.tagName.toLowerCase(),\
         text:(e.innerText||e.value||e.getAttribute('aria-label')||'').trim().slice(0,80)}});}})()"
    )
}

fn map_key(raw: &str) -> (String, String, u32, bool) {
    match raw.to_ascii_lowercase().as_str() {
        "enter" | "return" => return ("Enter".into(), "Enter".into(), 13, true),
        "escape" | "esc" => return ("Escape".into(), "Escape".into(), 27, false),
        "tab" => return ("Tab".into(), "Tab".into(), 9, false),
        "backspace" => return ("Backspace".into(), "Backspace".into(), 8, false),
        "delete" | "del" => return ("Delete".into(), "Delete".into(), 46, false),
        "space" | " " => return (" ".into(), "Space".into(), 32, true),
        "arrowup" | "up" => return ("ArrowUp".into(), "ArrowUp".into(), 38, false),
        "arrowdown" | "down" => return ("ArrowDown".into(), "ArrowDown".into(), 40, false),
        "arrowleft" | "left" => return ("ArrowLeft".into(), "ArrowLeft".into(), 37, false),
        "arrowright" | "right" => return ("ArrowRight".into(), "ArrowRight".into(), 39, false),
        "home" => return ("Home".into(), "Home".into(), 36, false),
        "end" => return ("End".into(), "End".into(), 35, false),
        "pageup" => return ("PageUp".into(), "PageUp".into(), 33, false),
        "pagedown" => return ("PageDown".into(), "PageDown".into(), 34, false),
        _ => {}
    }
    if let Some(rest) = raw.strip_prefix('F').or_else(|| raw.strip_prefix('f'))
        && let Ok(n @ 1..=12) = rest.parse::<u32>()
    {
        let name = format!("F{n}");
        return (name.clone(), name, 111 + n, false);
    }
    let mut chars = raw.chars();
    if let (Some(ch), None) = (chars.next(), chars.next()) {
        if ch.is_ascii_alphabetic() {
            let upper = ch.to_ascii_uppercase();
            return (ch.to_string(), format!("Key{upper}"), upper as u32, true);
        }
        if ch.is_ascii_digit() {
            return (ch.to_string(), format!("Digit{ch}"), ch as u32, true);
        }
        let (code, kc) = match ch {
            '-' | '_' => ("Minus", 189),
            '=' | '+' => ("Equal", 187),
            '[' | '{' => ("BracketLeft", 219),
            ']' | '}' => ("BracketRight", 221),
            '\\' | '|' => ("Backslash", 220),
            ';' | ':' => ("Semicolon", 186),
            '\'' | '"' => ("Quote", 222),
            ',' | '<' => ("Comma", 188),
            '.' | '>' => ("Period", 190),
            '/' | '?' => ("Slash", 191),
            '`' | '~' => ("Backquote", 192),
            _ => ("", ch as u32),
        };
        return (ch.to_string(), code.into(), kc, true);
    }
    (raw.to_string(), raw.to_string(), 0, false)
}

pub fn press_key(key: &str, modifiers: &[String], element: Option<u32>) -> String {
    if key.is_empty() {
        return "JSON.stringify({error:'press_key butuh key.'})".into();
    }
    let (mut meta, mut ctrl, mut alt, mut shift) = (false, false, false, false);
    for m in modifiers {
        match m.trim().to_ascii_lowercase().as_str() {
            "meta" | "cmd" | "command" | "super" => meta = true,
            "ctrl" | "control" => ctrl = true,
            "alt" | "option" | "opt" => alt = true,
            "shift" => shift = true,
            "" => {}
            other => {
                return format!(
                    "JSON.stringify({{error:{}}})",
                    js_string(&format!(
                        "Modifier tidak dikenal: {other}. Gunakan meta/cmd, ctrl/control, alt/option, atau shift."
                    ))
                );
            }
        }
    }
    let (mapped_key, code, key_code, printable_or_enter) = map_key(key);
    let is_enter = mapped_key == "Enter";
    let send_keypress = printable_or_enter && !meta && !ctrl && !alt;
    let char_code =
        if send_keypress { if is_enter { 13 } else { mapped_key.chars().next().map_or(0, |c| c as u32) } } else { 0 };
    let find = match element {
        Some(n) => format!(
            "{find}e.scrollIntoView({{block:'center'}});if(e.focus)e.focus();var target=e;",
            find = find_element(n)
        ),
        None => "var target=document.activeElement||document.body;\
                 if(!target)return JSON.stringify({error:'Tidak ada elemen aktif di halaman.'});"
            .into(),
    };
    format!(
        "(function(){{{find}\
         var init={{key:{key},code:{code},keyCode:{key_code},which:{key_code},charCode:{char_code},\
         bubbles:true,cancelable:true,composed:true,ctrlKey:{ctrl},altKey:{alt},shiftKey:{shift},metaKey:{meta}}};\
         var form=({is_enter}&&target.tagName==='INPUT'&&target.form)?target.form:null;\
         var submitted=false;\
         var onSubmit=function(){{submitted=true;}};\
         if(form)form.addEventListener('submit',onSubmit,true);\
         var kd,kpPrevented=false;\
         try{{\
         kd=new KeyboardEvent('keydown',init);target.dispatchEvent(kd);\
         if({send_keypress}&&!kd.defaultPrevented){{var kp=new KeyboardEvent('keypress',init);target.dispatchEvent(kp);kpPrevented=kp.defaultPrevented;}}\
         target.dispatchEvent(new KeyboardEvent('keyup',init));\
         }}finally{{if(form)form.removeEventListener('submit',onSubmit,true);}}\
         if(form&&!submitted&&!kd.defaultPrevented&&!kpPrevented){{\
         if(form.requestSubmit)form.requestSubmit();else form.submit();}}\
         var name=target.tagName.toLowerCase()+(target.id?'#'+target.id:'');\
         return JSON.stringify({{pressed:true,key:{key},target:name}});}})()",
        key = js_string(&mapped_key),
        code = js_string(&code),
    )
}

pub fn select_option(element: u32, value: Option<&str>, label: Option<&str>) -> String {
    let val = value.map_or("null".into(), js_string);
    let lbl = label.map_or("null".into(), js_string);
    format!(
        "(function(){{{find}var val={val},lbl={lbl};\
         e.scrollIntoView({{block:'center'}});if(e.focus)e.focus();\
         if(e.tagName==='SELECT'){{\
         if(val===null&&lbl===null)return JSON.stringify({{error:'select_option untuk <select> butuh value atau label.'}});\
         var opts=Array.prototype.slice.call(e.options),idx=-1;\
         if(val!==null){{idx=opts.findIndex(function(o){{return o.value===val;}});\
         if(idx<0){{var vl=val.trim().toLowerCase();idx=opts.findIndex(function(o){{return o.value.trim().toLowerCase()===vl;}});}}}}\
         if(idx<0&&lbl!==null){{idx=opts.findIndex(function(o){{return o.text===lbl||o.label===lbl;}});\
         if(idx<0){{var ll=lbl.trim().toLowerCase();idx=opts.findIndex(function(o){{return (o.text||'').trim().toLowerCase()===ll||(o.label||'').trim().toLowerCase()===ll;}});}}}}\
         if(idx<0)return JSON.stringify({{error:'Opsi tidak ditemukan di <select>.'}});\
         var opt=opts[idx];\
         var d=Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype,'value');\
         if(d&&d.set)d.set.call(e,opt.value);e.selectedIndex=idx;\
         e.dispatchEvent(new Event('input',{{bubbles:true}}));e.dispatchEvent(new Event('change',{{bubbles:true}}));\
         return JSON.stringify({{selected:true,value:opt.value,label:(opt.text||opt.label||'').trim()}});}}\
         if(e.tagName==='INPUT'&&(e.type==='checkbox'||e.type==='radio')){{\
         var next;\
         if(val!==null){{var v=val.trim().toLowerCase();\
         if(v==='true'||v==='1'||v==='yes'||v==='on')next=true;\
         else if(v==='false'||v==='0'||v==='no'||v==='off')next=false;\
         else return JSON.stringify({{error:'Nilai checkbox/radio harus \"true\" atau \"false\".'}});}}\
         else{{next=!e.checked;}}\
         var d=Object.getOwnPropertyDescriptor(HTMLInputElement.prototype,'checked');\
         if(d&&d.set)d.set.call(e,next);else e.checked=next;\
         e.dispatchEvent(new Event('input',{{bubbles:true}}));e.dispatchEvent(new Event('change',{{bubbles:true}}));\
         var text=(e.labels&&e.labels[0]?e.labels[0].innerText:e.getAttribute('aria-label')||e.name||'').trim();\
         return JSON.stringify({{selected:true,value:String(e.checked),label:text}});}}\
         return JSON.stringify({{error:'Elemen bukan <select>, checkbox, atau radio: '+e.tagName.toLowerCase()}});}})()",
        find = find_element(element),
    )
}

pub fn click_at(x: f64, y: f64, button: Option<&str>, double: bool) -> String {
    if !x.is_finite() || !y.is_finite() {
        return "JSON.stringify({error:'Koordinat x dan y harus angka yang valid.'})".into();
    }
    let (btn_num, buttons_mask, is_right) = match button.map(str::trim).map(str::to_ascii_lowercase).as_deref() {
        None | Some("") | Some("left") => (0u8, 1u8, false),
        Some("middle") => (1u8, 4u8, false),
        Some("right") => (2u8, 2u8, true),
        Some(other) => {
            return format!(
                "JSON.stringify({{error:{}}})",
                js_string(&format!("Button tidak valid: {other}. Gunakan left, middle, atau right."))
            );
        }
    };
    let dispatch = if is_right {
        "seq(1);fire(MouseEvent,'contextmenu',1,0);"
    } else if double {
        "seq(1);fire(MouseEvent,'click',1,0);seq(2);fire(MouseEvent,'click',2,0);fire(MouseEvent,'dblclick',2,0);"
    } else {
        "seq(1);fire(MouseEvent,'click',1,0);"
    };
    format!(
        "(function(){{var x={x},y={y},e=document.elementFromPoint(x,y);\
         if(!e)return JSON.stringify({{error:'Tidak ada elemen di koordinat ({x}, {y}).'}});\
         if(typeof e.focus==='function')e.focus();\
         var PE=window.PointerEvent||MouseEvent;\
         function fire(C,t,d,b){{e.dispatchEvent(new C(t,{{bubbles:true,cancelable:true,composed:true,view:window,clientX:x,clientY:y,button:{btn_num},buttons:b,detail:d}}));}}\
         function seq(d){{fire(PE,'pointerdown',d,{buttons_mask});fire(MouseEvent,'mousedown',d,{buttons_mask});\
         fire(PE,'pointerup',d,0);fire(MouseEvent,'mouseup',d,0);}}\
         {dispatch}\
         return JSON.stringify({{clicked_at:{{x:x,y:y}},tag:e.tagName.toLowerCase(),\
         text:(e.innerText||e.value||e.getAttribute('aria-label')||'').trim().slice(0,80)}});}})()"
    )
}

pub fn type_text(element: u32, text: &str, submit: bool) -> String {
    format!(
        "(function(){{{find}var text={text};e.scrollIntoView({{block:'center'}});e.focus();\
         if(e.isContentEditable){{document.execCommand('selectAll');document.execCommand('insertText',false,text);}}\
         else{{var proto=e.tagName==='TEXTAREA'?HTMLTextAreaElement.prototype:e.tagName==='SELECT'?HTMLSelectElement.prototype:HTMLInputElement.prototype;\
         Object.getOwnPropertyDescriptor(proto,'value').set.call(e,text);\
         e.dispatchEvent(new Event('input',{{bubbles:true}}));e.dispatchEvent(new Event('change',{{bubbles:true}}));}}\
         var submitted=false;if({submit}){{if(e.form&&e.form.requestSubmit){{e.form.requestSubmit();submitted=true;}}\
         else{{['keydown','keypress','keyup'].forEach(function(t){{e.dispatchEvent(new KeyboardEvent(t,{{key:'Enter',code:'Enter',keyCode:13,which:13,bubbles:true}}));}});submitted=true;}}}}\
         return JSON.stringify({{typed:{element},submitted:submitted}});}})()",
        find = find_element(element),
        text = js_string(text),
    )
}

pub fn scroll(direction: ScrollDirection) -> String {
    let action = match direction {
        ScrollDirection::Up => "window.scrollBy(0,-innerHeight*0.8)",
        ScrollDirection::Down => "window.scrollBy(0,innerHeight*0.8)",
        ScrollDirection::Top => "window.scrollTo(0,0)",
        ScrollDirection::Bottom => "window.scrollTo(0,document.documentElement.scrollHeight)",
    };
    format!(
        "(function(){{{action};return JSON.stringify({{scroll_y:Math.round(scrollY),\
         max_scroll_y:Math.max(0,document.documentElement.scrollHeight-innerHeight)}});}})()"
    )
}

pub fn youtube(action: YoutubeAction, value: Option<f64>) -> String {
    let value = value.filter(|v| v.is_finite());
    let command = match (action, value) {
        (YoutubeAction::Status, _) => String::new(),
        (YoutubeAction::Play, _) => "p.playVideo();".into(),
        (YoutubeAction::Pause, _) => "p.pauseVideo();".into(),
        (YoutubeAction::Seek, Some(v)) => format!("p.seekTo({v},true);"),
        (YoutubeAction::Rate, Some(v)) => format!("p.setPlaybackRate({v});"),
        (YoutubeAction::Seek | YoutubeAction::Rate, None) => {
            return "JSON.stringify({error:'Aksi ini butuh value (detik untuk seek, kecepatan untuk rate).'})".into();
        }
    };
    format!(
        "(function(){{var p=document.getElementById('movie_player');\
         if(!p||!p.getPlayerState)return JSON.stringify({{error:'Tidak ada player YouTube di tab ini.'}});\
         {command}var states={{'-1':'belum mulai','0':'selesai','1':'diputar','2':'dijeda','3':'memuat','5':'siap'}};\
         var d=p.getVideoData?p.getVideoData():{{}};\
         return JSON.stringify({{title:d.title||document.title,state:states[String(p.getPlayerState())]||String(p.getPlayerState()),\
         time:Math.round(p.getCurrentTime()),duration:Math.round(p.getDuration()),rate:p.getPlaybackRate()}});}})()"
    )
}

/// Badan fungsi async: hasil ekspresi terakhir `code`; Promise ditunggu.
/// Ditolak di halaman yang kolom password-nya terisi, supaya password yang
/// baru diketik atau diisi pengelola password tidak bisa dibaca lewat run_js.
pub fn run_js(code: &str) -> String {
    format!(
        "if(Array.prototype.some.call(document.querySelectorAll('input[type=password]'),function(e){{return e.value;}}))\
         return JSON.stringify({{error:'Halaman ini punya kolom password yang terisi, jadi run_js diblokir supaya \
         password tidak terbaca. Kosongkan kolom password atau muat ulang halaman, lalu coba lagi.'}});\
         var r;try{{r=(0,eval)({code});if(r&&typeof r.then==='function')r=await r;}}\
         catch(e){{return JSON.stringify({{error:String(e)}});}}\
         try{{return JSON.stringify({{result:r===undefined?null:r}});}}catch(e){{return JSON.stringify({{result:String(r)}});}}",
        code = js_string(code)
    )
}

pub fn console_logs(level: LogLevel, since: u64, limit: usize) -> String {
    let min = match level {
        LogLevel::All => 0,
        LogLevel::Warn => 1,
        LogLevel::Error => 2,
    };
    format!(
        "(function(){{var d=window.__mbDev;if(!d)return {NO_CAPTURE};\
         var rank={{debug:0,log:0,info:0,warn:1,error:2}};\
         var list=d.logs.filter(function(e){{return rank[e.level]>={min}&&e.seq>{since};}});\
         var total=list.length;list=list.slice(-{limit}).map(function(e){{\
         var o={{seq:e.seq,t:e.t,level:e.level,message:e.message}};\
         if(e.source)o.source=e.source;if(e.stack)o.stack=e.stack;if(e.uncaught)o.uncaught=true;return o;}});\
         return JSON.stringify({{url:location.href,total:total,returned:list.length,last_seq:d.seq,entries:list}});}})()"
    )
}

pub fn network_log(failed_only: bool, url_contains: Option<&str>, include_resources: bool, limit: usize) -> String {
    let contains = js_string(url_contains.unwrap_or(""));
    format!(
        "(function(){{var d=window.__mbDev;if(!d)return {NO_CAPTURE};\
         var list=d.net.map(function(e){{var o={{seq:e.seq,type:e.type,method:e.method,url:e.url,start:e.start}};\
         if(e.status!==undefined)o.status=e.status;if(e.duration!==undefined)o.duration=e.duration;\
         if(e.content_type)o.content_type=e.content_type;if(e.size!==undefined)o.size=e.size;\
         if(e.error)o.error=e.error;\
         if(d.local&&e.body!==undefined)o.body=e.body.length>4000?e.body.slice(0,4000)+'…':e.body;\
         return o;}});\
         if({include_resources}){{performance.getEntriesByType('resource').forEach(function(r){{\
         if(r.initiatorType==='fetch'||r.initiatorType==='xmlhttprequest')return;\
         list.push({{type:r.initiatorType,url:r.name,start:Math.round(r.startTime),duration:Math.round(r.duration),\
         size:r.transferSize||undefined,status:r.responseStatus||undefined}});}});\
         list.sort(function(a,b){{return a.start-b.start;}});}}\
         if({failed_only})list=list.filter(function(e){{return e.error||e.status>=400;}});\
         var c={contains};if(c)list=list.filter(function(e){{return e.url.indexOf(c)>=0;}});\
         var total=list.length;list=list.slice(-{limit});\
         return JSON.stringify({{url:location.href,total:total,returned:list.length,entries:list,\
         note:d.local?undefined:'Isi respons hanya dicatat untuk situs lokal (localhost, IP lokal, .test).'}});}})()"
    )
}

/// Badan fungsi async yang menunggu elemen (atau teks) muncul, terlihat,
/// atau hilang, paling lama `timeout_ms`.
pub fn wait_for(selector: Option<&str>, text: Option<&str>, state: WaitState, timeout_ms: u64) -> String {
    if selector.is_none() && text.is_none() {
        return "return JSON.stringify({error:'wait_for butuh selector atau text.'});".into();
    }
    let state = match state {
        WaitState::Visible => "visible",
        WaitState::Present => "present",
        WaitState::Hidden => "hidden",
    };
    format!(
        "var sel={sel},txt={txt},state='{state}',timeout={timeout},start=Date.now();\
         function shown(e){{var r=e.getBoundingClientRect(),s=getComputedStyle(e);\
         return r.width>0&&r.height>0&&s.visibility!=='hidden'&&s.display!=='none';}}\
         function find(){{var els=sel?Array.prototype.slice.call(document.querySelectorAll(sel)):(document.body?[document.body]:[]);\
         if(txt!==null)els=els.filter(function(e){{return (e.innerText||e.textContent||'').indexOf(txt)>=0;}});return els;}}\
         while(true){{var els;try{{els=find();}}catch(e){{return JSON.stringify({{error:'Selector tidak valid: '+e.message}});}}\
         var ok=state==='present'?els.length>0:state==='hidden'?!els.some(shown):els.some(shown);\
         if(ok)return JSON.stringify({{found:state!=='hidden',state:state,count:els.length,waited_ms:Date.now()-start}});\
         if(Date.now()-start>=timeout)return JSON.stringify({{error:'Waktu habis setelah '+timeout+' ms: kondisi '+state+' belum terpenuhi \
         (elemen cocok: '+els.length+').'}});\
         await new Promise(function(r){{setTimeout(r,100);}});}}",
        sel = selector.map_or("null".into(), js_string),
        txt = text.map_or("null".into(), js_string),
        timeout = timeout_ms.min(MAX_WAIT_MS),
    )
}

/// Properti CSS bawaan untuk `inspect_element`.
const DEFAULT_STYLES: &[&str] = &[
    "display",
    "position",
    "top",
    "left",
    "width",
    "height",
    "margin",
    "padding",
    "box-sizing",
    "color",
    "background-color",
    "font-family",
    "font-size",
    "font-weight",
    "line-height",
    "text-align",
    "border",
    "border-radius",
    "opacity",
    "visibility",
    "overflow",
    "z-index",
    "flex-direction",
    "justify-content",
    "align-items",
    "gap",
    "grid-template-columns",
];

/// Fungsi JavaScript `inspect(e)` yang menghasilkan detail satu elemen.
/// Disisipkan di akhir script; deklarasi fungsi di-hoist.
fn inspect_fn(styles: Option<&[String]>) -> String {
    let names: Vec<String> = match styles {
        Some(list) => list
            .iter()
            .filter(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'))
            .cloned()
            .collect(),
        None => DEFAULT_STYLES.iter().map(|s| s.to_string()).collect(),
    };
    let names = serde_json::to_string(&names).expect("daftar string selalu bisa diserialisasi");
    format!(
        "function inspect(e){{var r=e.getBoundingClientRect(),s=getComputedStyle(e),styles={{}};\
         {names}.forEach(function(p){{styles[p]=s.getPropertyValue(p);}});\
         function name(x){{if(!x)return null;var n=x.tagName.toLowerCase();if(x.id)n+='#'+x.id;\
         if(typeof x.className==='string'&&x.className.trim())n+='.'+x.className.trim().split(/\\s+/).join('.');return n;}}\
         var html=e.outerHTML,t=(e.innerText||'').trim();\
         return {{element:name(e),parent:name(e.parentElement),children:e.children.length,\
         text:t.length>300?t.slice(0,300)+'…':t,\
         box:{{x:Math.round(r.x),y:Math.round(r.y),width:Math.round(r.width),height:Math.round(r.height)}},\
         visible:r.width>0&&r.height>0&&s.visibility!=='hidden'&&s.display!=='none',\
         in_viewport:r.bottom>0&&r.right>0&&r.top<innerHeight&&r.left<innerWidth,\
         styles:styles,outer_html:html.length>3000?html.slice(0,3000)+'…':html}};}}"
    )
}

pub fn inspect_element(selector: Option<&str>, element: Option<u32>, styles: Option<&[String]>) -> String {
    let query = match (selector, element) {
        (Some(sel), _) => js_string(sel),
        (None, Some(n)) => js_string(&format!("[data-mb-ref=\"{n}\"]")),
        (None, None) => return "JSON.stringify({error:'inspect_element butuh selector atau element.'})".into(),
    };
    format!(
        "(function(){{var q={query},e,count;try{{e=document.querySelector(q);count=document.querySelectorAll(q).length;}}\
         catch(x){{return JSON.stringify({{error:'Selector tidak valid: '+x.message}});}}\
         if(!e)return JSON.stringify({{error:'Elemen tidak ditemukan: '+q}});\
         var o=inspect(e);o.matches=count;return JSON.stringify(o);{inspect}}})()",
        inspect = inspect_fn(styles)
    )
}

/// Mode "Pick Element for Claude" (lihat `element_picker.js`).
pub const ELEMENT_PICKER: &str = include_str!("element_picker.js");

/// Membuang tanda "Terpilih" dari mode Pick Element (tampil sebentar setelah
/// memilih) supaya tidak ikut terfoto. Overlay mode pilih yang masih aktif
/// dibiarkan.
const CLEAR_PICK_OVERLAY: &str =
    "if(!window.__mbPicker)document.querySelectorAll('[data-mb-overlay]').forEach(function(h){h.remove();});";

/// Detail elemen yang terakhir ditunjuk pengguna, plus selector unik dan
/// posisinya di dokumen (untuk dipotret).
pub fn picked_element(styles: Option<&[String]>) -> String {
    format!(
        "(function(){{{CLEAR_PICK_OVERLAY}var p=window.__mbPicked;\
         if(!p)return JSON.stringify({{error:'Belum ada elemen yang ditunjuk di tab ini. Minta pengguna memilih menu \
         Claude > Pick Element for Claude (Cmd+Shift+E) di Nesaia, lalu klik elemennya.'}});\
         var e=p.el&&p.el.isConnected?p.el:null;\
         if(!e){{try{{e=document.querySelector(p.selector);}}catch(x){{}}}}\
         if(!e)return JSON.stringify({{error:'Elemen yang ditunjuk sudah tidak ada di halaman (halaman berubah). \
         Minta pengguna menunjuk lagi.'}});\
         var o=inspect(e),r=e.getBoundingClientRect();\
         o.selector=p.selector;o.url=location.href;o.picked_seconds_ago=Math.round((Date.now()-p.at)/1000);\
         o.document_box={{x:r.left+scrollX,y:r.top+scrollY,width:r.width,height:r.height}};\
         return JSON.stringify(o);{inspect}}})()",
        inspect = inspect_fn(styles)
    )
}

/// Posisi dan ukuran elemen di dokumen (poin CSS), untuk screenshot elemen.
pub fn element_box(selector: &str) -> String {
    format!(
        "(function(){{{CLEAR_PICK_OVERLAY}var q={q},e;try{{e=document.querySelector(q);}}\
         catch(x){{return JSON.stringify({{error:'Selector tidak valid: '+x.message}});}}\
         if(!e)return JSON.stringify({{error:'Elemen tidak ditemukan: '+q}});\
         var r=e.getBoundingClientRect();\
         if(r.width===0||r.height===0)return JSON.stringify({{error:'Elemen tidak terlihat (ukurannya nol): '+q}});\
         return JSON.stringify({{x:r.left+scrollX,y:r.top+scrollY,width:r.width,height:r.height}});}})()",
        q = js_string(selector)
    )
}

/// Ukuran seluruh dokumen (poin CSS), untuk screenshot halaman penuh.
pub fn document_size() -> String {
    format!(
        "(function(){{{CLEAR_PICK_OVERLAY}var d=document.documentElement,b=document.body;\
         return JSON.stringify({{width:Math.max(d.scrollWidth,b?b.scrollWidth:0)||innerWidth,\
         height:Math.max(d.scrollHeight,b?b.scrollHeight:0)||innerHeight}});}})()"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_text_is_embedded_as_escaped_string_literal() {
        let js = type_text(2, "a\"b'c</script>\n\u{2028}", true);
        assert!(js.contains(r#"var text="a\"b'c</script>\n\u2028";"#), "{js}");
        assert!(js.contains("if(true)"));
        let js = run_js("document.title = \"x\"");
        assert!(js.contains(r#"(0,eval)("document.title = \"x\"")"#), "{js}");
        assert!(js.contains("await r"));
        assert!(
            js.starts_with("if(Array.prototype.some.call(document.querySelectorAll('input[type=password]')"),
            "pengaman password dulu"
        );
    }

    #[test]
    fn element_numbers_are_numeric_only() {
        assert!(click(7).contains(r#"querySelector('[data-mb-ref="7"]')"#), "{}", click(7));
    }

    #[test]
    fn youtube_seek_without_value_is_an_error() {
        assert!(youtube(YoutubeAction::Seek, None).contains("error"));
        assert!(youtube(YoutubeAction::Seek, Some(f64::NAN)).contains("error"));
        assert!(youtube(YoutubeAction::Seek, Some(90.0)).contains("p.seekTo(90,true);"));
    }

    #[test]
    fn network_log_redacts_non_local_bodies_for_mcp() {
        let js = network_log(false, None, false, 50);
        assert!(js.contains("if(d.local&&e.body!==undefined)"));
        assert!(!js.contains("req_headers"));
        assert!(!js.contains("res_headers"));
        assert!(!js.contains("req_body"));
    }

    #[test]
    fn developer_scripts_validate_their_inputs() {
        assert!(wait_for(None, None, WaitState::Visible, 1000).contains("butuh selector atau text"));
        assert!(wait_for(Some("#a"), None, WaitState::Visible, 999_999).contains("timeout=30000"));
        assert!(wait_for(Some("a'b"), Some("x"), WaitState::Hidden, 10).contains(r#"var sel="a'b",txt="x""#));
        assert!(inspect_element(None, None, None).contains("butuh selector atau element"));
        assert!(inspect_element(None, Some(3), None).contains(r#"var q="[data-mb-ref=\"3\"]""#));
        let js = inspect_element(Some("#x"), None, Some(&["color".into(), "x;alert(1)".into()]));
        assert!(js.contains(r#"["color"].forEach"#), "properti CSS yang aneh dibuang: {js}");
        assert!(console_logs(LogLevel::Error, 5, 20).contains(">=2&&e.seq>5"));
        assert!(network_log(true, Some("api/'x"), false, 10).contains(r#"var c="api/'x""#));
    }

    #[test]
    fn selection_scripts_share_inspect_and_escape_selectors() {
        let picked = picked_element(None);
        assert!(picked.contains("window.__mbPicked") && picked.contains("function inspect(e)"));
        assert!(picked.contains("Cmd+Shift+E"));
        for script in [picked, element_box("#a"), document_size()] {
            assert!(script.starts_with("(function(){if(!window.__mbPicker)"), "tanda Terpilih dibuang dulu: {script}");
        }
        let boxed = element_box("a'b\"c");
        assert!(boxed.contains(r#"var q="a'b\"c""#), "{boxed}");
        assert!(inspect_element(Some("#x"), None, None).contains("o.matches=count"));
    }

    #[test]
    fn read_page_limits_text_length() {
        assert!(read_page(500).contains("t.slice(0,500)"));
    }

    #[test]
    fn hover_script_targets_element_or_selector_and_dispatches_events() {
        assert!(hover(None, None).contains("butuh element atau selector"));

        let by_ref = hover(Some(4), None);
        assert!(by_ref.contains(r#"querySelector('[data-mb-ref="4"]')"#), "{by_ref}");
        for ev in ["pointerover", "pointerenter", "mouseover", "mouseenter", "mousemove"] {
            assert!(by_ref.contains(ev), "missing {ev} in {by_ref}");
        }
        assert!(by_ref.contains("scrollIntoView"));
        assert!(by_ref.contains("hovered:true"));

        let by_sel = hover(None, Some("button[data-x=\"a'b\"]"));
        assert!(by_sel.contains(r#"var q="button[data-x=\"a'b\"]""#), "{by_sel}");
        assert!(by_sel.contains("Selector tidak valid"));
    }

    #[test]
    fn press_key_script_maps_keys_modifiers_and_submit() {
        assert!(press_key("", &[], None).contains("butuh key"));
        assert!(press_key("a", &["unknown".into()], None).contains("Modifier tidak dikenal"));

        let enter = press_key("Enter", &[], Some(3));
        assert!(enter.contains(r#"querySelector('[data-mb-ref="3"]')"#), "{enter}");
        assert!(enter.contains(r#"key:"Enter",code:"Enter",keyCode:13"#), "{enter}");
        assert!(enter.contains("if(true&&!kd.defaultPrevented)"), "{enter}");
        assert!(enter.contains("addEventListener('submit',onSubmit,true)"), "{enter}");
        assert!(enter.contains("removeEventListener('submit',onSubmit,true)"), "{enter}");
        assert!(enter.contains("if(form&&!submitted&&!kd.defaultPrevented&&!kpPrevented)"), "{enter}");
        assert!(enter.contains("requestSubmit"), "{enter}");
        assert!(enter.contains("pressed:true"), "{enter}");

        let esc = press_key("Escape", &[], None);
        assert!(esc.contains("document.activeElement||document.body"), "{esc}");
        assert!(esc.contains(r#"key:"Escape",code:"Escape",keyCode:27"#), "{esc}");
        assert!(esc.contains("if(false&&!kd.defaultPrevented)"), "{esc}");

        let shortcut = press_key("k", &["cmd".into(), "shift".into()], None);
        assert!(shortcut.contains(r#"key:"k",code:"KeyK",keyCode:75"#), "{shortcut}");
        assert!(shortcut.contains("ctrlKey:false,altKey:false,shiftKey:true,metaKey:true"), "{shortcut}");
        assert!(shortcut.contains("if(false&&!kd.defaultPrevented)"), "shortcut omits keypress: {shortcut}");

        let space = press_key("Space", &["control".into(), "option".into()], None);
        assert!(space.contains(r#"key:" ",code:"Space",keyCode:32"#), "{space}");
        assert!(space.contains("ctrlKey:true,altKey:true,shiftKey:false,metaKey:false"), "{space}");

        let arrow = press_key("ArrowDown", &[], None);
        assert!(arrow.contains(r#"key:"ArrowDown",code:"ArrowDown",keyCode:40"#), "{arrow}");

        let digit = press_key("5", &[], None);
        assert!(digit.contains(r#"key:"5",code:"Digit5",keyCode:53"#), "{digit}");
    }

    #[test]
    fn select_option_script_handles_select_checkbox_and_escaping() {
        let by_val = select_option(6, Some("id\"1"), None);
        assert!(by_val.contains(r#"querySelector('[data-mb-ref="6"]')"#), "{by_val}");
        assert!(by_val.contains(r#"var val="id\"1",lbl=null;"#), "{by_val}");
        assert!(by_val.contains("HTMLSelectElement.prototype"), "{by_val}");
        assert!(by_val.contains("HTMLInputElement.prototype"), "{by_val}");
        assert!(by_val.contains("selectedIndex=idx"), "{by_val}");
        assert!(by_val.contains("selected:true"), "{by_val}");

        let toggle = select_option(2, None, None);
        assert!(toggle.contains("var val=null,lbl=null;"), "{toggle}");
        assert!(toggle.contains("next=!e.checked;"), "{toggle}");

        let by_lbl = select_option(8, None, Some("Jakarta\nSelatan"));
        assert!(by_lbl.contains(r#"var val=null,lbl="Jakarta\nSelatan";"#), "{by_lbl}");
    }

    #[test]
    fn click_at_script_validates_coords_buttons_and_double() {
        assert!(click_at(f64::NAN, 10.0, None, false).contains("error"));
        assert!(click_at(10.0, f64::INFINITY, None, false).contains("error"));
        assert!(click_at(10.0, 20.0, Some("side"), false).contains("Button tidak valid"));

        let left = click_at(12.5, 34.0, None, false);
        assert!(left.contains("document.elementFromPoint(x,y)"), "{left}");
        assert!(left.contains("button:0"), "{left}");
        for ev in ["pointerdown", "mousedown", "pointerup", "mouseup", "click"] {
            assert!(left.contains(ev), "missing {ev} in {left}");
        }
        assert!(!left.contains("dblclick"), "{left}");
        assert!(!left.contains("contextmenu"), "{left}");
        assert!(left.contains("clicked_at:{x:x,y:y}"), "{left}");

        let dbl = click_at(50.0, 60.0, Some("left"), true);
        assert!(dbl.contains("fire(MouseEvent,'dblclick',2,0)"), "{dbl}");
        assert!(dbl.contains("fire(MouseEvent,'click',2,0)"), "{dbl}");

        let mid = click_at(50.0, 60.0, Some("middle"), false);
        assert!(mid.contains("button:1"), "{mid}");

        let right = click_at(50.0, 60.0, Some("right"), false);
        assert!(right.contains("button:2"), "{right}");
        assert!(right.contains("fire(MouseEvent,'contextmenu',1,0)"), "{right}");
        assert!(!right.contains("fire(MouseEvent,'click'"), "{right}");
    }
}
