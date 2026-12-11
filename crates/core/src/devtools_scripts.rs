//! Generator script JavaScript untuk panel Developer Tools bawaan
//! (Elements, Console + REPL, Network). Semua script menghasilkan satu
//! string JSON yang dikirim langsung ke UI panel DevTools.

/// Runtime DOM inspector (`window.__mbDevDom`).
pub const DEVTOOLS_DOM_RUNTIME: &str = include_str!("devtools_dom.js");

fn js_string(s: &str) -> String {
    serde_json::to_string(s)
        .expect("string selalu bisa diserialisasi")
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029")
}

/// Pastikan runtime DOM inspector terpasang, lalu jalankan ekspresi `expr`
/// dan bungkus hasilnya sebagai JSON.
fn with_dom(expr: &str) -> String {
    format!("(function(){{if(!window.__mbDevDom){{{DEVTOOLS_DOM_RUNTIME}}}return JSON.stringify({expr});}})()")
}

/// Membaca delta log console, request network (fetch/XHR/beacon), aset statis
/// baru (`PerformanceResourceTiming`), dan elemen yang baru dipilih picker.
pub fn poll_updates(since_seq: u64, resource_offset: usize) -> String {
    format!(
        "(function(){{\
         var d=window.__mbDev;\
         var dom=window.__mbDevDom;\
         var logs=d?d.logs.filter(function(e){{return e.seq>{since_seq};}}):[];\
         var net=d?d.net.filter(function(e){{return (e.updated||e.seq)>{since_seq};}}):[];\
         var allRes=[];\
         try{{allRes=performance.getEntriesByType('resource').filter(function(r){{\
           return r.initiatorType!=='fetch'&&r.initiatorType!=='xmlhttprequest'&&r.initiatorType!=='beacon';\
         }});}}catch(e){{}}\
         var resources=[];\
         for(var i={resource_offset};i<allRes.length&&resources.length<120;i++){{\
           var r=allRes[i];\
           resources.push({{\
             id:'res-'+(i+1),type:r.initiatorType||'other',method:'GET',url:r.name,\
             start:Math.round(r.startTime),duration:Math.round(r.duration),\
             size:r.transferSize||r.encodedBodySize||undefined,\
             status:r.responseStatus||undefined,resource:true\
           }});\
         }}\
         var picked=dom?dom.takePicked():null;\
         return JSON.stringify({{\
           url:location.href,title:document.title,\
           seq:d?d.seq:0,clear_seq:d?d.clear_seq:0,\
           picker_active:dom?!!dom.pickerActive:false,\
           logs:logs,net:net,resources:resources,resource_count:allRes.length,\
           picked:picked\
         }});}})()"
    )
}

pub fn clear_console() -> String {
    "(function(){if(window.__mbDev)window.__mbDev.clearLogs();return JSON.stringify({ok:true});})()".into()
}

pub fn clear_network() -> String {
    "(function(){if(window.__mbDev)window.__mbDev.clearNet();return JSON.stringify({ok:true});})()".into()
}

pub fn dom_root() -> String {
    with_dom("window.__mbDevDom.root()")
}

pub fn dom_children(node_id: u32) -> String {
    with_dom(&format!("window.__mbDevDom.children({node_id})"))
}

pub fn dom_inspect_node(node_id: u32) -> String {
    with_dom(&format!("window.__mbDevDom.inspectNode({node_id})"))
}

pub fn dom_reveal(node_id: u32) -> String {
    with_dom(&format!("window.__mbDevDom.reveal({node_id})"))
}

pub fn dom_inspect_at(x: f64, y: f64) -> String {
    let x = if x.is_finite() { x } else { 0.0 };
    let y = if y.is_finite() { y } else { 0.0 };
    with_dom(&format!("window.__mbDevDom.inspectAt({x},{y})"))
}

pub fn dom_search(query: &str) -> String {
    with_dom(&format!("window.__mbDevDom.search({})", js_string(query)))
}

pub fn dom_highlight(node_id: Option<u32>) -> String {
    match node_id {
        Some(id) => with_dom(&format!("window.__mbDevDom.highlight({id})")),
        None => {
            "(function(){if(window.__mbDevDom)window.__mbDevDom.highlight(null);return JSON.stringify({ok:true});})()"
                .into()
        }
    }
}

pub fn dom_start_picker() -> String {
    with_dom("window.__mbDevDom.startPicker()")
}

pub fn dom_stop_picker() -> String {
    "(function(){if(window.__mbDevDom)window.__mbDevDom.stopPicker();return JSON.stringify({active:false});})()".into()
}

