'use strict';
// Declarative theme engine: tokens, CSS, icons, localized strings,
// options, style layers (extend/bare/blank), control archetypes, modal views, screen templates,
// and data-bind / <template> bindings. No theme script ever runs.
(() => {
  const root = document.documentElement;
  let applied = [];
  let appliedIcons = [];
  let appliedOptVars = [];
  let appliedOptAttrs = [];
  let curTokens = {};
  let curStrings = {};
  let curTheme = null;
  let curCacheBust = '';
  let curBehavior = {
    instance_click: 'open',
    instance_dblclick: 'open',
    window_controls: 'windows',
    controls: { switch: 'toggle', seg: 'pill', group: 'default' },
    modal_views: [],
  };
  const isWin = navigator.userAgent.includes('Windows');
  const base = (id) => (isWin ? `http://theme.localhost/${id}/` : `theme://localhost/${id}/`);
  const BAD_TAGS = 'script,iframe,frame,object,embed,link,meta,base,style,form,portal,foreignObject,animate,set,math';
  const SAFE_URL = /^(?:https?:\/\/(?:art|wall|theme)\.localhost\/|(?:art|wall|theme):\/\/localhost\/|covers\/|data:image\/)/i;

  // Declarative theme localization: checks theme strings for active lang -> base lang -> en -> ru -> built-in _t.
  function t(key, fallback = '') {
    const k = String(key || '');
    const lang = (root.lang || 'ru').toLowerCase();
    const short = lang.split('-')[0];
    if (k) {
      const hit = curStrings[lang]?.[k] ?? curStrings[short]?.[k] ?? curStrings.en?.[k] ?? curStrings.ru?.[k];
      if (hit != null) return String(hit);
    }
    const fb = fallback || k;
    return typeof window._t === 'function' && fb ? window._t(fb) : fb;
  }

  function applyStrings(scope = document) {
    if (!scope) return;
    for (const n of scope.querySelectorAll('[data-t]')) {
      if (n._tFallback === undefined) n._tFallback = n.textContent;
      n.textContent = t(n.getAttribute('data-t'), n._tFallback);
    }
    for (const n of scope.querySelectorAll('[data-t-tip]')) {
      if (n._tTipFallback === undefined) n._tTipFallback = n.dataset.tip || n.getAttribute('aria-label') || '';
      const txt = t(n.getAttribute('data-t-tip'), n._tTipFallback);
      n.dataset.tip = txt;
      n.setAttribute('aria-label', txt);
    }
    for (const n of scope.querySelectorAll('[data-t-placeholder]')) {
      if (n._tPhFallback === undefined) n._tPhFallback = n.getAttribute('placeholder') || '';
      n.setAttribute('placeholder', t(n.getAttribute('data-t-placeholder'), n._tPhFallback));
    }
  }

  function applyIcons(cur, cacheBust = '') {
    for (const k of appliedIcons) root.style.removeProperty(k);
    appliedIcons = [];
    document.querySelectorAll('img.theme-ico').forEach((im) => im.remove());
    document.querySelectorAll('[data-has-theme-ico]').forEach((el) => el.removeAttribute('data-has-theme-ico'));
    const icons = cur?.icons || {};
    const iconKeys = Object.keys(icons);
    if (!iconKeys.length) {
      delete root.dataset.themeIcons;
      return;
    }
    root.dataset.themeIcons = 'on';
    const qs = cacheBust ? `?v=${encodeURIComponent(cacheBust)}` : '';
    for (const [slot, rel] of Object.entries(icons)) {
      const url = `${base(cur.id)}${rel}${qs}`;
      const prop = `--ico-${slot.replace(/\./g, '-')}`;
      root.style.setProperty(prop, `url("${url}")`);
      appliedIcons.push(prop);
      for (const host of document.querySelectorAll(`[data-id="${CSS.escape(slot)}"]`)) {
        const img = document.createElement('img');
        img.className = 'theme-ico';
        img.alt = '';
        img.setAttribute('aria-hidden', 'true');
        img.src = url;
        const svg = host.querySelector(':scope > svg.mi');
        if (svg) host.insertBefore(img, svg);
        else host.prepend(img);
        host.setAttribute('data-has-theme-ico', '1');
      }
    }
  }

  function applyOptions(opts, vals) {
    for (const k of appliedOptVars) root.style.removeProperty(k);
    for (const a of appliedOptAttrs) root.removeAttribute(a);
    appliedOptVars = [];
    appliedOptAttrs = [];
    const map = vals || {};
    for (const o of opts || []) {
      const v = o.id in map ? map[o.id] : o.default;
      if (o.css_var) {
        const cssVal = o.type === 'toggle' ? (v ? '1' : '0') : `${v}${o.unit || ''}`;
        root.style.setProperty(o.css_var, cssVal);
        appliedOptVars.push(o.css_var);
      }
      if (o.attr) {
        const attrName = `data-opt-${o.attr}`;
        const attrVal = o.type === 'toggle' ? (v ? 'on' : 'off') : String(v);
        root.setAttribute(attrName, attrVal);
        appliedOptAttrs.push(attrName);
      }
    }
  }

  // Tokens, icons, strings, options, style mode (extend/bare/blank), control archetypes, modal views & CSS.
  function apply(cur, cacheBust = '') {
    curTheme = cur || null;
    curCacheBust = cacheBust || '';
    curStrings = cur?.strings && typeof cur.strings === 'object' ? cur.strings : {};
    root.dataset.theme = cur.base === 'light' ? 'light' : 'dark';
    root.dataset.themeId = cur.id || 'default';
    const style = cur.style === 'blank' ? 'blank' : cur.style === 'bare' ? 'bare' : 'extend';
    root.dataset.themeStyle = style;
    const ctl = cur.behavior?.controls || {};
    curBehavior = {
      instance_click: cur.behavior?.instance_click === 'select' ? 'select' : 'open',
      instance_dblclick: cur.behavior?.instance_dblclick === 'launch' ? 'launch' : 'open',
      window_controls: cur.behavior?.window_controls === 'macos' ? 'macos' : 'windows',
      controls: {
        switch: ctl.switch === 'checkbox' ? 'checkbox' : 'toggle',
        seg: ['tabs', 'radio'].includes(ctl.seg) ? ctl.seg : 'pill',
        group: ['fieldset', 'card', 'flat'].includes(ctl.group) ? ctl.group : 'default',
      },
      modal_views: Array.isArray(cur.behavior?.modal_views) ? [...cur.behavior.modal_views] : [],
    };
    root.dataset.winCtl = curBehavior.window_controls;
    root.dataset.ctlSwitch = curBehavior.controls.switch;
    root.dataset.ctlSeg = curBehavior.controls.seg;
    root.dataset.ctlGroup = curBehavior.controls.group;
    document.querySelectorAll('link[data-lane-decor]').forEach((l) => { l.disabled = style === 'bare' || style === 'blank'; });
    document.querySelectorAll('link[data-lane-skin]').forEach((l) => { l.disabled = style === 'blank'; });

    for (const k of applied) root.style.removeProperty(k);
    applied = Object.keys(cur.tokens || {});
    for (const [k, v] of Object.entries(cur.tokens || {})) root.style.setProperty(k, v);
    curTokens = { ...(cur.tokens || {}) };

    applyIcons(cur, cacheBust);
    applyOptions(cur.options, cur.option_values);
    applyStrings(document);

    document.querySelectorAll('link[data-theme-css]').forEach((n) => n.remove());
    const qs = cacheBust ? `?v=${encodeURIComponent(cacheBust)}` : '';
    for (const c of cur.css || []) {
      const l = document.createElement('link');
      l.rel = 'stylesheet';
      l.href = base(cur.id) + c + qs;
      l.dataset.themeCss = '';
      document.head.append(l);
    }
    // The user's own base colors (colors.js) are laid back on top.
    document.dispatchEvent(new Event('theme:applied'));
  }

  function sanitizeSubtree(id, container) {
    container.querySelectorAll(BAD_TAGS).forEach((n) => n.remove());
    for (const n of container.querySelectorAll('*')) {
      for (const a of [...n.attributes]) {
        if (/^on/i.test(a.name) || a.name === 'style' || a.name === 'data-from-theme') n.removeAttribute(a.name);
      }
      for (const k of ['src', 'href']) {
        const v = n.getAttribute(k);
        if (v && !v.startsWith('#')) {
          if (/^[a-z][a-z0-9+.-]*:/i.test(v) || v.startsWith('/') || v.includes('..')) n.removeAttribute(k);
          else n.setAttribute(k, base(id) + v);
        }
      }
      n.setAttribute('data-from-theme', '');
      if (n.tagName === 'TEMPLATE' && n.content) sanitizeSubtree(id, n.content);
    }
  }

  // A template replaces a screen's markup. Built-in pieces are pulled in with
  // <div data-use="<data-id>"></div>, so they keep their behaviour; pieces the template
  // does not use stay in a hidden spare box. Everything the theme itself wrote is marked
  // data-from-theme, and its data-action clicks run with theme rights (bindable actions only).
  function mount(id, screen, html) {
    const sec = screen === 'shell' ? document.getElementById('app') : document.querySelector(`.view[data-id="${CSS.escape(screen)}"]`);
    if (!sec || html == null) return false;
    const doc = new DOMParser().parseFromString(`<!doctype html><body>${html}`, 'text/html');
    // The shell holds every screen inside `main`; without it the window would be empty.
    if (screen === 'shell' && !doc.body.querySelector('[data-use="main"]')) return false;
    sanitizeSubtree(id, doc.body);
    const spare = document.createElement('div');
    spare.className = 'theme-spare';
    spare.hidden = true;
    spare.append(...sec.childNodes);
    for (const ph of doc.body.querySelectorAll('[data-use]')) {
      // A piece sits in the spare box, or inside a bigger piece that was already placed (a single
      // setting taken out of `settings.main`). Never a node the theme itself wrote.
      const sel = `[data-id="${CSS.escape(ph.getAttribute('data-use'))}"]:not([data-from-theme])`;
      const orig = spare.querySelector(sel) || doc.body.querySelector(sel);
      if (orig) ph.replaceWith(orig);
      else ph.remove();
    }
    sec.append(...doc.body.childNodes, spare);
    sec.dataset.themed = id;
    applyStrings(sec);
    if (curTheme) applyIcons(curTheme, curCacheBust);
    return true;
  }

  // Safe declarative data binding for theme templates (0 JS in themes).
  function applyBindings(scope, map) {
    if (!scope || !map) return;
    for (const n of scope.querySelectorAll('[data-bind]')) {
      const key = n.getAttribute('data-bind');
      if (key in map) n.textContent = map[key] == null ? '' : String(map[key]);
    }
    for (const n of scope.querySelectorAll('[data-bind-src]')) {
      const key = n.getAttribute('data-bind-src');
      if (!(key in map)) continue;
      const u = String(map[key] || '');
      if (u && SAFE_URL.test(u)) { n.setAttribute('src', u); n.hidden = false; }
      else { n.removeAttribute('src'); n.hidden = true; }
    }
    for (const n of scope.querySelectorAll('[data-bind-bg]')) {
      const key = n.getAttribute('data-bind-bg');
      if (!(key in map)) continue;
      const u = String(map[key] || '');
      n.style.backgroundImage = u && SAFE_URL.test(u) ? `url("${u}")` : '';
    }
    for (const n of scope.querySelectorAll('[data-bind-if]')) {
      const key = n.getAttribute('data-bind-if');
      if (key in map) n.hidden = !map[key];
    }
    for (const n of scope.querySelectorAll('[data-bind-unless]')) {
      const key = n.getAttribute('data-bind-unless');
      if (key in map) n.hidden = !!map[key];
    }
  }

  function syncBind(map) {
    applyBindings(document, map);
  }

  // Clones a theme-provided <template data-tpl="<name>"> and populates item.* bindings + data-t strings.
  function renderTemplate(tplName, itemMap) {
    const tpl = document.querySelector(`template[data-tpl="${CSS.escape(tplName)}"][data-from-theme]`);
    if (!tpl || !tpl.content?.firstElementChild) return null;
    const node = tpl.content.firstElementChild.cloneNode(true);
    applyStrings(node);
    applyBindings(node, itemMap);
    if (node.hasAttribute('data-bind')) {
      const k = node.getAttribute('data-bind');
      if (k in itemMap) node.textContent = itemMap[k] == null ? '' : String(itemMap[k]);
    }
    if (node.hasAttribute('data-bind-bg')) {
      const u = String(itemMap[node.getAttribute('data-bind-bg')] || '');
      node.style.backgroundImage = u && SAFE_URL.test(u) ? `url("${u}")` : '';
    }
    return node;
  }

  window.FTheme = {
    apply,
    mount,
    base,
    t,
    applyStrings,
    syncBind,
    renderTemplate,
    tokens: () => ({ ...curTokens }),
    behavior: () => ({ ...curBehavior, controls: { ...curBehavior.controls }, modal_views: [...curBehavior.modal_views] }),
    current: () => curTheme,
  };
})();
