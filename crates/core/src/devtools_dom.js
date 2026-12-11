// Runtime DOM inspector untuk DevTools bawaan (`window.__mbDevDom`).
// Dipasang malas saat DevTools dibuka pada dokumen aktif. Tidak menyentuh
// atribut DOM halaman (memakai WeakMap & Map<id, WeakRef>).
(function () {
  if (window.__mbDevDom) return;

  var nodeToId = new WeakMap();
  var idToNode = new Map();
  var nextId = 1;
  var selected = null;
  var pickedId = null;
  var pickerActive = false;
  var overlayHost = null;
  var marginBox, padBox, contentBox, tipEl, hintEl;

  function isInternal(n) {
    return n && n.nodeType === 1 && (n.hasAttribute('data-mb-dev-overlay') || n.hasAttribute('data-mb-overlay'));
  }

  function idOf(node) {
    if (!node) return 0;
    var id = nodeToId.get(node);
    if (id) return id;
    id = nextId++;
    nodeToId.set(node, id);
    idToNode.set(id, typeof WeakRef === 'function' ? new WeakRef(node) : node);
    return id;
  }

  function nodeOf(id) {
    var ref = idToNode.get(Number(id));
    if (!ref) return null;
    var node = typeof WeakRef === 'function' && ref instanceof WeakRef ? ref.deref() : ref;
    if (!node || !node.isConnected) {
      idToNode.delete(Number(id));
      return null;
    }
    return node;
  }

  function clip(s, n) {
    s = String(s || '');
    return s.length > n ? s.slice(0, n) + '…' : s;
  }

  function visibleChildren(node) {
    var out = [];
    if (!node || !node.childNodes) return out;
    for (var i = 0; i < node.childNodes.length; i++) {
      var c = node.childNodes[i];
      if (isInternal(c)) continue;
      if (c.nodeType === 1) {
        out.push(c);
      } else if (c.nodeType === 3) {
        if ((c.nodeValue || '').trim().length > 0) out.push(c);
      } else if (c.nodeType === 8) {
        out.push(c);
      }
    }
    return out;
  }

  function serializeNode(node, depth) {
    if (!node) return null;
    var id = idOf(node);
    if (node.nodeType === 3) {
      return { id: id, kind: 'text', text: clip((node.nodeValue || '').trim(), 240) };
    }
    if (node.nodeType === 8) {
      return { id: id, kind: 'comment', text: clip(node.nodeValue || '', 240) };
    }
    if (node.nodeType !== 1) return null;
    var attrs = [];
    for (var i = 0; i < node.attributes.length && i < 32; i++) {
      var a = node.attributes[i];
      attrs.push([a.name, clip(a.value, 240)]);
    }
    var kids = visibleChildren(node);
    var inlineText = null;
    if (kids.length === 1 && kids[0].nodeType === 3 && (kids[0].nodeValue || '').trim().length <= 120) {
      inlineText = (kids[0].nodeValue || '').trim();
    }
    var obj = {
      id: id,
      kind: 'element',
      tag: node.tagName.toLowerCase(),
      attrs: attrs,
      child_count: kids.length,
    };
    if (inlineText !== null) obj.inline_text = inlineText;
    if (depth > 0 && kids.length > 0 && inlineText === null) {
      obj.children = kids.slice(0, 200).map(function (c) { return serializeNode(c, depth - 1); }).filter(Boolean);
      if (kids.length > 200) obj.truncated = true;
    }
    return obj;
  }

  function uniqueSel(sel) {
    try { return document.querySelectorAll(sel).length === 1; } catch (e) { return false; }
  }

  function selectorOf(el) {
    if (!el || el.nodeType !== 1) return '';
    if (el === document.documentElement) return 'html';
    if (el === document.body) return 'body';
    if (el.id && uniqueSel('#' + CSS.escape(el.id))) return '#' + CSS.escape(el.id);
    var parts = [];
    for (var e = el; e && e.nodeType === 1 && e !== document.documentElement; e = e.parentElement) {
      if (e !== el && e.id && uniqueSel('#' + CSS.escape(e.id))) {
        parts.unshift('#' + CSS.escape(e.id));
      } else {
        var part = e.tagName.toLowerCase();
        var classes = Array.prototype.filter.call(e.classList, function (c) { return c.length <= 40; }).slice(0, 2);
        if (classes.length) part += '.' + classes.map(CSS.escape).join('.');
        var parent = e.parentElement;
        if (parent) {
          var same = Array.prototype.filter.call(parent.children, function (c) { return c.tagName === e.tagName; });
          if (same.length > 1) part += ':nth-of-type(' + (same.indexOf(e) + 1) + ')';
        }
        parts.unshift(part);
      }
      var sel = parts.join(' > ');
      if (uniqueSel(sel)) return sel;
    }
    return parts.join(' > ');
  }

  function shortLabel(el) {
    if (!el || el.nodeType !== 1) return '#node';
    var s = el.tagName.toLowerCase();
    if (el.id) s += '#' + el.id;
    var cls = Array.prototype.slice.call(el.classList || [], 0, 2);
    if (cls.length) s += '.' + cls.join('.');
    return s;
  }

  function px(v) {
    var n = parseFloat(v);
    return isNaN(n) ? 0 : Math.round(n * 10) / 10;
  }

  function parseRuleDecls(styleDecl) {
    var props = [];
    for (var i = 0; i < styleDecl.length; i++) {
      var name = styleDecl[i];
      props.push({
        name: name,
        value: styleDecl.getPropertyValue(name),
        priority: styleDecl.getPropertyPriority(name) || '',
      });
    }
    return props;
  }

  function collectMatchedRules(el) {
    var matched = [];
    var sheets = document.styleSheets;
    for (var i = 0; i < sheets.length && matched.length < 40; i++) {
      var sheet = sheets[i];
      var rules;
      try { rules = sheet.cssRules; } catch (e) { continue; }
      if (!rules) continue;
      var source = sheet.href ? sheet.href.split('/').pop() || sheet.href : '<style>';
      walkRules(rules, el, source, matched);
    }
    return matched.reverse();
  }

  function walkRules(rules, el, source, out) {
    for (var i = 0; i < rules.length && out.length < 40; i++) {
      var rule = rules[i];
      if (rule.type === 1 && rule.selectorText) {
        try {
          if (el.matches(rule.selectorText)) {
            var props = parseRuleDecls(rule.style);
            if (props.length) {
              out.push({ selector: clip(rule.selectorText, 160), source: clip(source, 80), properties: props });
            }
          }
        } catch (e) {}
      } else if (rule.cssRules) {
        if (rule.conditionText && typeof CSS !== 'undefined' && rule.type === 4) {
          try { if (!matchMedia(rule.conditionText).matches) continue; } catch (e) {}
        }
        walkRules(rule.cssRules, el, source, out);
      }
    }
  }

  function inspectNode(id) {
    var node = nodeOf(id);
    if (!node) return { error: 'Node tidak ditemukan (DOM sudah berubah).' };
    var el = node.nodeType === 1 ? node : node.parentElement;
    if (!el) return { error: 'Elemen induk tidak tersedia.' };
    selected = el;

    var breadcrumb = [];
    for (var p = el; p && p.nodeType === 1; p = p.parentElement) {
      breadcrumb.unshift({ id: idOf(p), label: shortLabel(p) });
    }

    var cs = getComputedStyle(el);
    var rect = el.getBoundingClientRect();
    var box = {
      width: Math.round(rect.width * 10) / 10,
      height: Math.round(rect.height * 10) / 10,
      margin: { t: px(cs.marginTop), r: px(cs.marginRight), b: px(cs.marginBottom), l: px(cs.marginLeft) },
      border: { t: px(cs.borderTopWidth), r: px(cs.borderRightWidth), b: px(cs.borderBottomWidth), l: px(cs.borderLeftWidth) },
      padding: { t: px(cs.paddingTop), r: px(cs.paddingRight), b: px(cs.paddingBottom), l: px(cs.paddingLeft) },
    };

    var inlineStyles = parseRuleDecls(el.style);
    var attrs = [];
    for (var i = 0; i < el.attributes.length; i++) {
      attrs.push([el.attributes[i].name, clip(el.attributes[i].value, 500)]);
    }

    var computed = [];
    for (var j = 0; j < cs.length; j++) {
      var prop = cs[j];
      var val = cs.getPropertyValue(prop);
      if (val && val !== 'none' && val !== 'normal' && val !== 'auto' && val !== '0px' && val !== 'rgba(0, 0, 0, 0)') {
        computed.push([prop, val]);
      } else if (prop === 'display' || prop === 'position' || prop === 'width' || prop === 'height' || prop === 'color' || prop === 'background-color' || prop === 'font-size' || prop === 'font-family' || prop === 'margin' || prop === 'padding' || prop === 'z-index' || prop === 'opacity') {
        computed.push([prop, val]);
      }
    }

    return {
      id: idOf(el),
      tag: el.tagName.toLowerCase(),
      label: shortLabel(el),
      selector: selectorOf(el),
      breadcrumb: breadcrumb,
      attributes: attrs,
      inline_styles: inlineStyles,
      matched_rules: collectMatchedRules(el),
      computed_styles: computed,
      box_model: box,
    };
  }

  function revealNode(el) {
    if (!el) return { error: 'Elemen tidak ditemukan.' };
    if (el.nodeType !== 1) el = el.parentElement;
    if (!el) return { error: 'Elemen tidak ditemukan.' };
    var chain = [];
    for (var cur = el; cur && cur.nodeType === 1; cur = cur.parentElement) {
      chain.unshift(cur);
    }
    var expansions = {};
    for (var i = 0; i < chain.length - 1; i++) {
      var parent = chain[i];
      var kids = visibleChildren(parent);
      expansions[String(idOf(parent))] = kids.slice(0, 200).map(function (c) { return serializeNode(c, 0); }).filter(Boolean);
    }
    var pathIds = chain.map(idOf);
    var sid = idOf(el);
    return {
      root: serializeNode(document.documentElement, 1),
      path: pathIds,
      expansions: expansions,
      selected_id: sid,
      detail: inspectNode(sid),
    };
  }

  function ensureOverlay() {
    if (overlayHost && overlayHost.isConnected) return;
    overlayHost = document.createElement('div');
    overlayHost.setAttribute('data-mb-dev-overlay', '');
    overlayHost.style.cssText = 'position:fixed;inset:0;pointer-events:none;z-index:2147483647;';
    var shadow = overlayHost.attachShadow({ mode: 'closed' });
    shadow.innerHTML =
      '<style>' +
      '.m,.p,.c{position:fixed;display:none;box-sizing:border-box;pointer-events:none}' +
      '.m{background:rgba(246,178,107,.35)}' +
      '.p{background:rgba(147,196,125,.35)}' +
      '.c{background:rgba(111,168,220,.42);outline:1px solid rgba(59,130,246,.85)}' +
      '.tip{position:fixed;display:none;font:11.5px/1.35 ui-monospace,SFMono-Regular,Menlo,monospace;color:#f8fafc;background:#1e293b;border:1px solid rgba(255,255,255,.14);border-radius:5px;padding:3px 7px;white-space:nowrap;box-shadow:0 4px 12px rgba(0,0,0,.35)}' +
      '.tip b{color:#93c5fd;font-weight:600}.tip span{color:#94a3b8;margin-left:6px}' +
      '.hint{position:fixed;display:none;top:12px;left:50%;transform:translateX(-50%);font:12px/1.4 -apple-system,system-ui,sans-serif;color:#fff;background:rgba(15,23,42,.92);border:1px solid rgba(255,255,255,.16);border-radius:8px;padding:7px 12px;box-shadow:0 6px 20px rgba(0,0,0,.35)}' +
      '</style>' +
      '<div class="m"></div><div class="p"></div><div class="c"></div><div class="tip"></div><div class="hint">Click an element to inspect · Esc to cancel</div>';
    marginBox = shadow.querySelector('.m');
    padBox = shadow.querySelector('.p');
    contentBox = shadow.querySelector('.c');
    tipEl = shadow.querySelector('.tip');
    hintEl = shadow.querySelector('.hint');
    (document.body || document.documentElement).appendChild(overlayHost);
  }

  function showBox(el) {
    if (!el || el.nodeType !== 1 || !el.isConnected) {
      hideBox();
      return;
    }
    ensureOverlay();
    var r = el.getBoundingClientRect();
    var cs = getComputedStyle(el);
    var mt = px(cs.marginTop), mr = px(cs.marginRight), mb = px(cs.marginBottom), ml = px(cs.marginLeft);
    var bt = px(cs.borderTopWidth), br = px(cs.borderRightWidth), bb = px(cs.borderBottomWidth), bl = px(cs.borderLeftWidth);
    var pt = px(cs.paddingTop), pr = px(cs.paddingRight), pb = px(cs.paddingBottom), pl = px(cs.paddingLeft);

    marginBox.style.display = 'block';
    marginBox.style.left = (r.left - ml) + 'px';
    marginBox.style.top = (r.top - mt) + 'px';
    marginBox.style.width = Math.max(0, r.width + ml + mr) + 'px';
    marginBox.style.height = Math.max(0, r.height + mt + mb) + 'px';

    padBox.style.display = 'block';
    padBox.style.left = (r.left + bl) + 'px';
    padBox.style.top = (r.top + bt) + 'px';
    padBox.style.width = Math.max(0, r.width - bl - br) + 'px';
    padBox.style.height = Math.max(0, r.height - bt - bb) + 'px';

    contentBox.style.display = 'block';
    contentBox.style.left = (r.left + bl + pl) + 'px';
    contentBox.style.top = (r.top + bt + pt) + 'px';
    contentBox.style.width = Math.max(0, r.width - bl - br - pl - pr) + 'px';
    contentBox.style.height = Math.max(0, r.height - bt - bb - pt - pb) + 'px';

    tipEl.innerHTML = '<b>' + shortLabel(el).replace(/</g, '&lt;') + '</b><span>' + Math.round(r.width) + ' × ' + Math.round(r.height) + '</span>';
    tipEl.style.display = 'block';
    tipEl.style.left = Math.max(4, Math.min(r.left, innerWidth - 220)) + 'px';
    tipEl.style.top = (r.top > 30 ? r.top - 28 : Math.min(r.bottom + 6, innerHeight - 28)) + 'px';
  }

  function hideBox() {
    if (!overlayHost) return;
    marginBox.style.display = 'none';
    padBox.style.display = 'none';
    contentBox.style.display = 'none';
    tipEl.style.display = 'none';
  }

  var pickerCurrent = null;
  var blockedEvents = ['pointerdown', 'pointerup', 'mousedown', 'mouseup', 'dblclick', 'auxclick', 'contextmenu'];
  function blockEvent(ev) {
    ev.preventDefault();
    ev.stopPropagation();
    ev.stopImmediatePropagation();
  }
  function onPickerMove(ev) {
    var el = document.elementFromPoint(ev.clientX, ev.clientY);
    if (el && !isInternal(el) && el !== pickerCurrent) {
      pickerCurrent = el;
      showBox(el);
    }
  }
  function onPickerScroll() {
    if (pickerCurrent) showBox(pickerCurrent);
  }
  function onPickerClick(ev) {
    blockEvent(ev);
    var el = document.elementFromPoint(ev.clientX, ev.clientY) || pickerCurrent;
    stopPicker();
    if (el && !isInternal(el)) {
      pickedId = idOf(el);
      selected = el;
      showBox(el);
      setTimeout(function () { if (!pickerActive) hideBox(); }, 600);
    }
  }
  function onPickerKey(ev) {
    if (ev.key === 'Escape') {
      blockEvent(ev);
      stopPicker();
    }
  }
  function startPicker() {
    if (pickerActive) return;
    pickerActive = true;
    pickerCurrent = null;
    ensureOverlay();
    hintEl.style.display = 'block';
    addEventListener('mousemove', onPickerMove, true);
    addEventListener('click', onPickerClick, true);
    addEventListener('keydown', onPickerKey, true);
    addEventListener('scroll', onPickerScroll, true);
    blockedEvents.forEach(function (n) { addEventListener(n, blockEvent, true); });
  }
  function stopPicker() {
    if (!pickerActive) return;
    pickerActive = false;
    pickerCurrent = null;
    if (hintEl) hintEl.style.display = 'none';
    hideBox();
    removeEventListener('mousemove', onPickerMove, true);
    removeEventListener('click', onPickerClick, true);
    removeEventListener('keydown', onPickerKey, true);
    removeEventListener('scroll', onPickerScroll, true);
    blockedEvents.forEach(function (n) { removeEventListener(n, blockEvent, true); });
  }

  var api = {
    get selected() { return selected; },
    get pickerActive() { return pickerActive; },
    root: function () {
      return { root: serializeNode(document.documentElement, 2), url: location.href, title: document.title };
    },
    children: function (id) {
      var node = nodeOf(id);
      if (!node) return { id: id, children: [] };
      var kids = visibleChildren(node);
      return {
        id: id,
        children: kids.slice(0, 200).map(function (c) { return serializeNode(c, 0); }).filter(Boolean),
        truncated: kids.length > 200,
      };
    },
    inspectNode: inspectNode,
    reveal: function (id) {
      var node = nodeOf(id);
      if (!node) return { error: 'Node tidak ditemukan.' };
      if (node.scrollIntoView) { try { node.scrollIntoView({ block: 'nearest', inline: 'nearest' }); } catch (e) {} }
      return revealNode(node);
    },
    inspectAt: function (x, y) {
      var prevDisplay = overlayHost ? overlayHost.style.display : null;
      if (overlayHost) overlayHost.style.display = 'none';
      var el = document.elementFromPoint(x, y) || document.body || document.documentElement;
      if (overlayHost && prevDisplay !== null) overlayHost.style.display = prevDisplay;
      if (el && isInternal(el)) el = document.body || document.documentElement;
      return revealNode(el);
    },
    search: function (query) {
      var q = String(query || '').trim();
      if (!q) return { matches: [] };
      var seen = new Set();
      var matches = [];
      function addMatch(el) {
        if (!el || el.nodeType !== 1 || isInternal(el) || seen.has(el) || matches.length >= 50) return;
        seen.add(el);
        matches.push({ id: idOf(el), label: shortLabel(el), text: clip((el.textContent || '').trim(), 60) });
      }
      try {
        var qs = document.querySelectorAll(q);
        for (var i = 0; i < qs.length && matches.length < 50; i++) addMatch(qs[i]);
      } catch (e) {}
      if (matches.length < 50) {
        var low = q.toLowerCase();
        var all = document.getElementsByTagName('*');
        for (var j = 0; j < all.length && matches.length < 50; j++) {
          var el = all[j];
          if (isInternal(el)) continue;
          if (
            el.tagName.toLowerCase().indexOf(low) >= 0 ||
            (el.id && el.id.toLowerCase().indexOf(low) >= 0) ||
            (typeof el.className === 'string' && el.className.toLowerCase().indexOf(low) >= 0)
          ) {
            addMatch(el);
            continue;
          }
          for (var k = 0; k < el.childNodes.length; k++) {
            var ch = el.childNodes[k];
            if (ch.nodeType === 3 && (ch.nodeValue || '').toLowerCase().indexOf(low) >= 0) {
              addMatch(el);
              break;
            }
          }
        }
      }
      return { matches: matches };
    },
    highlight: function (id) {
      if (id === null || id === undefined) { hideBox(); return { ok: true }; }
      var node = nodeOf(id);
      if (node && node.nodeType === 1) showBox(node); else hideBox();
      return { ok: true };
    },
    startPicker: function () { startPicker(); return { active: true }; },
    stopPicker: function () { stopPicker(); return { active: false }; },
    takePicked: function () {
      if (!pickedId) return null;
      var id = pickedId;
      pickedId = null;
      var node = nodeOf(id);
      return node ? revealNode(node) : null;
    },
    setStyle: function (id, prop, value) {
      var node = nodeOf(id);
      if (!node || node.nodeType !== 1) return { error: 'Node tidak ditemukan.' };
      var p = String(prop || '').trim();
      var v = String(value || '').trim();
      if (!p) return { error: 'Nama properti kosong.' };
      if (!v) {
        node.style.removeProperty(p);
      } else {
        var imp = /!important\s*$/i.test(v);
        var clean = v.replace(/\s*!important\s*$/i, '').trim();
        node.style.setProperty(p, clean, imp ? 'important' : '');
      }
      return { node: serializeNode(node, 0), detail: inspectNode(id) };
    },
    setAttribute: function (id, name, value) {
      var node = nodeOf(id);
      if (!node || node.nodeType !== 1) return { error: 'Node tidak ditemukan.' };
      try {
        if (value === null || value === undefined) node.removeAttribute(name);
        else node.setAttribute(name, String(value));
      } catch (e) {
        return { error: String(e) };
      }
      return { node: serializeNode(node, 0), detail: inspectNode(id) };
    },
    setText: function (id, text) {
      var node = nodeOf(id);
      if (!node) return { error: 'Node tidak ditemukan.' };
      if (node.nodeType === 3) {
        node.nodeValue = String(text);
        return { node: serializeNode(node, 0) };
      }
      if (node.nodeType === 1) {
        node.textContent = String(text);
        return { node: serializeNode(node, 0), detail: inspectNode(id) };
      }
      return { error: 'Node tidak bisa diubah teksnya.' };
    },
    deleteNode: function (id) {
      var node = nodeOf(id);
      if (!node || node === document.documentElement || node === document.body) {
        return { error: 'Node root tidak bisa dihapus.' };
      }
      var parent = node.parentNode;
      if (selected === node) selected = parent && parent.nodeType === 1 ? parent : null;
      hideBox();
      node.remove();
      return { ok: true, parent_id: parent && parent.nodeType === 1 ? idOf(parent) : 0 };
    },
    outerHtml: function (id) {
      var node = nodeOf(id);
      if (!node || node.nodeType !== 1) return { error: 'Node tidak ditemukan.' };
      return { html: node.outerHTML, selector: selectorOf(node) };
    },
    cleanup: function () {
      stopPicker();
      hideBox();
      if (overlayHost) { overlayHost.remove(); overlayHost = null; }
      return { ok: true };
    },
  };

  Object.defineProperty(window, '__mbDevDom', { value: api, configurable: true, enumerable: false });
})();