pub fn dom_set_style(node_id: u32, prop: &str, value: &str) -> String {
    with_dom(&format!("window.__mbDevDom.setStyle({node_id},{},{})", js_string(prop), js_string(value)))
}

pub fn dom_set_attribute(node_id: u32, name: &str, value: Option<&str>) -> String {
    let val = value.map_or_else(|| "null".into(), js_string);
    with_dom(&format!("window.__mbDevDom.setAttribute({node_id},{},{val})", js_string(name)))
}

pub fn dom_set_text(node_id: u32, text: &str) -> String {
    with_dom(&format!("window.__mbDevDom.setText({node_id},{})", js_string(text)))
}

pub fn dom_delete_node(node_id: u32) -> String {
    with_dom(&format!("window.__mbDevDom.deleteNode({node_id})"))
}

pub fn dom_outer_html(node_id: u32) -> String {
    with_dom(&format!("window.__mbDevDom.outerHtml({node_id})"))
}

pub fn dom_cleanup() -> String {
    "(function(){if(window.__mbDevDom)window.__mbDevDom.cleanup();return JSON.stringify({ok:true});})()".into()
}

/// Badan fungsi async untuk Console REPL (`Page::evaluate_async`).
/// Menyediakan `$0` (elemen terpilih di tab Elements), serta `$`/`$$` jika
/// halaman belum mendefinisikannya. Mendukung `await` dan mengembalikan nilai
/// terstruktur lewat `window.__mbDev.serialize`.
pub fn console_eval(code: &str) -> String {
    let trimmed = code.trim();
    let wrapped =
        if trimmed.starts_with('{') && trimmed.ends_with('}') { format!("({trimmed})") } else { trimmed.to_string() };
    let lit = js_string(&wrapped);
    let raw_lit = js_string(trimmed);
    format!(
        "var $0=window.__mbDevDom&&window.__mbDevDom.selected||null;\
         var __had$=Object.prototype.hasOwnProperty.call(window,'$');\
         var __had$$=Object.prototype.hasOwnProperty.call(window,'$$');\
         var __prev$=window.$,__prev$$=window.$$;\
         if(!__had$)window.$=function(s,r){{return (r||document).querySelector(s);}};\
         if(!__had$$)window.$$=function(s,r){{return Array.prototype.slice.call((r||document).querySelectorAll(s));}};\
         var __ser=window.__mbDev&&window.__mbDev.serialize?window.__mbDev.serialize:function(v){{return {{t:typeof v,v:String(v)}};}};\
         try{{\
           var __r;\
           try{{__r=await (new Function('$0','return (async function(){{return ('+{lit}+');}})()'))($0);}}\
           catch(__syntaxErr){{\
             if(__syntaxErr instanceof SyntaxError){{\
               __r=await (new Function('$0','return (async function(){{'+{raw_lit}+'\\n}})()'))($0);\
             }}else{{throw __syntaxErr;}}\
           }}\
           return JSON.stringify({{ok:true,value:__ser(__r,0)}});\
         }}catch(__err){{\
           return JSON.stringify({{ok:false,error:String(__err),stack:__err&&__err.stack?String(__err.stack):undefined}});\
         }}finally{{\
           if(!__had$)delete window.$; else window.$=__prev$;\
           if(!__had$$)delete window.$$; else window.$$=__prev$$;\
         }}"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn poll_updates_embeds_offsets() {
        let js = poll_updates(42, 7);
        assert!(js.contains("e.seq>42"));
        assert!(js.contains("var i=7;"));
    }

    #[test]
    fn dom_inspect_at_sanitizes_non_finite_coords() {
        let js = dom_inspect_at(f64::NAN, f64::INFINITY);
        assert!(js.contains("inspectAt(0,0)"));
        let js = dom_inspect_at(125.5, 88.0);
        assert!(js.contains("inspectAt(125.5,88)"));
    }

    #[test]
    fn dom_search_and_style_escape_strings_safely() {
        let s = dom_search("div[data-x=\"a\"]\u{2028}");
        assert!(s.contains(r#"search("div[data-x=\"a\"]\u2028")"#));
        let st = dom_set_style(9, "color", "red !important");
        assert!(st.contains(r#"setStyle(9,"color","red !important")"#));
    }

    #[test]
    fn console_eval_wraps_object_literal_and_binds_dollar_zero() {
        let js = console_eval("{a: 1, b: 2}");
        assert!(js.contains("var $0="));
        assert!(js.contains("({a: 1, b: 2})"));
    }
}
