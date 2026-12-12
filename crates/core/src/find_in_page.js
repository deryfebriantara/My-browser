// Pencarian teks dalam halaman di content world terpisah (window.__mbFind).
// Menggunakan CSS Custom Highlight API bila tersedia (tanpa mutasi DOM) dengan
// fallback <mark data-mb-find> yang dibersihkan dan dinormalisasi penuh saat clear().
(() => {
  if (window.__mbFind) return;

  const SKIP_TAGS = new Set(['SCRIPT', 'STYLE', 'NOSCRIPT', 'TEXTAREA', 'INPUT', 'TEMPLATE']);
  const MAX_MATCHES = 2000;
  const STYLE_ATTR = 'data-mb-find-style';
  const MARK_ATTR = 'data-mb-find';
  const HIGHLIGHT_ALL = 'mb-find';
  const HIGHLIGHT_ACTIVE = 'mb-find-active';

  let mode = null; // 'css' | 'mark' | null
  let ranges = [];
  let marks = [];
  let current = -1;

  const ensureStyle = () => {
    if (document.querySelector(`style[${STYLE_ATTR}]`)) return;
    const style = document.createElement('style');
    style.setAttribute(STYLE_ATTR, '');
    style.textContent =
      `::highlight(${HIGHLIGHT_ALL}){background-color:rgba(255,213,0,0.45);color:inherit;}` +
      `::highlight(${HIGHLIGHT_ACTIVE}){background-color:rgba(255,150,50,0.9);color:#000;}` +
      `mark[${MARK_ATTR}]{background-color:rgba(255,213,0,0.45)!important;color:inherit!important;` +
      `padding:0!important;margin:0!important;border-radius:2px!important;}` +
      `mark[${MARK_ATTR}="active"]{background-color:rgba(255,150,50,0.9)!important;color:#000!important;}`;
    (document.head || document.documentElement).appendChild(style);
  };

  const removeStyle = () => {
    const style = document.querySelector(`style[${STYLE_ATTR}]`);
    if (style && style.parentNode) style.parentNode.removeChild(style);
  };

  const scrollRangeIntoView = (range) => {
    const el = range.startContainer.nodeType === 1
      ? range.startContainer
      : range.startContainer.parentElement;
    if (!el) return;
    let p = el.parentElement;
    while (p && p !== document.body && p !== document.documentElement) {
      const cs = getComputedStyle(p);
      if ((cs.overflowY === 'auto' || cs.overflowY === 'scroll') && p.scrollHeight > p.clientHeight) {
        const pr = p.getBoundingClientRect();
        const rr = range.getBoundingClientRect();
        if (rr.top < pr.top || rr.bottom > pr.bottom) {
          p.scrollTop += (rr.top - pr.top) - (pr.height / 2) + (rr.height / 2);
        }
      }
      p = p.parentElement;
    }
    const elRect = el.getBoundingClientRect();
    if (elRect.height <= window.innerHeight * 0.85) {
      el.scrollIntoView({ block: 'center', inline: 'nearest' });
    } else {
      const rr = range.getBoundingClientRect();
      if (rr.width > 0 || rr.height > 0) {
        window.scrollBy({ top: rr.top - window.innerHeight / 2 + rr.height / 2, behavior: 'auto' });
      } else {
        el.scrollIntoView({ block: 'center', inline: 'nearest' });
      }
    }
  };

  const applyActive = (index) => {
    if (mode === 'css') {
      const range = ranges[index];
      if (!range) return;
      try {
        CSS.highlights.set(HIGHLIGHT_ACTIVE, new Highlight(range));
      } catch (_) {}
      scrollRangeIntoView(range);
    } else if (mode === 'mark') {
      for (let i = 0; i < marks.length; i++) {
        marks[i].setAttribute(MARK_ATTR, i === index ? 'active' : '');
      }
      const mark = marks[index];
      if (mark) mark.scrollIntoView({ block: 'center', inline: 'nearest' });
    }
  };

  const clear = () => {
    try {
      if (typeof CSS !== 'undefined' && CSS.highlights) {
        CSS.highlights.delete(HIGHLIGHT_ALL);
        CSS.highlights.delete(HIGHLIGHT_ACTIVE);
      }
    } catch (_) {}

    const touchedParents = new Set();
    const existing = document.querySelectorAll(`mark[${MARK_ATTR}]`);
    for (let i = 0; i < existing.length; i++) {
      const mark = existing[i];
      const parent = mark.parentNode;
      if (!parent) continue;
      touchedParents.add(parent);
      while (mark.firstChild) {
        parent.insertBefore(mark.firstChild, mark);
      }
      parent.removeChild(mark);
    }
    for (const parent of touchedParents) {
      parent.normalize();
    }

    removeStyle();
    mode = null;
    ranges = [];
    marks = [];
    current = -1;
    return { total: 0, current: 0 };
  };

  const collectMatches = (needle) => {
    const root = document.body || document.documentElement;
    if (!root) return [];

    const visCache = new Map();
    const isVisible = (el) => {
      if (!el || el.nodeType !== 1) return false;
      const cached = visCache.get(el);
      if (cached !== undefined) return cached;
      let ok = true;
      if (SKIP_TAGS.has(el.tagName) || el.closest('[data-mb-overlay],[data-mb-dev-overlay]')) {
        ok = false;
      } else {
        const cs = getComputedStyle(el);
        if (cs.display === 'none' || cs.visibility === 'hidden' || cs.visibility === 'collapse') {
          ok = false;
        } else if (cs.display !== 'contents' && el.getClientRects().length === 0) {
          ok = false;
        }
      }
      visCache.set(el, ok);
      return ok;
    };

    const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT, {
      acceptNode(node) {
        if (!node.nodeValue || !node.nodeValue.length) return NodeFilter.FILTER_REJECT;
        return isVisible(node.parentElement) ? NodeFilter.FILTER_ACCEPT : NodeFilter.FILTER_REJECT;
      },
    });

    const grouped = [];
    let total = 0;
    const needleLen = needle.length;
    let node;
    while ((node = walker.nextNode()) && total < MAX_MATCHES) {
      const raw = node.nodeValue;
      const lower = raw.toLowerCase();
      let idx = lower.indexOf(needle, 0);
      if (idx === -1) continue;
      const offsets = [];
      while (idx !== -1 && total < MAX_MATCHES) {
        const start = Math.min(idx, raw.length);
        const end = Math.min(idx + needleLen, raw.length);
        if (end > start) {
          offsets.push([start, end]);
          total++;
        }
        idx = lower.indexOf(needle, idx + needleLen);
      }
      if (offsets.length) grouped.push([node, offsets]);
    }
    return grouped;
  };

  const highlightCss = (grouped) => {
    if (typeof CSS === 'undefined' || !CSS.highlights || typeof Highlight !== 'function') {
      return false;
    }
    try {
      const built = [];
      for (const [node, offsets] of grouped) {
        for (const [start, end] of offsets) {
          const r = document.createRange();
          r.setStart(node, start);
          r.setEnd(node, end);
          built.push(r);
        }
      }
      ensureStyle();
      CSS.highlights.set(HIGHLIGHT_ALL, new Highlight(...built));
      ranges = built;
      mode = 'css';
      return true;
    } catch (_) {
      try {
        CSS.highlights.delete(HIGHLIGHT_ALL);
        CSS.highlights.delete(HIGHLIGHT_ACTIVE);
      } catch (_) {}
      ranges = [];
      return false;
    }
  };

  const highlightMarks = (grouped) => {
    ensureStyle();
    const built = [];
    for (const [node, offsets] of grouped) {
      const parent = node.parentNode;
      if (!parent) continue;
      const raw = node.nodeValue;
      const frag = document.createDocumentFragment();
      let last = 0;
      for (const [start, end] of offsets) {
        if (start > last) frag.appendChild(document.createTextNode(raw.slice(last, start)));
        const mark = document.createElement('mark');
        mark.setAttribute(MARK_ATTR, '');
        mark.textContent = raw.slice(start, end);
        frag.appendChild(mark);
        built.push(mark);
        last = end;
      }
      if (last < raw.length) frag.appendChild(document.createTextNode(raw.slice(last)));
      parent.replaceChild(frag, node);
    }
    marks = built;
    mode = 'mark';
  };

  const count = () => (mode === 'css' ? ranges.length : mode === 'mark' ? marks.length : 0);

  const find = (query) => {
    clear();
    if (!query || typeof query !== 'string') return { total: 0, current: 0 };
    const needle = query.toLowerCase();
    const grouped = collectMatches(needle);
    if (!grouped.length) return { total: 0, current: 0 };
    if (!highlightCss(grouped)) {
      highlightMarks(grouped);
    }
    const total = count();
    if (total === 0) return { total: 0, current: 0 };
    current = 0;
    applyActive(current);
    return { total, current: 1 };
  };

  const step = (forward) => {
    const total = count();
    if (total === 0) return { total: 0, current: 0 };
    if (forward) {
      current = (current + 1) % total;
    } else {
      current = (current - 1 + total) % total;
    }
    applyActive(current);
    return { total, current: current + 1 };
  };

  Object.defineProperty(window, '__mbFind', {
    value: Object.freeze({ find, step, clear }),
  });
})();
