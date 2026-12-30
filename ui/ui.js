'use strict';
// Shared UI component helpers (segmented controls, menus, dialogs, tooltips, toasts, progress).
// No framework. Everything is driven by markup attributes, so themes can restructure screens freely.
(() => {
  const $ = (s, r = document) => r.querySelector(s);
  const $$ = (s, r = document) => [...r.querySelectorAll(s)];

  // ---------- Segmented control: sliding pill ----------
  const segRO = window.ResizeObserver ? new ResizeObserver((entries) => {
    for (const e of entries) {
      if (e.contentRect.width > 0) e.target._place?.(true);
    }
  }) : null;
  function seg(root) {
    if (root._place) { root._place(true); return; }
    let pill = $('.seg-pill', root);
    if (!pill) { pill = document.createElement('i'); pill.className = 'seg-pill'; root.prepend(pill); }
    const place = (instant) => {
      const b = $('button[aria-selected="true"]', root) || $('button', root);
      if (!b || !b.offsetWidth) return;
      if (instant) pill.style.transition = 'none';
      pill.style.width = `${b.offsetWidth}px`;
      pill.style.transform = `translateX(${b.offsetLeft}px)`;
      if (instant) requestAnimationFrame(() => { pill.style.transition = ''; });
    };
    root.addEventListener('click', (e) => {
      const b = e.target.closest('button');
      if (!b || !root.contains(b)) return;
      $$('button', root).forEach((x) => x.setAttribute('aria-selected', String(x === b)));
      place(false);
      root.dispatchEvent(new CustomEvent('seg:change', { bubbles: true, detail: b }));
    });
    root._place = place;
    segRO?.observe(root);
    place(true);
  }
  const initSegs = (r = document) => $$('.seg', r).forEach(seg);

  // ---------- Popover menus: open from their origin ----------
  let openMenu = null, openBtn = null;
  function closeMenu() { if (openMenu) { openMenu.removeAttribute('data-open'); openMenu = null; openBtn = null; } }
  function placeAt(m, btn) {
    const r = btn.getBoundingClientRect();
    const right = r.left > innerWidth / 2;
    m.style.top = `${r.bottom + 6}px`;
    m.style.left = right ? '' : `${r.left}px`;
    m.style.right = right ? `${innerWidth - r.right}px` : '';
    return r;
  }
  // A menu follows its button while the page scrolls; it closes once the button leaves the screen.
  document.addEventListener('scroll', (e) => {
    if (!openMenu || !openBtn || openMenu.contains(e.target)) return;
    const r = placeAt(openMenu, openBtn);
    if (r.bottom < 0 || r.top > innerHeight || !openBtn.isConnected) closeMenu();
  }, true);
  function toggleMenu(btn) {
    const m = document.getElementById(btn.dataset.menu);
    if (!m) return;
    if (openMenu === m) { closeMenu(); return; }
    closeMenu();
    const r = btn.getBoundingClientRect();
    const right = r.left > innerWidth / 2;
    m.style.top = `${r.bottom + 6}px`;
    m.style.left = right ? '' : `${r.left}px`;
    m.style.right = right ? `${innerWidth - r.right}px` : '';
    m.style.setProperty('--origin', right ? 'top right' : 'top left');
    // Keyboard-opened menus appear instantly (frequent action, no motion needed).
    m.toggleAttribute('data-instant', !!btn._kbd);
    m.setAttribute('data-open', '');
    openMenu = m; openBtn = btn;
  }

  // ---------- Dialogs: LIFO stack (Esc closes only the top one, focus returns to the opener) ----------
  const stack = [];
  // Dialogs closed by other code (removeAttribute) leave the stack here.
  const prune = () => { for (let i = stack.length - 1; i >= 0; i--) if (!stack[i].d.isConnected || !stack[i].d.hasAttribute('data-open')) stack.splice(i, 1); };
  const restack = () => {
    stack.forEach((x, i) => { x.d.style.zIndex = i ? String(45 + i * 2) : ''; });
    const s = $('#scrim');
    if (!s) return;
    s.toggleAttribute('data-open', stack.length > 0);
    s.style.zIndex = stack.length > 1 ? String(44 + (stack.length - 1) * 2) : '';
  };
  function openDlg(id) {
    const d = document.getElementById(id);
    if (!d) return;
    closeMenu();
    prune();
    const at = stack.findIndex((x) => x.d === d);
    const back = at !== -1 ? stack.splice(at, 1)[0].back : document.activeElement;
    stack.push({ d, back });
    d.setAttribute('data-open', '');
    if (!d.hasAttribute('role')) d.setAttribute('role', 'dialog');
    d.setAttribute('aria-modal', 'true');
    restack();
    setTimeout(() => { if (stack.at(-1)?.d === d && !d.contains(document.activeElement)) $('input:not([type=checkbox]):not([type=hidden]), select, textarea', d)?.focus(); }, 30);
    d.dispatchEvent(new CustomEvent('dialog:open', { bubbles: true }));
  }
  /** Closes the given dialog (id or element), or the top-most one. */
  function closeDlg(which) {
    prune();
    const d = typeof which === 'string' ? document.getElementById(which) : which instanceof Element ? which : stack.at(-1)?.d;
    const at = d ? stack.findIndex((x) => x.d === d) : -1;
    if (at === -1) { if (d?.hasAttribute('data-open')) { d.removeAttribute('data-open'); d.dispatchEvent(new CustomEvent('dialog:close', { bubbles: true })); } restack(); return; }
    const [{ back }] = stack.splice(at, 1);
    d.removeAttribute('data-open');
    d.style.zIndex = '';
    restack();
    d.dispatchEvent(new CustomEvent('dialog:close', { bubbles: true }));
    if (at === stack.length && back?.isConnected && typeof back.focus === 'function') { try { back.focus({ preventScroll: true }); } catch { /* detached */ } }
  }
  const topDlg = () => { prune(); return stack.at(-1)?.d || null; };
  const FOCUSABLE = 'a[href], button:not([disabled]), input:not([disabled]):not([type=hidden]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])';
  document.addEventListener('keydown', (e) => {
    if (e.key !== 'Tab') return;
    const d = topDlg();
    if (!d) return;
    const f = $$(FOCUSABLE, d).filter((n) => n.offsetParent !== null || n === document.activeElement);
    if (!f.length) { e.preventDefault(); return; }
    const first = f[0], last = f[f.length - 1], a = document.activeElement;
    if (!d.contains(a)) { e.preventDefault(); first.focus(); }
    else if (e.shiftKey && a === first) { e.preventDefault(); last.focus(); }
    else if (!e.shiftKey && a === last) { e.preventDefault(); first.focus(); }
  });

  /** Stale-response guard: `const g = gate(); const t = g(); await x; if (!g.ok(t)) return;` */
  function gate() { let n = 0; const g = () => ++n; g.ok = (t) => t === n; return g; }

  // ---------- Tooltip: delayed in, travels between targets, instant out ----------
  let tipTimer = 0, tipShown = false;
  function showTip(t) {
    const tip = $('#tip');
    if (!tip) return;
    tip.textContent = t.dataset.tip;
    if (t.dataset.kbd) { const k = document.createElement('kbd'); k.textContent = t.dataset.kbd; tip.append(k); }
    const r = t.getBoundingClientRect();
    const w = tip.offsetWidth;
    tip.style.left = `${Math.max(8, Math.min(innerWidth - w - 8, r.left + r.width / 2 - w / 2))}px`;
    tip.style.top = `${r.bottom + 8}px`;
    tip.setAttribute('data-open', '');
    tipShown = true;
  }
  function hideTip() { clearTimeout(tipTimer); $('#tip')?.removeAttribute('data-open'); }
  document.addEventListener('pointerover', (e) => {
    let t = e.target.closest('[data-tip]');
    if (t && t.classList.contains('hcard') && document.documentElement.dataset.peek !== 'off') t = null;
    clearTimeout(tipTimer);
    if (!t) { hideTip(); setTimeout(() => { if (!$('#tip[data-open]')) tipShown = false; }, 300); return; }
    tipTimer = setTimeout(() => showTip(t), tipShown ? 0 : 500);
  });
  document.addEventListener('pointerdown', hideTip);

  // ---------- Toasts ----------
  function toast(text, { error = false, ms = 3200, action = null } = {}) {
    const box = $('#toasts');
    if (!box) return;
    const t = document.createElement('div');
    t.className = `toast${error ? ' is-error' : ''}`;
    t.setAttribute('role', error ? 'alert' : 'status');
    const dot = document.createElement('span'); dot.className = 'dot';
    const msg = document.createElement('span'); msg.textContent = _tr(String(text));
    t.append(dot, msg);
    const leave = () => { if (t.classList.contains('is-leaving')) return; t.classList.add('is-leaving'); t.addEventListener('animationend', () => t.remove(), { once: true }); };
    if (action) {
      const b = document.createElement('button');
      b.type = 'button'; b.className = 'toast-act'; b.textContent = action.label;
      b.addEventListener('click', () => { leave(); action.run(); });
      t.append(b); t.classList.add('has-act');
    }
    box.append(t);
    setTimeout(leave, action ? Math.max(ms, 6000) : ms);
  }

  // ---------- Progress ----------
  function progress(el, value) {
    if (value == null) { el.setAttribute('data-indeterminate', ''); return; }
    el.removeAttribute('data-indeterminate');
    el.style.setProperty('--p', Math.max(0, Math.min(1, value)));
  }

  // ---------- Text swap: blur + scale ----------
  function swapText(el, text) {
    if (el.textContent === text) return;
    el.classList.add('swap', 'is-out');
    setTimeout(() => { el.textContent = text; el.classList.remove('is-out'); }, 120);
  }

  // ---------- Global wiring ----------
  document.addEventListener('keydown', (e) => { if (e.key === 'Enter' || e.key === ' ') e.target._kbd = true; });
  document.addEventListener('click', (e) => {
    const m = e.target.closest('[data-menu]');
    if (m) { toggleMenu(m); m._kbd = false; return; }
    const o = e.target.closest('[data-open]:not(.pop):not(.dialog):not(.scrim)');
    if (o && o.dataset.open) { openDlg(o.dataset.open); return; }
    if (e.target.closest('[data-close]') || e.target.id === 'scrim') { closeDlg(); return; }
    if (openMenu && !openMenu.contains(e.target)) closeMenu();
    else if (openMenu && e.target.closest('.menu-item')) closeMenu();
  });
  document.addEventListener('keydown', (e) => {
    if (e.key !== 'Escape') return;
    hideTip();
    if (openMenu) { closeMenu(); return; }
    closeDlg();
  });
  addEventListener('resize', () => { closeMenu(); $$('.seg').forEach((s) => s._place && s._place(true)); });
  if (window.ResizeObserver) {
    let t = 0;
    new ResizeObserver(() => { cancelAnimationFrame(t); t = requestAnimationFrame(() => $$('.seg').forEach((s) => s._place && s._place(true))); }).observe(document.documentElement);
  }
  // Windows sometimes restores a minimised window without a resize event.
  document.addEventListener('visibilitychange', () => { if (!document.hidden) dispatchEvent(new Event('resize')); });

  // Dev check: every visible region needs a data-id, every interactive element a data-action or handler id.
  function devCheck() {
    const missing = $$('section, aside, main, header, nav, .card, .dialog, .pop').filter((n) => !n.closest('[data-id]'));
    if (missing.length) console.warn('[lane] regions without data-id:', missing);
    return missing.length;
  }

  /** Opens a menu at the pointer (custom context menu), kept inside the window. */
  function openMenuAt(m, x, y) {
    closeMenu();
    m.style.right = '';
    m.style.left = `${x}px`; m.style.top = `${y}px`;
    m.style.setProperty('--origin', 'top left');
    m.setAttribute('data-instant', '');
    m.setAttribute('data-open', '');
    openMenu = m;
    const r = m.getBoundingClientRect();
    if (r.right > innerWidth - 8) m.style.left = `${Math.max(8, x - r.width)}px`;
    if (r.bottom > innerHeight - 8) m.style.top = `${Math.max(8, y - r.height)}px`;
  }
  // No browser context menu (Печать, Проверить…): this is an app, not a page.
  // Text fields keep the native one for copy/paste; elements with
  // `data-ctx="<menu id>"` get our own menu.
  document.addEventListener('contextmenu', (e) => {
    if (e.target.closest('input, textarea, [contenteditable]')) return;
    e.preventDefault();
    const host = e.target.closest('[data-ctx]');
    const m = host && document.getElementById(host.dataset.ctx);
    if (!m) { closeMenu(); return; }
    m._host = host;
    m.dispatchEvent(new CustomEvent('ctx-open', { detail: host }));
    openMenuAt(m, e.clientX, e.clientY);
  });
  // Release builds: no reload / print / devtools shortcuts.
  document.addEventListener('keydown', (e) => {
    if (location.search.includes('dev')) return;
    const k = e.key.toLowerCase();
    if (k === 'f5' || k === 'f12' || ((e.ctrlKey || e.metaKey) && (k === 'r' || k === 'p' || (e.shiftKey && (k === 'i' || k === 'j'))))) e.preventDefault();
  });
  // ---------- Lazy scripts: rarely used parts load the first time they are needed ----------
  const lazyP = new Map();
  const script = (src) => {
    if (!lazyP.has(src)) lazyP.set(src, new Promise((ok, no) => {
      const s = document.createElement('script');
      s.src = src; s.onload = ok;
      s.onerror = () => { lazyP.delete(src); s.remove(); no(new Error(_t("Не удалось загрузить {0}", [src]))); };
      document.head.append(s);
    }));
    return lazyP.get(src);
  };
  async function lazy(...srcs) { for (const s of srcs) await script(s); }

  // ---------- Action IPC with startup snapshot deduplication ----------
  // Collapses parallel boot reads (app.info, settings.get, themes.current) into one IPC round-trip
  // each; any settings/theme write evicts the snapshot immediately, and non-static keys expire after boot.
  const bootCache = new Map();
  const BOOT_READ = new Set(['app.info', 'settings.get', 'themes.current']);
  const BOOT_EVICT = new Set(['settings.set', 'themes.set', 'themes.install', 'themes.delete', 'themes.trust', 'safe.reset', 'app.move_root', 'instances.move_root']);
  const clone = (v) => {
    if (v == null || typeof v !== 'object') return v;
    if (typeof structuredClone === 'function') return structuredClone(v);
    return JSON.parse(JSON.stringify(v));
  };
  function call(name, args = null) {
    const inv = window.__TAURI__?.core?.invoke;
    if (!inv) return Promise.reject(new Error('tauri unavailable'));
    if (BOOT_EVICT.has(name)) {
      // app.info carries derived flags (curseforge_available, data dir), so it goes too;
      // evict again once the write lands so a read racing the write cannot re-cache stale data.
      bootCache.clear();
      return inv('action', { name, args }).finally(() => bootCache.clear());
    }
    if (BOOT_READ.has(name) && args == null) {
      let p = bootCache.get(name);
      if (!p) {
        p = inv('action', { name, args: null }).catch((e) => { bootCache.delete(name); throw e; });
        bootCache.set(name, p);
        if (name !== 'app.info') p.finally(() => setTimeout(() => { if (bootCache.get(name) === p) bootCache.delete(name); }, 2500));
      }
      return p.then(clone);
    }
    return inv('action', { name, args });
  }

  window.FUI = { $, $$, call, lazy, initSegs, toggleMenu, closeMenu, openMenuAt, openDlg, closeDlg, topDlg, gate, toast, progress, swapText, devCheck };
  document.addEventListener('DOMContentLoaded', () => initSegs());
})();