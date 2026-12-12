// Alat developer: mencatat console, error JavaScript, dan request fetch/XHR/beacon
// halaman untuk DevTools bawaan dan alat MCP Claude (`console_logs`, `network_log`).
//
// Dipasang di awal setiap dokumen main frame. Seluruh data hanya hidup di RAM
// selama dokumen itu hidup (tidak pernah disimpan ke disk) dan dibatasi
// jumlah serta ukurannya supaya tetap hemat memory.
(function () {
  if (window.__mbDev) return;
  var MAX_LOGS = 300, MAX_NET = 200, MAX_TEXT = 4000, MAX_STACK = 4000, MAX_BODY = 65536;
  var local = location.protocol === 'file:' ||
    /^(localhost|127(\.\d+){3}|\[::1\]|.+\.localhost|.+\.local|.+\.test|10(\.\d+){3}|192\.168(\.\d+){2}|172\.(1[6-9]|2\d|3[01])(\.\d+){2})$/.test(location.hostname);
  var dev = { logs: [], net: [], local: local, seq: 0, clear_seq: 0, net_id: 0 };

  function now() { return Math.round(performance.now()); }
  function clip(s, n) { s = String(s); return s.length > n ? s.slice(0, n) + '…' : s; }
  function text(v) {
    if (typeof v === 'string') return v;
    // Di WebKit, Error.stack tidak memuat pesannya; stack dicatat terpisah.
    if (v instanceof Error) return String(v);
    try { return JSON.stringify(v); } catch (e) { return String(v); }
  }

  function elLabel(el) {
    var s = '<' + (el.tagName || 'element').toLowerCase();
    if (el.id) s += '#' + el.id;
    if (el.classList && el.classList.length) {
      s += '.' + Array.prototype.slice.call(el.classList, 0, 3).join('.');
    }
    return s + '>';
  }

  // Serialisasi nilai JS menjadi struktur ringkas untuk tree inspector Console.
  function serialize(v, depth, seen) {
    depth = depth || 0;
    if (v === null) return { t: 'null', v: 'null' };
    if (v === undefined) return { t: 'undefined', v: 'undefined' };
    var tp = typeof v;
    if (tp === 'string') return { t: 'string', v: clip(v, MAX_TEXT) };
    if (tp === 'number') return { t: 'number', v: Object.is(v, -0) ? '-0' : String(v) };
    if (tp === 'boolean') return { t: 'boolean', v: String(v) };
    if (tp === 'bigint') return { t: 'bigint', v: String(v) + 'n' };
    if (tp === 'symbol') return { t: 'symbol', v: String(v) };
    if (tp === 'function') return { t: 'function', v: 'ƒ ' + (v.name || '(anonymous)') + '()' };
    if (v instanceof Error) {
      return { t: 'error', v: clip(String(v), MAX_TEXT), stack: v.stack ? clip(v.stack, MAX_STACK) : undefined };
    }
    if (v instanceof Date) return { t: 'date', v: isNaN(v.getTime()) ? 'Invalid Date' : v.toISOString() };
    if (v instanceof RegExp) return { t: 'regexp', v: String(v) };
    if (typeof Node !== 'undefined' && v instanceof Node) {
      if (v.nodeType === 1) return { t: 'element', v: elLabel(v) };
      if (v.nodeType === 3) return { t: 'node', v: '#text "' + clip(v.nodeValue || '', 80) + '"' };
      return { t: 'node', v: v.nodeName };
    }
    if (!seen) seen = [];
    if (seen.indexOf(v) >= 0) return { t: 'circular', v: '[Circular]' };
    if (depth >= 3) {
      if (Array.isArray(v)) return { t: 'array', preview: 'Array(' + v.length + ')', len: v.length };
      var ctor = (v.constructor && v.constructor.name) || 'Object';
      return { t: 'object', preview: ctor + ' {…}' };
    }
    seen = seen.concat([v]);
    if (Array.isArray(v)) {
      var arr = [];
      var lim = Math.min(v.length, 50);
      for (var i = 0; i < lim; i++) {
        try { arr.push(serialize(v[i], depth + 1, seen)); } catch (e) { arr.push({ t: 'error', v: '[Unreadable]' }); }
      }
      return { t: 'array', len: v.length, items: arr, truncated: v.length > lim };
    }
    var name = (v.constructor && v.constructor.name) || 'Object';
    var props = [];
    var keys;
    try { keys = Object.keys(v); } catch (e) { return { t: 'object', preview: name }; }
    var klim = Math.min(keys.length, 40);
    for (var j = 0; j < klim; j++) {
      var k = keys[j];
      try { props.push([k, serialize(v[k], depth + 1, seen)]); }
      catch (e) { props.push([k, { t: 'error', v: '[Getter error]' }]); }
    }
    return { t: 'object', name: name, props: props, total: keys.length, truncated: keys.length > klim };
  }

  dev.serialize = serialize;
  dev.clearLogs = function () { dev.logs.length = 0; dev.clear_seq = ++dev.seq; };
  dev.clearNet = function () { dev.net.length = 0; };
  Object.defineProperty(window, '__mbDev', { value: dev, enumerable: false });

  function push(list, max, item) {
    item.seq = ++dev.seq;
    item.updated = item.seq;
    list.push(item);
    if (list.length > max) list.shift();
    return item;
  }
  function touch(item) { item.updated = ++dev.seq; }
  function absolute(url) {
    try { return new URL(url, location.href).href; } catch (e) { return String(url); }
  }
  function log(level, args, extra) {
    var arr = Array.prototype.slice.call(args);
    var entry = {
      t: now(),
      ts: Date.now(),
      level: level,
      message: clip(arr.map(text).join(' '), MAX_TEXT),
      args: arr.slice(0, 12).map(function (a) { return serialize(a, 0); }),
    };
    for (var k in extra || {}) if (extra[k] !== undefined) entry[k] = extra[k];
    push(dev.logs, MAX_LOGS, entry);
  }

  ['log', 'info', 'warn', 'error', 'debug', 'dir', 'table'].forEach(function (level) {
    var original = console[level];
    if (typeof original !== 'function') return;
    var mapped = (level === 'dir' || level === 'table') ? 'log' : level;
    console[level] = function () {
      try { log(mapped, arguments); } catch (e) {}
      return original.apply(this, arguments);
    };
  });
  var origClear = console.clear;
  if (typeof origClear === 'function') {
    console.clear = function () {
      try { dev.clearLogs(); } catch (e) {}
      return origClear.apply(this, arguments);
    };
  }

  addEventListener('error', function (ev) {
    var el = ev.target;
    if (el && el !== window && (el.src || el.href)) {
      log('error', ['Gagal memuat ' + (el.tagName || '').toLowerCase() + ': ' + (el.src || el.href)]);
      return;
    }
    log('error', [ev.message || 'Error'], {
      source: ev.filename ? ev.filename + ':' + ev.lineno + ':' + ev.colno : undefined,
      stack: ev.error && ev.error.stack ? clip(ev.error.stack, MAX_STACK) : undefined,
      uncaught: true,
    });
  }, true);

  addEventListener('unhandledrejection', function (ev) {
    var r = ev.reason;
    log('error', ['Unhandled promise rejection: ' + text(r)], {
      stack: r && r.stack ? clip(r.stack, MAX_STACK) : undefined,
      uncaught: true,
    });
  });

  function isTextLike(type) {
    return !type || /json|text|xml|javascript|ecmascript|html|svg|css|x-www-form-urlencoded|graphql/.test(type);
  }

  // Respons streaming (SSE, NDJSON) bisa berjalan tanpa akhir: tidak dibaca.
  function isStreaming(type) {
    return /event-stream|ndjson|json-seq/.test(type || '');
  }

  // Membaca salinan body paling banyak `max` karakter lalu berhenti, supaya
  // respons besar tidak ditampung utuh di memory hanya untuk DevTools.
  function readClipped(res, max) {
    var body = res.body;
    if (!body || !body.getReader || typeof TextDecoder === 'undefined') {
      return res.text().then(function (b) { return { text: clip(b, max), size: b.length }; });
    }
    var reader = body.getReader(), decoder = new TextDecoder(), text = '', bytes = 0;
    function step() {
      return reader.read().then(function (r) {
        if (r.done) {
          text += decoder.decode();
          return { text: clip(text, max), size: bytes };
        }
        bytes += r.value.byteLength;
        text += decoder.decode(r.value, { stream: true });
        if (text.length > max) {
          reader.cancel().catch(function () {});
          return { text: clip(text, max), size: undefined };
        }
        return step();
      });
    }
    return step();
  }

  function extractHeaders(raw) {
    var out = {};
    if (!raw) return out;
    try {
      if (typeof Headers !== 'undefined' && raw instanceof Headers) {
        raw.forEach(function (v, k) { out[k] = clip(v, 2000); });
      } else if (Array.isArray(raw)) {
        raw.forEach(function (pair) {
          if (pair && pair.length >= 2) out[String(pair[0])] = clip(pair[1], 2000);
        });
      } else if (typeof raw === 'object') {
        Object.keys(raw).forEach(function (k) { out[k] = clip(raw[k], 2000); });
      }
    } catch (e) {}
    return out;
  }

  function extractBody(body) {
    if (body === undefined || body === null) return undefined;
    try {
      if (typeof body === 'string') return clip(body, MAX_BODY);
      if (typeof URLSearchParams !== 'undefined' && body instanceof URLSearchParams) return clip(body.toString(), MAX_BODY);
      if (typeof FormData !== 'undefined' && body instanceof FormData) {
        var pairs = [];
        body.forEach(function (v, k) {
          pairs.push(k + '=' + (typeof v === 'string' ? clip(v, 500) : '[File: ' + (v && v.name || 'blob') + ']'));
        });
        return clip(pairs.join('&'), MAX_BODY);
      }
      if (typeof Blob !== 'undefined' && body instanceof Blob) return '[Blob ' + (body.type || 'application/octet-stream') + ', ' + body.size + ' bytes]';
      if (typeof ArrayBuffer !== 'undefined' && (body instanceof ArrayBuffer || ArrayBuffer.isView(body))) {
        return '[Binary ' + body.byteLength + ' bytes]';
      }
      return clip(String(body), MAX_BODY);
    } catch (e) {
      return undefined;
    }
  }

  function parseXhrHeaders(raw) {
    var out = {};
    if (!raw) return out;
    raw.trim().split(/\r?\n/).forEach(function (line) {
      var idx = line.indexOf(':');
      if (idx > 0) {
        var k = line.slice(0, idx).trim();
        var v = line.slice(idx + 1).trim();
        out[k] = out[k] ? out[k] + ', ' + v : v;
      }
    });
    return out;
  }

  var originalFetch = window.fetch;
  if (originalFetch) {
    window.fetch = function (input, init) {
      var method = (init && init.method) || (input && input.method) || 'GET';
      var url = typeof input === 'string' ? input : (input && input.url) || String(input);
      var reqHeaders = extractHeaders((init && init.headers) || (input && input.headers));
      var reqBody = extractBody(init && init.body !== undefined ? init.body : undefined);
      var entry = push(dev.net, MAX_NET, {
        id: ++dev.net_id,
        type: 'fetch',
        method: String(method).toUpperCase(),
        url: absolute(url),
        start: now(),
        ts: Date.now(),
        req_headers: reqHeaders,
        req_body: reqBody,
      });
      return originalFetch.apply(this, arguments).then(function (res) {
        entry.status = res.status;
        entry.status_text = res.statusText || '';
        entry.duration = now() - entry.start;
        entry.res_headers = extractHeaders(res.headers);
        entry.content_type = res.headers.get('content-type') || '';
        var cl = res.headers.get('content-length');
        if (cl && !isNaN(Number(cl))) entry.size = Number(cl);
        touch(entry);
        if (isTextLike(entry.content_type) && !isStreaming(entry.content_type)) {
          readClipped(res.clone(), MAX_BODY).then(function (got) {
            if (entry.size === undefined && got.size !== undefined) entry.size = got.size;
            entry.body = got.text;
            touch(entry);
          }, function () {});
        }
        return res;
      }, function (err) {
        entry.error = String(err);
        entry.duration = now() - entry.start;
        touch(entry);
        throw err;
      });
    };
  }

  var open = XMLHttpRequest.prototype.open;
  var setHeader = XMLHttpRequest.prototype.setRequestHeader;
  var send = XMLHttpRequest.prototype.send;
  XMLHttpRequest.prototype.open = function (method, url) {
    this.__mbEntry = {
      id: ++dev.net_id,
      type: 'xhr',
      method: String(method).toUpperCase(),
      url: absolute(url),
      req_headers: {},
    };
    return open.apply(this, arguments);
  };
  XMLHttpRequest.prototype.setRequestHeader = function (name, value) {
    if (this.__mbEntry && name) {
      var prev = this.__mbEntry.req_headers[name];
      this.__mbEntry.req_headers[name] = prev ? prev + ', ' + value : String(value);
    }
    return setHeader.apply(this, arguments);
  };
  XMLHttpRequest.prototype.send = function (body) {
    var xhr = this, entry = xhr.__mbEntry;
    if (entry) {
      entry.start = now();
      entry.ts = Date.now();
      entry.req_body = extractBody(body);
      push(dev.net, MAX_NET, entry);
      xhr.addEventListener('loadend', function () {
        entry.status = xhr.status;
        entry.status_text = xhr.statusText || '';
        entry.duration = now() - entry.start;
        entry.res_headers = parseXhrHeaders(xhr.getAllResponseHeaders());
        entry.content_type = xhr.getResponseHeader('content-type') || '';
        var cl = xhr.getResponseHeader('content-length');
        if (cl && !isNaN(Number(cl))) entry.size = Number(cl);
        if (xhr.status === 0) entry.error = 'Request gagal (jaringan, CORS, atau dibatalkan)';
        if ((xhr.responseType === '' || xhr.responseType === 'text') && isTextLike(entry.content_type)) {
          try {
            var rt = xhr.responseText || '';
            if (entry.size === undefined) entry.size = rt.length;
            entry.body = clip(rt, MAX_BODY);
          } catch (e) {}
        }
        touch(entry);
      });
    }
    return send.apply(this, arguments);
  };

  if (navigator && typeof navigator.sendBeacon === 'function') {
    var origBeacon = navigator.sendBeacon.bind(navigator);
    navigator.sendBeacon = function (url, data) {
      var ok = origBeacon(url, data);
      push(dev.net, MAX_NET, {
        id: ++dev.net_id,
        type: 'beacon',
        method: 'POST',
        url: absolute(url),
        start: now(),
        ts: Date.now(),
        status: ok ? 200 : 0,
        duration: 0,
        req_headers: {},
        req_body: extractBody(data),
        error: ok ? undefined : 'sendBeacon ditolak',
      });
      return ok;
    };
  }
})();
