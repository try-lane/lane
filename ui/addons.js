'use strict';
// Addon host. Each addon runs in a sandboxed iframe (scripts only, null origin, no Tauri):
// it can only postMessage to us, and we relay its calls to the core as `addon_action`,
// where they are checked against the permissions the user approved for that addon.
// Frames live in three places: `data-slot` spots, own pages (rail tabs, `ui_pages`)
// and the click-through launch overlay (`ui_overlay`).
(() => {
  const { invoke } = window.__TAURI__.core;
  const call = (name, args = null) => (window.FUI?.call ? window.FUI.call(name, args) : invoke('action', { name, args }));
  const isWin = navigator.userAgent.includes('Windows');
  const base = (id) => (isWin ? `http://addon.localhost/${id}/` : `addon://localhost/${id}/`);
  // [label, what it means in plain words, risky = highlighted in the consent dialog]
  const PERM = {
    instances_read: [_t("Видеть сборки"), _t("Список сборок, их версии и моды. Ничего не меняет.")],
    accounts_read: [_t("Видеть аккаунты"), _t("Имена аккаунтов. Токены входа плагинам недоступны.")],
    ui_pages: [_t("Свой интерфейс"), _t("Добавляет свои кнопки, пункты меню и блоки в лаунчер.")],
    ui_overlay: [_t("Анимация запуска"), _t("Показывает анимацию поверх окна, пока запускается игра. Клики проходят сквозь неё, Esc убирает.")],
    ui_shell: [_t("Полная оболочка"), _t("Заменяет весь интерфейс и взаимодействие лаунчера на свой экран. Всегда можно выйти через Ctrl+K, Ctrl+, или меню в трее.")],
    storage: [_t("Своё хранилище"), _t("Хранит свои настройки внутри лаунчера (до 1 МБ). Другие плагины их не видят.")],
    instances_manage: [_t("Изменять сборки"), _t("Менять настройки сборок, включать, выключать и удалять моды."), true],
    instance_files: [_t("Изменять файлы сборок"), _t("Читать и менять конфиги, настройки и данные миров внутри папок сборок. Моды, программы и файлы вне сборок ему недоступны."), true],
    accounts_manage: [_t("Управлять аккаунтами"), _t("Выбирать и удалять аккаунты."), true],
    network: [_t("Сеть"), _t("Обращаться к сайтам из списка плагина:"), true],
    game_launch: [_t("Запускать игру"), _t("Устанавливать и запускать сборки, останавливать игру."), true],
    rich_presence: [_t("Статус в Discord"), _t("Менять текст статуса в Discord, пока запущена игра."), true],
    accounts_provide: [_t("Вход через сторонний сервис"), _t("Сохранять аккаунты своего сервиса входа."), true],
    process: [_t("Запускать программы"), _t("Запускать программы на компьютере."), true],
  };
  const TIER = { interface: _t("Интерфейс"), function: _t("Функция"), extended: _t("Расширенный") };
  const TRUST = { official: _t("Официальный"), verified: _t("Проверено"), community: _t("Сообщество") };
  const PLACE = {
    'home.panel': _t("Главная страница"),
    'instance.overview': _t("Страница сборки"),
    'instance.tab': _t("Вкладка сборки"),
    'instance.toolbar': _t("Кнопка на странице сборки"),
    'logs.toolbar': _t("Логи сборки"),
    crash: _t("Разбор вылета"),
    'menu.instance': _t("Меню сборки"),
    'menu.ctx.instance': _t("Правый клик по сборке"),
    palette: _t("Командная строка"),
    'palette.global': _t("Командная строка (везде)"),
  };
  const SAFE_VIEWS = new Set(['home', 'instance', 'discover', 'skins', 'plugins', 'settings', 'accounts', 'create']);
  const curInst = () => (typeof S !== 'undefined' ? S.current : null);
  const ctxMsg = (f) => ({ lane: 1, type: 'context', lang: document.documentElement.lang || 'ru', ...f._ctx,
    ...(f._ctx.kind === 'panel' ? { instance: curInst() } : {}) });
  const TOKENS = ['--bg', '--surface-1', '--surface-2', '--text', '--text-2', '--text-3', '--line', '--accent', '--on-accent', '--font-ui', '--r-control', '--r-card'];
  let list = [];
  let view = '';

  function h(tag, cls, ...kids) {
    const n = document.createElement(tag);
    if (cls) n.className = cls;
    n.append(...kids.filter((k) => k != null));
    return n;
  }
  const toast = (t, o) => window.FUI.toast(t, o);
  const active = (a) => !a.error && a.enabled && !a.pending;
  const has = (a, p) => (a.permissions || []).some((x) => x.id === p && x.granted);

  function themeMsg() {
    const cs = getComputedStyle(document.documentElement);
    const tokens = {};
    for (const k of TOKENS) tokens[k] = cs.getPropertyValue(k).trim();
    return { lane: 1, type: 'theme', base: document.documentElement.dataset.theme || 'dark', tokens };
  }

  function frame(a, file, ctx, cls = '') {
    const f = document.createElement('iframe');
    f.className = `addon-frame ${cls}`.trim();
    f.dataset.addon = a.id;
    f.dataset.kind = ctx.kind;
    f.title = a.name;
    f.setAttribute('sandbox', 'allow-scripts');
    f.setAttribute('referrerpolicy', 'no-referrer');
    f.src = base(a.id) + file;
    f._ctx = ctx;
    f._ready = new Promise((ok) => f.addEventListener('load', ok, { once: true }));
    f.addEventListener('load', () => {
      f._loaded = true;
      f._sent = curInst();
      f.contentWindow?.postMessage(themeMsg(), '*');
      f.contentWindow?.postMessage(ctxMsg(f), '*');
    });
    return f;
  }

  // ---------- Frames in data-slot places: diff per addon so unchanged plugins stay alive ----------
  const devRev = (id) => dev.find((s) => s.id === id)?.rev || 0;
  const addonSig = (a) => `${a.version || ''}|${a.entry || ''}|${a.shell || ''}|${devRev(a.id)}|${(a.permissions || []).filter((p) => p.granted).map((p) => p.id).join(',')}`;
  function makeFrame(a, file, ctx, cls = '') {
    const f = frame(a, file, ctx, cls);
    f.dataset.sig = addonSig(a);
    return f;
  }
  function mount() {
    const byId = new Map(list.filter(active).map((a) => [a.id, a]));
    // 1. Slot frames: keep existing frames whose addon + sig + slot still match.
    const wantSlots = new Map();
    document.querySelectorAll('[data-slot]').forEach((place) => {
      const slot = place.dataset.slot;
      const keep = new Set();
      for (const a of byId.values()) {
        if ((a.slots || []).includes(slot)) keep.add(`${a.id}|${addonSig(a)}`);
      }
      const present = new Set();
      place.querySelectorAll(':scope > iframe.addon-frame[data-kind="slot"]').forEach((f) => {
        const k = `${f.dataset.addon}|${f.dataset.sig || ''}`;
        if (keep.has(k) && !present.has(k)) present.add(k);
        else f.remove();
      });
      wantSlots.set(place, { slot, present });
    });
    for (const [place, { slot, present }] of wantSlots) {
      for (const a of byId.values()) {
        if (!(a.slots || []).includes(slot)) continue;
        if (!present.has(`${a.id}|${addonSig(a)}`)) place.append(makeFrame(a, a.entry, { kind: 'slot', slot }));
      }
    }
    // 2. Own pages: drop only removed or updated plugins' cached page frames.
    for (const [key, f] of [...pages]) {
      const [id, pid] = key.split('/');
      const a = byId.get(id);
      if (!a || !a.pages?.some((p) => p.id === pid) || f.dataset.sig !== addonSig(a)) {
        f.remove();
        pages.delete(key);
      }
    }
    rail();
    contrib();
    mountShell();
    if (cur && view === 'addon') {
      const [id, pid] = cur.split('/');
      if (!openPage(id, pid)) { cur = null; window.show?.('home'); }
    }
  }

  // ---------- Own pages: a rail tab each (`ui_pages`) ----------
  const pages = new Map(); // "addon/page" -> iframe, kept while the launcher runs
  let cur = null;
  function rail() {
    const box = document.getElementById('rail-addons');
    if (!box) return;
    const btns = [];
    for (const a of list) {
      if (!active(a)) continue;
      for (const p of a.pages || []) {
        const b = h('button', 'rail-btn rail-addon', h('span', 'mono', ([...p.title.trim()][0] || '?').toUpperCase()));
        b.type = 'button';
        b.dataset.page = `${a.id}/${p.id}`;
        b.dataset.tip = `${p.title} · ${a.name}`;
        b.dataset.id = `rail.addon.${a.id}.${p.id}`;
        b.setAttribute('aria-label', p.title);
        b.onclick = () => openPage(a.id, p.id);
        btns.push(b);
      }
    }
    box.replaceChildren(...btns);
    lit();
  }
  function openPage(id, pid) {
    const a = list.find((x) => x.id === id && active(x));
    const p = a?.pages?.find((x) => x.id === pid);
    const host = document.getElementById('addon-page');
    if (!p || !host) return false;
    const key = `${id}/${pid}`;
    let f = pages.get(key);
    if (!f) {
      f = makeFrame(a, p.entry, { kind: 'page', page: pid }, 'addon-page-frame');
      pages.set(key, f);
      host.append(f);
    }
    for (const [k, x] of pages) x.hidden = k !== key;
    cur = key;
    if (view !== 'addon') window.show?.('addon');
    lit();
    return true;
  }
  function lit() {
    document.querySelectorAll('#rail-addons .rail-btn').forEach((b) => (view === 'addon' && b.dataset.page === cur
      ? b.setAttribute('aria-current', 'page') : b.removeAttribute('aria-current')));
  }
  function shown(v) {
    const was = view;
    view = v;
    lit();
    if (v !== 'plugins' || was === 'plugins') return;
    const boxes = ['addon-list', 'plg-catalog'].map((id) => document.getElementById(id)).filter(Boolean);
    boxes.forEach((b) => b.classList.add('is-enter'));
    render();
    if (tab === 'catalog') loadCat(false);
    setTimeout(() => boxes.forEach((b) => b.classList.remove('is-enter')), 900);
  }

  // ---------- Full-window Custom Shell (`ui_shell`) & Un-breakable Shadow DOM Escape Layer ----------
  let shellFrame = null;
  let shellAddon = null;
  let shellDelegated = false;
  let shellWatchdog = 0;
  let shellHintTimer = 0;
  let escRoot = null;
  let escOpen = false;

  function ensureEscapeLayer() {
    if (escRoot || !document.documentElement) return escRoot;
    const host = document.createElement('div');
    host.id = 'lane-sys-escape';
    host.style.cssText = 'position:fixed;inset:0;pointer-events:none;z-index:2147483647;';
    document.documentElement.append(host);
    escRoot = host.attachShadow({ mode: 'closed' });
    const style = document.createElement('style');
    style.textContent = `
      :host { all: initial; font-family: "Inter", "Segoe UI", system-ui, sans-serif; color: #f4f4f5; }
      * { box-sizing: border-box; }
      .scrim { position: fixed; inset: 0; background: rgba(0, 0, 0, .72); display: grid; place-items: center; pointer-events: auto; }
      .scrim[hidden] { display: none !important; }
      .panel { width: min(400px, calc(100vw - 32px)); background: #0c0c0e; border: 1px solid #27272a; border-radius: 12px; padding: 16px; display: grid; gap: 10px; box-shadow: 0 24px 64px rgba(0,0,0,.75); }
      .head { display: flex; align-items: center; justify-content: space-between; gap: 10px; padding-bottom: 8px; border-bottom: 1px solid #222226; }
      .title { font-size: 14px; font-weight: 600; color: #fff; }
      .sub { font-size: 11px; color: #a1a1aa; }
      .kbd { font: 11px/1 ui-monospace, Consolas, monospace; padding: 4px 7px; border-radius: 5px; background: #18181b; border: 1px solid #27272a; color: #a1a1aa; }
      .list { display: grid; gap: 6px; }
      .btn { appearance: none; border: 1px solid #27272a; background: #141417; color: #f4f4f5; font: 500 13px/1.2 "Inter", "Segoe UI", system-ui, sans-serif; padding: 10px 12px; border-radius: 8px; text-align: left; cursor: pointer; display: flex; align-items: center; justify-content: space-between; }
      .btn:hover { background: #1e1e23; border-color: #3f3f46; }
      .btn.primary { background: #f4f4f5; color: #09090b; border-color: #f4f4f5; font-weight: 600; }
      .btn.primary:hover { background: #ffffff; }
      .btn.danger { color: #fca5a5; border-color: #451a1a; background: #1c1012; }
      .btn.danger:hover { background: #2c1417; border-color: #7f1d1d; }
      .pill { position: fixed; right: 14px; bottom: 14px; pointer-events: auto; display: flex; align-items: center; gap: 8px; padding: 7px 12px; border-radius: 999px; background: #0c0c0e; border: 1px solid #3f3f46; color: #f4f4f5; font: 500 12px/1.2 "Inter", "Segoe UI", system-ui, sans-serif; box-shadow: 0 12px 32px rgba(0,0,0,.6); }
      .pill[hidden] { display: none !important; }
      .pill button { appearance: none; border: 0; background: #f4f4f5; color: #09090b; font: 600 12px/1 "Inter", "Segoe UI", system-ui, sans-serif; padding: 6px 10px; border-radius: 999px; cursor: pointer; }
      .pill button:hover { background: #ffffff; }
      .pill button.ghost { background: transparent; color: #a1a1aa; border: 1px solid #27272a; }
      .pill button.ghost:hover { color: #fff; border-color: #52525b; }
      .hint { position: fixed; left: 50%; bottom: 16px; transform: translateX(-50%); pointer-events: none; padding: 8px 14px; border-radius: 999px; background: rgba(12, 12, 14, .92); border: 1px solid #27272a; color: #d4d4d8; font: 500 12px/1.2 "Inter", "Segoe UI", system-ui, sans-serif; }
      .hint[hidden] { display: none !important; }
    `;
    const scrim = document.createElement('div');
    scrim.className = 'scrim';
    scrim.hidden = true;
    scrim.addEventListener('click', (e) => { if (e.target === scrim) closeEscapeMenu(); });
    const panel = document.createElement('div');
    panel.className = 'panel';
    panel.innerHTML = `
      <div class="head">
        <div><div class="title"></div><div class="sub"></div></div>
        <span class="kbd">Esc</span>
      </div>
      <div class="list"></div>
    `;
    scrim.append(panel);

    const pill = document.createElement('div');
    pill.className = 'pill';
    pill.hidden = true;

    const hint = document.createElement('div');
    hint.className = 'hint';
    hint.hidden = true;

    escRoot.append(style, scrim, pill, hint);
    return escRoot;
  }

  function showShellHint(text) {
    const r = ensureEscapeLayer();
    if (!r) return;
    const el = r.querySelector('.hint');
    if (!el) return;
    clearTimeout(shellHintTimer);
    el.textContent = text;
    el.hidden = false;
    shellHintTimer = setTimeout(() => { el.hidden = true; }, 3800);
  }

  function syncReturnPill(stuck = false) {
    const r = ensureEscapeLayer();
    if (!r) return;
    const pill = r.querySelector('.pill');
    if (!pill) return;
    pill.replaceChildren();
    if (stuck && shellAddon) {
      const lbl = document.createElement('span');
      lbl.textContent = _t("Оболочка не отвечает");
      const rst = document.createElement('button');
      rst.type = 'button';
      rst.textContent = _t("Сбросить на стандартный Lane");
      rst.onclick = () => resetInterface();
      pill.append(lbl, rst);
      pill.hidden = false;
      return;
    }
    if (shellAddon && shellDelegated) {
      const back = document.createElement('button');
      back.type = 'button';
      back.textContent = `← ${_t("Вернуться в оболочку")}`;
      back.onclick = () => returnToShell();
      const menu = document.createElement('button');
      menu.type = 'button';
      menu.className = 'ghost';
      menu.textContent = _t("Сбросить интерфейс");
      menu.onclick = () => resetInterface();
      pill.append(back, menu);
      pill.hidden = false;
      return;
    }
    pill.hidden = true;
  }

  function returnToShell() {
    shellDelegated = false;
    closeEscapeMenu();
    if (shellFrame) {
      shellFrame.hidden = false;
      try { shellFrame.contentWindow?.focus(); } catch { /* ignore */ }
    }
    syncReturnPill(false);
  }

  function openNativeFromShell(targetView = 'settings', opts = {}) {
    closeEscapeMenu();
    if (shellFrame) {
      shellDelegated = true;
      shellFrame.hidden = true;
      syncReturnPill(false);
    }
    const v = String(targetView || 'settings');
    if (v === 'themes') {
      if (window.FSettings?.open) window.FSettings.open('look');
      else window.show?.('settings');
    } else if (v === 'settings' && opts?.pane && window.FSettings?.open) {
      window.FSettings.open(String(opts.pane));
    } else if (v === 'instance' && opts?.instance && typeof window.openInstance === 'function') {
      window.openInstance(String(opts.instance));
    } else if (SAFE_VIEWS.has(v)) {
      window.show?.(v);
    } else {
      window.show?.('settings');
    }
  }

  async function resetInterface() {
    closeEscapeMenu();
    shellDelegated = false;
    clearTimeout(shellWatchdog);
    shellFrame?.remove();
    shellFrame = null;
    shellAddon = null;
    syncReturnPill(false);
    try { await call('safe.restore_theme'); } catch { /* best effort */ }
    try { list = (await call('addons.list')) || list; } catch { /* ignore */ }
    render();
    mount();
    if (document.documentElement.dataset.themeId && document.documentElement.dataset.themeId !== 'default') {
      location.hash = '';
      location.reload();
    }
  }

  function openEscapeMenu() {
    const r = ensureEscapeLayer();
    if (!r) return;
    escOpen = true;
    const scrim = r.querySelector('.scrim');
    r.querySelector('.title').textContent = `Lane · ${_t("Системное меню")}`;
    r.querySelector('.sub').textContent = shellAddon ? `${_t("Оболочка")}: ${shellAddon.name}` : '';
    const box = r.querySelector('.list');
    const mk = (label, cls, fn) => {
      const b = document.createElement('button');
      b.type = 'button';
      b.className = `btn ${cls}`.trim();
      b.textContent = label;
      b.onclick = fn;
      return b;
    };
    const items = [];
    if (shellAddon) items.push(mk(_t("Вернуться в оболочку"), 'primary', () => returnToShell()));
    items.push(
      mk(_t("Настройки"), '', () => openNativeFromShell('settings')),
      mk(_t("Темы и оболочки"), '', () => openNativeFromShell('themes')),
      mk(_t("Плагины и каталог"), '', () => openNativeFromShell('plugins')),
      mk(_t("Аккаунты"), '', () => openNativeFromShell('accounts')),
      mk(_t("Сбросить на стандартный Lane"), 'danger', () => resetInterface()),
    );
    box.replaceChildren(...items);
    scrim.hidden = false;
  }

  function closeEscapeMenu() {
    escOpen = false;
    const scrim = escRoot?.querySelector('.scrim');
    if (scrim) scrim.hidden = true;
  }

  function mountShell() {
    const wanted = list.find((a) => active(a) && a.active_shell && a.shell);
    if (!wanted) {
      clearTimeout(shellWatchdog);
      if (shellFrame) { shellFrame.remove(); shellFrame = null; }
      shellAddon = null;
      shellDelegated = false;
      syncReturnPill(false);
      return;
    }
    const sig = addonSig(wanted);
    if (shellFrame && shellAddon?.id === wanted.id && shellFrame.dataset.sig === sig) {
      return;
    }
    clearTimeout(shellWatchdog);
    shellFrame?.remove();
    shellAddon = wanted;
    shellDelegated = false;
    const f = makeFrame(wanted, wanted.shell, { kind: 'shell' }, 'addon-shell-frame');
    f.style.cssText = 'position:fixed;inset:0;width:100vw;height:100vh;border:0;z-index:9000;background:#000;';
    document.body.append(f);
    shellFrame = f;
    showShellHint(_t("Оболочка «{0}» · Ctrl+K, Ctrl+, или трей — настройки и смена интерфейса", [wanted.name || wanted.id]));
    shellWatchdog = setTimeout(() => {
      if (shellFrame === f && !f._shellReady) syncReturnPill(true);
    }, 4500);
  }

  // Host-level escape hotkeys (when focus is outside the shell iframe, or in any CSS theme).
  document.addEventListener('keydown', (e) => {
    if (e.key === 'Escape' && escOpen) { e.preventDefault(); closeEscapeMenu(); return; }
    const mod = e.ctrlKey || e.metaKey;
    if (mod && !e.altKey && !e.shiftKey && e.code === 'Comma') {
      e.preventDefault();
      openNativeFromShell('settings');
    } else if (shellAddon && !shellDelegated && mod && !e.altKey && !e.shiftKey && e.code === 'KeyK') {
      e.preventDefault();
      escOpen ? closeEscapeMenu() : openEscapeMenu();
    }
  }, true);

  // ---------- Launch overlay (`ui_overlay`): full window, click-through ----------
  let overlay = null;
  let overlayTimer = 0;
  function overlayOff() {
    clearTimeout(overlayTimer);
    overlay?.remove();
    overlay = null;
  }
  function overlayOn(instance) {
    overlayOff();
    const a = list.find((x) => active(x) && x.launch_overlay);
    if (!a) return;
    overlay = frame(a, a.launch_overlay, { kind: 'overlay', instance }, 'addon-overlay');
    overlay.setAttribute('aria-hidden', 'true');
    overlay.tabIndex = -1;
    document.body.append(overlay);
    overlayTimer = setTimeout(overlayOff, 20000); // never stuck on screen
  }
  document.addEventListener('keydown', (e) => { if (e.key === 'Escape' && overlay) overlayOff(); });

  // ---------- Contributions: plugins build into the launcher's own screens ----------
  // Actions become native buttons / menu items / commands; their code runs in a hidden
  // background frame of the plugin. Panels are inline blocks that get the open instance.
  const bg = new Map(); // addon id -> background frame
  const waits = new Map();
  let aseq = 0;
  // Icons a plugin action may name (`icon` in addon.json); unknown names fall back to `cube`.
  const ICO = {
    share: '<g fill="none"><path fill="currentColor" d="M10.114 4.491c.076-.795.906-1.45 1.743-.972 1.74 1.019 3.382 2.18 4.97 3.421 1.96 1.548 3.533 3.007 4.647 4.172.483.507.438 1.308-.024 1.792a42.072 42.072 0 0 1-3.495 3.228c-1.938 1.587-3.945 3.125-6.13 4.358-.741.418-1.544-.06-1.687-.801l-.017-.113-.227-3.574c-1.816.038-3.574.662-4.98 1.823l-.265.222-.128.104-.247.192c-.04.03-.08.06-.12.088l-.23.16a4.72 4.72 0 0 1-.218.135l-.206.111C2.534 19.314 2 18.892 2 17c0-4.404 3.245-8.323 7.632-8.917l.259-.031zm1.909 1.474-.192 3.472a.5.5 0 0 1-.447.47l-1.361.142c-3.065.366-5.497 2.762-5.948 5.894a9.952 9.952 0 0 1 5.135-1.912l.397-.023 1.704-.036a.5.5 0 0 1 .51.472l.197 3.596c1.603-1.021 3.131-2.196 4.664-3.45a43.717 43.717 0 0 0 2.857-2.595l-.258-.256-.556-.533a48.15 48.15 0 0 0-3.134-2.693 46.172 46.172 0 0 0-3.568-2.548"/></g>',
    note: '<g fill="none" fill-rule="evenodd"><path fill="currentColor" d="M13.896 3.03a2 2 0 0 1 2.701-.117l.127.117 4.243 4.243a2 2 0 0 1 .117 2.7l-.117.128-10.314 10.314a2 2 0 0 1-1.238.578L9.239 21H4.006a1.01 1.01 0 0 1-1.004-.9l-.006-.11v-5.233a2 2 0 0 1 .467-1.284l.12-.13L13.895 3.03ZM12.17 7.584l-7.174 7.174V19H9.24l7.174-7.174-4.243-4.243Zm3.14-3.14L13.584 6.17l4.243 4.243 1.726-1.726z"/></g>',
    folder: '<g fill="none"><path fill="currentColor" d="M9.52 3a2 2 0 0 1 1.442.614l.12.137L12.48 5.5H19a2 2 0 0 1 1.995 1.85L21 7.5v1.53a2.001 2.001 0 0 1 1.61 2.398l-.038.147-2.4 8a2 2 0 0 1-1.752 1.418l-.164.007H4a2 2 0 0 1-1.995-1.85L2 19V5a2 2 0 0 1 1.85-1.995L4 3zm11.136 8H6.744l-2.4 8h13.912zM9.519 5H4v8.187l.828-2.762A2 2 0 0 1 6.744 9H19V7.5h-6.52a2 2 0 0 1-1.561-.75z"/></g>',
    terminal: '<g fill="none"><path fill="currentColor" d="M20 17a1 1 0 0 1 .117 1.993L20 19h-8a1 1 0 0 1-.117-1.993L12 17zM3.636 5.636a1 1 0 0 1 1.32-.083l.094.083 5.657 5.657a1 1 0 0 1 .083 1.32l-.083.094-5.657 5.657a1 1 0 0 1-1.497-1.32l.083-.094L8.586 12l-4.95-4.95a1 1 0 0 1 0-1.414"/></g>',
    cube: '<g fill="none" fill-rule="evenodd"><path fill="currentColor" d="M11 2.423a2 2 0 0 1 1.842-.082l.158.082 3.33 1.922a2 2 0 0 1 .993 1.569l.007.163v3.846l3.33 1.922a2 2 0 0 1 .994 1.569l.006.163v3.846a2 2 0 0 1-.861 1.644l-.139.088-3.33 1.922a2 2 0 0 1-1.842.082l-.158-.082L12 19.155l-3.33 1.922a2 2 0 0 1-1.843.082l-.157-.082-3.33-1.922a2 2 0 0 1-.993-1.568l-.007-.164v-3.846a2 2 0 0 1 .861-1.644l.139-.088 3.33-1.922V6.077a2 2 0 0 1 .861-1.644l.139-.088zm0 12.31-2.33 1.344v2.69L11 17.424zm2 0v2.69l2.33 1.345v-2.69zm6.66 0-2.33 1.344v2.691l2.33-1.345zm-15.32-.001v2.69l2.33 1.346v-2.69zm11.99-3.077L14 13l2.33 1.345L18.66 13zm-8.66 0L5.34 13l2.33 1.345L10 13zm7.66-4.423L13 8.577v2.691l2.33-1.345zm-6.66 0v2.69L11 11.269v-2.69zM12 4.155 9.67 5.5 12 6.845 14.33 5.5z"/></g>',
  };
  const plgIco = (n) => `<svg class="mi" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">${ICO[n] || ICO.cube}</svg>`;
  const acts = (place) => list.filter(active)
    .flatMap((a) => (a.actions || []).filter((x) => x.places?.includes(place)).map((x) => [a, x]));
  function actBtn(a, x, place, inst) {
    const menu = place.startsWith('menu.'), wide = menu || place === 'crash';
    const label = _t(x.title);
    const b = h('button', menu ? 'menu-item' : wide ? 'btn btn-sm' : 'btn btn-icon btn-ghost');
    b.type = 'button';
    b.dataset.plg = `${a.id}.${x.id}`;
    b.innerHTML = plgIco(x.icon);
    if (wide) b.append(label); else { b.dataset.tip = label; b.setAttribute('aria-label', label); }
    b.addEventListener('click', () => runAction(a, x, typeof inst === 'function' ? inst() : inst, place, menu ? null : b));
    return b;
  }
  function contrib() {
    let box = document.getElementById('addon-bg');
    if (!box) { box = h('div'); box.id = 'addon-bg'; box.setAttribute('aria-hidden', 'true'); document.body.append(box); }
    const want = new Map(list.filter((a) => active(a) && a.actions?.length).map((a) => [a.id, a]));
    const dropped = new Set();
    for (const [id, f] of [...bg]) {
      const a = want.get(id);
      if (!a || f.dataset.sig !== addonSig(a)) {
        f.remove();
        bg.delete(id);
        dropped.add(f);
      }
    }
    for (const [seq, w] of [...waits]) {
      if (dropped.has(w.f)) {
        clearTimeout(w.t);
        waits.delete(seq);
        w.reject(new Error(_t("Плагин не ответил")));
      }
    }
    for (const a of want.values()) {
      if (bg.has(a.id)) continue;
      const f = makeFrame(a, a.entry, { kind: 'background' }, 'addon-bg-frame');
      f.tabIndex = -1;
      bg.set(a.id, f);
      box.append(f);
    }
    paintContrib();
  }
  function paintContrib() {
    const byId = new Map(list.filter(active).map((a) => [a.id, a]));
    document.querySelectorAll('[data-plg-place]').forEach((box) => {
      const place = box.dataset.plgPlace;
      if (place === 'instance.overview' || place === 'home.panel') {
        const want = [...byId.values()].flatMap((a) => (a.panels || []).filter((p) => p.place === place).map((p) => ({ a, p, k: `${a.id}|${p.id}|${addonSig(a)}` })));
        const wantKeys = new Set(want.map((x) => x.k));
        const kept = new Map();
        box.querySelectorAll(':scope > iframe.addon-panel').forEach((f) => {
          const k = f.dataset.pkey;
          if (wantKeys.has(k) && !kept.has(k)) kept.set(k, f);
          else f.remove();
        });
        for (const { a, p, k } of want) {
          if (kept.has(k)) continue;
          const f = makeFrame(a, p.entry, { kind: 'panel', place, panel: p.id }, 'addon-panel');
          f.dataset.pkey = k;
          box.append(f);
        }
        return;
      }
      const who = place === 'menu.ctx.instance' ? () => document.getElementById('menu-ctx-instance')?._host?.dataset.inst : curInst;
      const items = acts(place).map(([a, x]) => actBtn(a, x, place, who));
      if (place.startsWith('menu.') && items.length) items.unshift(h('div', 'menu-sep'));
      box.replaceChildren(...items);
    });
    paintInstanceTabs();
  }
  function paintInstanceTabs() {
    const nav = document.getElementById('ip-tabs');
    const body = nav?.parentElement;
    if (!nav || !body) return;
    const prevTab = nav.querySelector('[aria-selected="true"]')?.dataset.tab || 'content';
    const anchor = body.querySelector('[data-slot="instance.end"]');
    const want = [];
    for (const a of list) {
      if (!active(a)) continue;
      for (const p of (a.panels || []).filter((x) => x.place === 'instance.tab')) {
        want.push({ a, p, key: `plg-${a.id}-${p.id}`, pkey: `${a.id}|${p.id}|${addonSig(a)}` });
      }
    }
    const wantPkeys = new Set(want.map((x) => x.pkey));
    const keptBtns = new Map();
    nav.querySelectorAll('[data-plg-tab]').forEach((n) => {
      const k = n.dataset.pkey;
      if (k && wantPkeys.has(k) && !keptBtns.has(k)) keptBtns.set(k, n);
      else n.remove();
    });
    const keptPanes = new Map();
    body.querySelectorAll('[data-plg-tab]').forEach((n) => {
      const k = n.dataset.pkey;
      if (k && wantPkeys.has(k) && !keptPanes.has(k)) keptPanes.set(k, n);
      else n.remove();
    });
    const ids = new Set();
    for (const { a, p, key, pkey } of want) {
      ids.add(key);
      let btn = keptBtns.get(pkey);
      if (!btn) {
        btn = h('button', null, p.title ? _t(p.title) : _t(a.name));
        btn.type = 'button';
        btn.dataset.tab = key;
        btn.dataset.plgTab = '1';
        btn.dataset.pkey = pkey;
        nav.append(btn);
      }
      btn.setAttribute('aria-selected', String(prevTab === key));
      let pane = keptPanes.get(pkey);
      if (!pane) {
        pane = h('div', 'tab-body addon-tab-body', frame(a, p.entry, { kind: 'panel', place: 'instance.tab', panel: p.id }, 'addon-panel addon-tab-frame'));
        pane.id = `tab-${key}`;
        pane.dataset.plgTab = '1';
        pane.dataset.pkey = pkey;
        if (anchor) body.insertBefore(pane, anchor); else body.append(pane);
      }
      pane.hidden = prevTab !== key;
    }
    if (prevTab.startsWith('plg-') && !ids.has(prevTab)) {
      const def = nav.querySelector('[data-tab="content"]');
      if (def) def.click();
    }
  }
  async function runAction(a, x, inst, place, btn) {
    window.FUI.closeMenu?.();
    if (!inst && place !== 'palette.global') { toast(_t("Сначала откройте сборку"), { error: true }); return; }
    const f = bg.get(a.id);
    if (!f) return;
    if (btn) { if (btn.classList.contains('is-busy')) return; btn.classList.add('is-busy'); btn.disabled = true; }
    else toast(`${_t(x.title)}…`);
    try {
      await f._ready;
      const s = ++aseq;
      const r = await new Promise((resolve, reject) => {
        const t = setTimeout(() => { waits.delete(s); reject(new Error(_t("Плагин не ответил"))); }, 90000);
        waits.set(s, { resolve, reject, t, f });
        f.contentWindow?.postMessage({ lane: 1, type: 'action', seq: s, id: x.id, instance: inst || null, place }, '*');
      });
      actionDone(a, r && typeof r === 'object' ? r : {});
    } catch (e) {
      toast(`${_t(a.name)}: ${String(e?.message || e).slice(0, 200)}`, { error: true });
    } finally {
      if (btn) { btn.classList.remove('is-busy'); btn.disabled = false; }
    }
  }
  function actionDone(a, r) {
    const name = _t(a.name);
    const url = typeof r.open === 'string' ? r.open : '';
    let host = '';
    try { const u = new URL(url); if (u.protocol === 'https:') host = u.hostname; } catch { /* not a link */ }
    const open = host && (a.hosts || []).includes(host)
      ? { label: _t("Открыть"), run: () => invoke('open_link', { url }).catch((e) => toast(String(e), { error: true })) } : null;
    const text = r.toast ? String(r.toast).slice(0, 200) : '';
    if (typeof r.copy === 'string' && r.copy) {
      const copy = r.copy.slice(0, 4000);
      const short = copy.replace(/^https?:\/\//, '').slice(0, 60);
      (navigator.clipboard ? navigator.clipboard.writeText(copy) : Promise.reject(new Error('clipboard'))).then(
        () => toast(text || _t("Скопировано · {0}", [short]), { action: open }),
        () => toast(text || short, { action: { label: _t("Скопировать"), run: () => navigator.clipboard?.writeText(copy) } }));
    } else if (text) toast(`${name}: ${text}`, { action: open });
    else if (open) toast(name, { action: open });
  }
  // Native buttons for places drawn by other modules (the crash card).
  const buttons = (place, inst) => acts(place).map(([a, x]) => actBtn(a, x, place, inst));
  // Command bar entries: global actions always appear; instance actions appear when an instance is open.
  function commands() {
    const out = [];
    const inst = curInst();
    const nm = (inst && typeof byId === 'function' && byId(inst)?.name) || '';
    for (const [a, x] of acts('palette.global')) {
      out.push({
        id: `plg.${a.id}.${x.id}.global`, t: _t(x.title), s: _t(a.name),
        k: `${a.id} ${x.id} plugin плагин`, svg: plgIco(x.icon), run: () => runAction(a, x, inst, 'palette.global', null),
      });
    }
    if (inst) {
      for (const [a, x] of acts('palette')) {
        out.push({
          id: `plg.${a.id}.${x.id}`, t: _t(x.title), s: nm ? `${_t(a.name)} · ${nm}` : _t(a.name),
          k: `${a.id} ${x.id} plugin плагин`, svg: plgIco(x.icon), run: () => runAction(a, x, inst, 'palette', null),
        });
      }
    }
    return out;
  }
  // The open instance changed: panels follow it.
  function instance() {
    const id = curInst();
    document.querySelectorAll('iframe.addon-panel').forEach((f) => {
      if (!f._loaded || f._sent === id) return;
      f._sent = id;
      f.contentWindow?.postMessage(ctxMsg(f), '*');
    });
  }

  // ---------- Events to addons that have the relevant read permission ----------
  function emit(name, data = {}) {
    if (name === 'game.launching') overlayOn(data.instance);
    if (name === 'game.failed') overlayOff();
    if (name === 'game.launched' && overlay) { clearTimeout(overlayTimer); overlayTimer = setTimeout(overlayOff, 6000); }
    const needAccount = name === 'account.changed';
    const ok = new Set(list.filter((a) => active(a) && (needAccount
      ? (has(a, 'accounts_read') || (a.active_shell && has(a, 'ui_shell')))
      : (has(a, 'instances_read') || has(a, 'ui_overlay') || (a.active_shell && has(a, 'ui_shell'))))).map((a) => a.id));
    document.querySelectorAll('iframe.addon-frame').forEach((f) => {
      if (ok.has(f.dataset.addon)) f.contentWindow?.postMessage({ lane: 1, type: 'event', name, data }, '*');
    });
  }

  let promptWait = null;
  function askPrompt(addonName, m) {
    const dlg = document.getElementById('dlg-addon-prompt');
    if (!dlg) return Promise.resolve(null);
    if (promptWait) { promptWait(null); promptWait = null; }
    document.getElementById('aprm-title').textContent = `${addonName}: ${String(m.title || '').slice(0, 120)}`;
    const hint = document.getElementById('aprm-text');
    hint.textContent = String(m.text || '').slice(0, 400);
    hint.hidden = !hint.textContent;
    const inp = document.getElementById('aprm-val');
    inp.value = String(m.value ?? '').slice(0, 500);
    inp.placeholder = String(m.placeholder || '').slice(0, 120);
    const okBtn = document.getElementById('aprm-ok');
    if (okBtn) okBtn.querySelector('.lbl').textContent = String(m.ok || _t("Готово")).slice(0, 40);
    return new Promise((resolve) => {
      promptWait = resolve;
      window.FUI.closeDlg();
      window.FUI.openDlg('dlg-addon-prompt');
      requestAnimationFrame(() => { inp.focus(); inp.select(); });
    });
  }

  window.addEventListener('message', async (e) => {
    const m = e.data;
    if (!m || m.lane !== 1) return;
    const f = [...document.querySelectorAll('iframe.addon-frame')].find((x) => x.contentWindow === e.source);
    if (!f) return; // only our own addon frames may talk to us
    const id = f.dataset.addon;
    if (m.type === 'resize') {
      if (f.dataset.kind === 'slot' || f.dataset.kind === 'panel') f.style.height = `${Math.max(0, Math.min(2400, Number(m.height) || 0))}px`;
    } else if (m.type === 'log') {
      devLogPush(f.title || id, m.level, m.text);
    } else if (m.type === 'toast') {
      toast(`${f.title}: ${String(m.text).slice(0, 200)}`);
    } else if (m.type === 'overlay-done') {
      if (f === overlay) overlayOff();
    } else if (m.type === 'shell-ready') {
      if (f === shellFrame) {
        f._shellReady = true;
        clearTimeout(shellWatchdog);
        syncReturnPill(false);
      }
    } else if (m.type === 'escape-hotkey') {
      if (m.action === 'settings') openNativeFromShell('settings');
      else if (m.action === 'reset') resetInterface();
      else if (shellAddon && !shellDelegated) (escOpen ? closeEscapeMenu() : openEscapeMenu());
      else window.FPalette?.open?.();
    } else if (m.type === 'ui-open-native') {
      openNativeFromShell(m.view, { pane: m.pane, instance: m.instance });
    } else if (m.type === 'ui-open-menu') {
      openEscapeMenu();
    } else if (m.type === 'win-ctl') {
      if (f === shellFrame && f.dataset.kind === 'shell') {
        const w = window.__TAURI__?.window?.getCurrentWindow?.();
        if (w) {
          if (m.cmd === 'minimize') w.minimize().catch(() => {});
          else if (m.cmd === 'toggleMaximize') w.toggleMaximize().catch(() => {});
          else if (m.cmd === 'close') w.close().catch(() => {});
          else if (m.cmd === 'startDragging') w.startDragging().catch(() => {});
        }
      }
    } else if (m.type === 'ui-confirm') {
      let ok = false;
      try {
        ok = !!(await invoke('confirm_action', {
          title: `${f.title}: ${String(m.title || '').slice(0, 120)}`,
          text: String(m.text || '').slice(0, 600),
          ok: String(m.ok || _t("Продолжить")).slice(0, 40),
        }));
      } catch { ok = false; }
      e.source.postMessage({ lane: 1, type: 'result', seq: m.seq, ok: true, value: ok }, '*');
    } else if (m.type === 'ui-prompt') {
      const val = await askPrompt(f.title || id, m);
      e.source.postMessage({ lane: 1, type: 'result', seq: m.seq, ok: true, value: val }, '*');
    } else if (m.type === 'ui-navigate') {
      const v = String(m.view || '');
      if (v === 'instance' && m.instance && typeof window.openInstance === 'function') window.openInstance(String(m.instance));
      else if (SAFE_VIEWS.has(v)) window.show?.(v);
    } else if (m.type === 'action-done') {
      const w = waits.get(m.seq);
      if (w && w.f === f) {
        waits.delete(m.seq);
        clearTimeout(w.t);
        if (m.ok) w.resolve(m.value); else w.reject(new Error(m.error || 'error'));
      }
    } else if (m.type === 'call' && typeof m.name === 'string') {
      let reply;
      try { reply = { ok: true, value: await invoke('addon_action', { id, name: m.name, args: m.args ?? null }) }; }
      catch (err) { reply = { ok: false, error: String(err) }; }
      e.source.postMessage({ lane: 1, type: 'result', seq: m.seq, ...reply }, '*');
    }
  });

  // ---------- Consent: each permission separately ----------
  let asking = null;
  function askPerms(a) {
    asking = a.id;
    document.getElementById('ap-title').textContent = _t("Права плагина «{0}»", [a.name]);
    const warn = document.getElementById('ap-warn');
    warn.hidden = a.trust !== 'community' && !a.signature_error;
    const wantsLogin = (a.permissions || []).some((p) => p.id === 'accounts_provide');
    warn.textContent = a.signature_error
      ? _t("Подпись нарушена: файлы плагина изменены после проверки.")
      : wantsLogin
        ? _t("Плагин не проверен командой Lane и просит вход через сторонний сервис: он сможет сохранять аккаунты этого сервиса и запускать от них игру. Разрешайте, только если доверяете автору.")
        : _t("Плагин не проверен командой Lane. Рискованные права давайте только тем, кому доверяете.");
    const box = document.getElementById('ap-list');
    const rows = (a.permissions || []).map((p) => {
      const [label, desc, risky] = PERM[p.id] || [p.id, ''];
      const cb = h('input');
      cb.type = 'checkbox';
      cb.value = p.id;
      cb.checked = p.granted || !p.declined;
      const extra = p.id === 'network' && a.hosts?.length ? ` ${a.hosts.join(', ')}` : '';
      return h('label', `ap-row${risky ? ' is-risky' : ''}`, cb,
        h('span', 'grow', h('span', 't', label, risky ? h('span', 'badge is-warn', _t("Внимание")) : null),
          h('span', 's', desc + extra)));
    });
    box.replaceChildren(...(rows.length ? rows : [h('div', 'hint', _t("Плагину не нужны особые права."))]));
    window.FUI.closeDlg();
    window.FUI.openDlg('dlg-addon-perms');
  }

  // ---------- «Плагины» page (launcher extensions; code name "addons") ----------
  let filter = 'all', query = '', detail = null, armed = 0;
  let tab = (() => { try { return localStorage.getItem('lane.plg.tab') === 'installed' ? 'installed' : 'catalog'; } catch { return 'catalog'; } })();
  let cat = [], catThemes = [], catSt = 'idle', catErr = '', srcs = [], srcDraft = '', srcFilter = '', ups = [];
  // Developer mode: linked folders, a log of what plugins print and when the copy was refreshed.
  let devMode = false, dev = [], devLog = [], devTimer = null, devPolling = false, devDraft = { name: '', id: '' };
  const devSeen = new Map(); // path -> last rev / error shown // srcFilter: '' = all, 'official', or a source's catalog URL
  const busy = new Set();
  const attn = (a) => !!(a.error || a.pending || a.signature_error);
  const FILTERS = [['all', _t("Все")], ['on', _t("Включены")], ['off', _t("Выключены")], ['attn', _t("Требуют внимания")]];
  const pass = (k, a) => k === 'all' || (k === 'on' ? active(a) : k === 'off' ? !a.error && !a.pending && !a.enabled : attn(a));
  const match = (a) => !query || [a.name, a.id, a.author, a.description].filter(Boolean).join(' ').toLowerCase().includes(query);
  const hue = (s) => { let x = 7; for (const ch of String(s)) x = (x * 31 + ch.codePointAt(0)) % 360; return x; };
  const hueOf = (a) => a.hue ?? cat.find((e) => e.id === a.id)?.hue ?? hue(a.id);
  const stop = (n) => { n.addEventListener('click', (e) => e.stopPropagation()); return n; };

  function icon(a, cls = '') {
    const n = h('span', `plg-ico ${cls}`.trim(), letter(a));
    n.style.setProperty('--h', String(hueOf(a)));
    n.setAttribute('aria-hidden', 'true');
    return n;
  }
  function trustBadge(a) {
    if (a.error) return h('span', 'badge is-warn', _t("Ошибка"));
    const b = a.signature_error
      ? h('span', 'badge is-warn', _t("Подпись нарушена"))
      : h('span', `badge${a.trust === 'community' ? '' : ' is-accent'}`, TRUST[a.trust] || a.trust || '');
    if (a.signature_error) b.title = _t("{0}. Файлы пакета изменены после подписи — он работает как «Сообщество».", [a.signature_error]);
    return b;
  }
  function chips(a, max) {
    const box = h('div', 'addon-perms plg-perms');
    const ps = a.permissions || [];
    for (const p of ps.slice(0, max)) {
      const label = p.id === 'network' && a.hosts?.length ? _t("Сеть: {0}", [a.hosts.join(', ')]) : PERM[p.id]?.[0] || p.id;
      const off = !p.granted && p.declined;
      const c = h('span', `chip tier-${p.tier}${off ? ' is-off' : p.granted ? '' : ' is-new'}`, label);
      c.title = off ? _t("Не разрешено") : _t("Уровень «{0}»", [TIER[p.tier] || p.tier]);
      box.append(c);
    }
    if (ps.length > max) box.append(h('span', 'chip is-more', `+${ps.length - max}`));
    if (!ps.length) box.append(h('span', 'chip is-safe', _t("Без особых прав")));
    return box;
  }
  function state(a) {
    if (a.error) return ['err', _t("Не загрузился")];
    if (a.pending) return ['attn', a.enabled ? _t("Просит новые права") : _t("Ждёт разрешения")];
    return a.enabled ? ['on', _t("Включён")] : ['off', _t("Выключен")];
  }
  function toggle(a) {
    const sw = h('label', 'switch');
    const inp = h('input');
    inp.type = 'checkbox';
    inp.checked = !!a.enabled;
    inp.setAttribute('aria-label', a.name || a.id);
    inp.onchange = () => act('addons.set_enabled', { id: a.id, enabled: inp.checked });
    sw.append(inp, h('i'));
    return stop(sw);
  }
  function allowBtn(a) {
    const b = h('button', 'btn btn-primary', h('span', 'lbl', a.enabled ? _t("Новые права…") : _t("Разрешить…")));
    b.type = 'button';
    b.onclick = () => askPerms(a);
    return stop(b);
  }
  const SVG_SHIELD = '<svg class="mi" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true"><path d="M12 2.2 4.5 5v6.1c0 4.6 3.1 8.9 7.5 10.7 4.4-1.8 7.5-6.1 7.5-10.7V5L12 2.2Z"/></svg>';
  const letter = (a) => ([...String(a.name ? _t(a.name) : a.id).trim()][0] || '?').toUpperCase();
  function banner(a) {
    const b = h('div', 'plg-banner', icon(a));
    b.style.setProperty('--h', String(hueOf(a)));
    b.dataset.l = letter(a);
    b.setAttribute('aria-hidden', 'true');
    return b;
  }
  function flags(a, st, stText) {
    const [cls, txt] = a.error ? ['is-warn', _t("Ошибка")]
      : a.signature_error ? ['is-warn', _t("Подпись нарушена")]
      : [a.trust === 'community' ? '' : 'is-accent', TRUST[a.trust] || a.trust || ''];
    const t = h('span', `plg-flag ${cls}`.trim(), h('i'), txt);
    if (a.signature_error) t.title = _t("{0}. Файлы пакета изменены после подписи — он работает как «Сообщество».", [a.signature_error]);
    return h('div', 'plg-flags', t, a.wants_shell ? h('span', 'plg-flag is-accent', h('i'), _t("Оболочка")) : null, h('span', `plg-flag is-st-${st}`, h('i'), stText));
  }
  function permStat(a) {
    const ps = a.permissions || [];
    const s = h('span', `plg-stat${ps.length ? '' : ' is-safe'}${a.pending ? ' is-attn' : ''}`);
    s.innerHTML = SVG_SHIELD;
    s.append(ps.length ? _t("Права: {0}", [String(ps.length)]) : _t("Без особых прав"));
    if (ps.length) s.title = ps.map((p) => PERM[p.id]?.[0] || p.id).join(', ');
    return s;
  }
  function card(a, i) {
    const [st, stText] = state(a);
    const c = h('article', `plg-card is-${st}`);
    c.dataset.id = `addon.${a.id}`;
    c.style.setProperty('--i', String(i));
    const meta = a.error ? _t("Ошибка в пакете") : [a.author, a.version && `v${a.version}`].filter(Boolean).join(' · ');
    c.append(banner(a), flags(a, st, stText),
      h('div', 'plg-body', h('div', 'plg-name', a.name ? _t(a.name) : a.id), h('div', 'plg-meta', meta),
        h('p', `plg-desc${a.error ? ' is-error' : ''}`, a.error || (a.description && _t(a.description)) || _t("Автор не добавил описание."))));
    const foot = h('div', 'plg-foot');
    const ce = cat.find((e) => e.id === a.id);
    if (!a.error) foot.append(ce ? nums(ce) : permStat(a));
    foot.append(h('span', 'grow'));
    const u = !a.error && updFor(a.id);
    if (u) {
      const b = h('button', 'btn btn-primary', h('span', 'lbl', busy.has(key({ id: a.id, source_url: u.source_url })) ? _t("Обновление…") : _t("Обновить до v{0}", [u.version])));
      b.type = 'button';
      b.onclick = (ev) => { ev.stopPropagation(); updateOne(u); };
      foot.append(b);
    }
    if (a.error) {
      const del = h('button', 'btn btn-ghost', h('span', 'lbl', _t("Удалить")));
      del.type = 'button';
      let delT = 0;
      del.onclick = (ev) => {
        ev.stopPropagation();
        if (!delT) {
          del.classList.add('is-danger');
          del.querySelector('.lbl').textContent = _t("Точно удалить?");
          delT = setTimeout(() => {
            delT = 0;
            del.classList.remove('is-danger');
            del.querySelector('.lbl').textContent = _t("Удалить");
          }, 2600);
          return;
        }
        clearTimeout(delT); delT = 0;
        act('addons.uninstall', { id: a.id, delete_data: true });
      };
      const b = h('button', 'btn btn-ghost', h('span', 'lbl', _t("Открыть папку")));
      b.type = 'button';
      b.onclick = () => invoke('open_addons_folder').catch((e) => toast(String(e), { error: true }));
      foot.append(del, b);
    } else {
      if (active(a) && a.shell) {
        const sb = h('button', a.active_shell ? 'btn btn-ghost' : 'btn btn-primary',
          h('span', 'lbl', a.active_shell ? _t("Отключить оболочку") : _t("Включить оболочку")));
        sb.type = 'button';
        sb.onclick = (ev) => { ev.stopPropagation(); act('addons.shell.set', { id: a.active_shell ? '' : a.id }); };
        foot.append(sb);
      }
      foot.append(a.pending ? allowBtn(a) : toggle(a));
    }
    c.append(foot);
    if (!a.error) {
      c.tabIndex = 0;
      c.onclick = () => openDetail(a.id);
      c.onkeydown = (e) => { if ((e.key === 'Enter' || e.key === ' ') && e.target === c) { e.preventDefault(); openDetail(a.id); } };
    }
    return c;
  }
  // ---------------------------------------------------------------- developer mode
  const clock = (ms) => new Date(ms).toLocaleTimeString();
  const devLogLine = (l) => h('div', `plg-dev-line is-${l.level}`, h('time', null, clock(l.t)), h('b', null, l.who), h('span', null, l.text));
  function devLogPush(who, level, text) {
    if (!devMode) return;
    const entry = { t: Date.now(), who: String(who || ''), level: ['log', 'info', 'warn', 'error'].includes(level) ? level : 'log', text: String(text).slice(0, 600) };
    devLog.push(entry);
    if (devLog.length > 200) devLog.splice(0, devLog.length - 200);
    if (tab !== 'dev') return;
    // Append only to the log node so live console output never resets typed inputs or focus.
    const log = document.getElementById('plg-dev-log');
    if (log) {
      log.append(devLogLine(entry));
      while (log.children.length > 100) log.firstElementChild?.remove();
      log.scrollTop = log.scrollHeight;
    } else {
      renderDev();
    }
  }
  // Looks at the linked folders (the core re-syncs what changed); when a copy was refreshed the
  // plugin list and its frames are rebuilt, so the change shows up without any click.
  async function devPoll(force) {
    if (!devMode || devPolling || (!force && document.visibilityState === 'hidden') || (!force && !dev.length && tab !== 'dev')) return;
    devPolling = true;
    try {
      const st = (await call('addons.dev_state')) || [];
      let refreshed = false;
      for (const s of st) {
        const seen = devSeen.get(s.path);
        if (seen && seen.rev !== s.rev) { refreshed = true; devLogPush(s.name || s.id, 'info', `${_t("Обновлено")} #${s.rev}`); }
        if (s.error && (!seen || seen.error !== s.error)) devLogPush(s.name || s.id || s.path, 'error', s.error);
        devSeen.set(s.path, { rev: s.rev, error: s.error || '' });
      }
      const changed = JSON.stringify(st) !== JSON.stringify(dev);
      dev = st;
      if (refreshed) { try { list = (await call('addons.list')) || list; } catch { /* keep the old list */ } render(); mount(); }
      else if (changed) renderDev();
    } catch { dev = []; } // dev mode was switched off meanwhile
    devPolling = false;
  }
  function setDev(on) {
    devMode = !!on;
    clearInterval(devTimer);
    devTimer = null;
    if (devMode) { devTimer = setInterval(() => devPoll(false), 1000); devPoll(true); }
    else { dev = []; devLog = []; devSeen.clear(); }
    render();
  }
  async function devAfter(p) {
    try { dev = await p; list = (await call('addons.list')) || list; for (const s of dev) devSeen.set(s.path, { rev: s.rev, error: s.error || '' }); render(); mount(); }
    catch (e) { toast(_tr(String(e)), { error: true }); }
  }
  async function devLinkFolder() {
    const p = await invoke('pick_folder', { title: _t("Папка с плагином") }).catch(() => null);
    if (p) await devAfter(call('addons.dev_link', { path: p }));
  }
  async function devNewPlugin() {
    const name = devDraft.name.trim(), id = devDraft.id.trim() || name.toLowerCase().replace(/[^a-z0-9]+/g, '-').replace(/^-+|-+$/g, '');
    if (!name || !id) { toast(_t("Введите название и идентификатор (a-z, 0-9, «-»)"), { error: true }); return; }
    const parent = await invoke('pick_folder', { title: _t("Где создать папку плагина") }).catch(() => null);
    if (!parent) return;
    await devAfter(call('addons.dev_new', { parent, id, name }));
    devDraft = { name: '', id: '' };
  }
  function renderDev() {
    const box = document.getElementById('plg-dev');
    if (!box) return;
    box.hidden = tab !== 'dev';
    if (tab !== 'dev') return;
    const btn = (cls, label, fn) => { const b = h('button', cls, h('span', 'lbl', label)); b.type = 'button'; b.onclick = fn; return b; };
    const field = (key, ph) => {
      const i = h('input', 'plg-src-input'); i.type = 'text'; i.maxLength = 60; i.spellcheck = false; i.placeholder = ph; i.value = devDraft[key];
      i.oninput = () => { devDraft[key] = i.value; }; return i;
    };
    const rows = dev.map((s) => {
      const status = s.error ? h('span', 'plg-dev-err', s.error) : h('span', 'plg-dev-ok', `${_t("Синхронизировано")} ${clock(s.synced_at * 1000)} · #${s.rev}`);
      return h('div', 'plg-dev-row', h('div', 'plg-dev-info', h('b', null, s.name || s.id || _t("(не прочитано)")), h('small', null, s.path), status),
        btn('btn btn-ghost', _t("Открыть папку"), () => invoke('open_dev_folder', { path: s.path }).catch((e) => toast(String(e), { error: true }))),
        btn('btn btn-ghost', _t("Отключить"), () => devAfter(call('addons.dev_unlink', { path: s.path }))));
    });
    const log = h('div', 'plg-dev-log');
    log.id = 'plg-dev-log';
    for (const l of devLog.slice(-100)) log.append(devLogLine(l));
    log.scrollTop = log.scrollHeight;
    box.replaceChildren(
      h('div', 'plg-sources', h('b', null, _t("Режим разработчика")),
        h('p', 'plg-src-hint', _t("Подключите папку с плагином: лаунчер следит за ней и обновляет установленную копию сразу после изменения файлов. Плагин нужно включить и выдать ему права вручную, как обычно.")),
        h('div', 'plg-src-add', btn('btn btn-primary', _t("Подключить папку…"), devLinkFolder)),
        h('div', 'plg-src-add', field('name', _t("Название нового плагина")), field('id', _t("идентификатор (необязательно)")), btn('btn btn-ghost', _t("Создать плагин…"), devNewPlugin))),
      ...(rows.length ? rows : [h('p', 'plg-src-hint', _t("Папок пока нет."))]),
      h('div', 'plg-sources', h('b', null, _t("Журнал плагинов")),
        h('p', 'plg-src-hint', _t("Ошибки и сообщения консоли плагинов, а также обновления копий.")), log,
        btn('btn btn-ghost', _t("Очистить"), () => { devLog = []; renderDev(); })));
  }
  function updatesBanner() {
    const b = h('button', 'btn btn-primary', h('span', 'lbl', ups.length > 1 ? _t("Обновить всё") : _t("Обновить")));
    b.type = 'button';
    b.onclick = updateAll;
    return h('div', 'plg-updates', h('b', null, _t("Доступны обновления: {0}", [String(ups.length)])),
      h('span', 'plg-updates-list', ups.map((u) => `${u.name || u.id} ${u.have} → ${u.version}`).join(' · ')), h('span', 'grow'), b);
  }
  function emptyState() {
    const b = h('button', 'btn btn-primary', h('span', 'lbl', _t("Открыть каталог")));
    b.type = 'button';
    b.onclick = () => setTab('catalog');
    return h('div', 'plg-empty', h('h3', null, _t("Плагинов пока нет")), b);
  }
  function noneState() {
    const b = h('button', 'btn btn-ghost', h('span', 'lbl', _t("Сбросить фильтр")));
    b.type = 'button';
    b.onclick = () => {
      filter = 'all'; query = '';
      const q = document.getElementById('plg-q');
      if (q) q.value = '';
      render();
    };
    return h('div', 'plg-none', h('b', null, _t("Ничего не нашлось")), h('p', null, _t("Попробуйте другое слово или сбросьте фильтр.")), b);
  }

  // ---------- Catalog: plugins/catalog.json of try-lane/lane, live numbers from GitHub ----------
  const SVG_DL = '<svg class="mi" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true"><path d="M12 3a1 1 0 0 1 1 1v9.59l3.3-3.3a1 1 0 1 1 1.4 1.42l-5 5a1 1 0 0 1-1.4 0l-5-5a1 1 0 1 1 1.4-1.42l3.3 3.3V4a1 1 0 0 1 1-1ZM5 19a1 1 0 1 0 0 2h14a1 1 0 1 0 0-2H5Z"/></svg>';
  const SVG_HEART = '<svg class="mi" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true"><path d="M12 20.7 10.6 19.4C5.4 14.7 2 11.6 2 7.8 2 4.7 4.4 2.3 7.5 2.3c1.7 0 3.4.8 4.5 2.1 1.1-1.3 2.8-2.1 4.5-2.1 3.1 0 5.5 2.4 5.5 5.5 0 3.8-3.4 6.9-8.6 11.6L12 20.7Z"/></svg>';
  const fmtN = (n) => (n >= 1e6 ? _t("{0} млн", [(n / 1e6).toFixed(n >= 1e7 ? 0 : 1)]) : n >= 1e3 ? _t("{0} тыс", [Math.round(n / 1e3)]) : String(n));
  // Updates come from the core (`addons.updates`): it knows which source a plugin came from and
  // compares versions properly. A source's plugin is only ever updated from that same source.
  const updFor = (id) => ups.find((u) => u.id === id);
  async function checkUpdates(refresh) {
    try { ups = (await call('addons.updates', { refresh: !!refresh })) || []; } catch { ups = []; }
    render();
  }
  async function updateOne(u) {
    await installFrom({ id: u.id, source_url: u.source_url || '' });
    await checkUpdates(false);
  }
  async function updateAll() {
    for (const u of [...ups]) await installFrom({ id: u.id, source_url: u.source_url || '' });
    await checkUpdates(false);
  }
  function nums(e) {
    const dl = h('span', 'plg-num');
    dl.innerHTML = SVG_DL;
    dl.append(fmtN(e.downloads || 0));
    dl.title = _t("Скачиваний: {0}", [String(e.downloads || 0)]);
    const like = h(e.like_url ? 'button' : 'span', 'plg-num is-like');
    like.innerHTML = SVG_HEART;
    like.append(fmtN(e.likes || 0));
    if (e.like_url) {
      like.type = 'button';
      like.dataset.tip = _t("Поставить лайк на GitHub");
      like.setAttribute('aria-label', _t("Поставить лайк на GitHub"));
      like.onclick = () => invoke('open_link', { url: e.like_url }).catch((x) => toast(String(x), { error: true }));
    }
    return stop(h('div', 'plg-nums', dl, like));
  }
  const key = (e) => `${e.id}|${e.source_url || ''}`;
  // Sources: the official catalog plus repositories the player added once. Anyone can publish one;
  // the launcher checks the archive, but only the official one is ours (hence the badge on each tile).
  function sourcesBar() {
    const chips = h('div', 'plg-src-chips');
    // A chip filters the list to its source; a second click shows everything again.
    const chip = (key, label, count, extra) => {
      const pick = h('button', 'plg-src-pick', h('b', null, label), h('small', null, String(count)));
      pick.type = 'button';
      pick.setAttribute('aria-pressed', String(srcFilter === key));
      pick.onclick = () => { srcFilter = srcFilter === key ? '' : key; renderCat(); };
      const c = h('span', `plg-src${srcFilter === key ? ' is-on' : ''}${extra?.error ? ' is-err' : ''}`, pick);
      if (extra?.error) c.title = _tr(extra.error);
      return c;
    };
    chips.append(chip('', _t("Все"), cat.length));
    for (const s of srcs) {
      const key = s.official ? 'official' : s.url;
      const c = chip(key, s.official ? 'Lane' : (s.name || s.url), s.count, s);
      if (!s.official) {
        const x = h('button', 'plg-src-x', '×');
        x.type = 'button';
        x.title = _t("Убрать источник");
        x.setAttribute('aria-label', _t("Убрать источник"));
        x.onclick = () => removeSource(s.url);
        c.append(x);
      }
      chips.append(c);
    }
    const input = h('input', 'plg-src-input');
    input.type = 'text';
    input.maxLength = 512;
    input.spellcheck = false;
    input.value = srcDraft;
    input.placeholder = _t("владелец/репозиторий или ссылка на список");
    input.oninput = () => { srcDraft = input.value; };
    const add = h('button', 'btn btn-ghost', h('span', 'lbl', _t("Добавить источник")));
    add.type = 'button';
    const go = () => { const v = input.value.trim(); if (v) addSource(v, add); };
    add.onclick = go;
    input.onkeydown = (ev) => { if (ev.key === 'Enter') { ev.preventDefault(); go(); } };
    return h('div', 'plg-sources', chips, h('div', 'plg-src-add', input, add),
      h('p', 'plg-src-hint', _t("Плагины из чужих источников мы не проверяем. Перед включением лаунчер покажет, какие права они просят.")));
  }
  async function addSource(v, btn) {
    btn.disabled = true;
    try { await call('addons.source_add', { input: v }); srcDraft = ''; await loadCat(true); toast(_t("Источник добавлен")); }
    catch (e) { toast(_tr(String(e)), { error: true }); }
    btn.disabled = false;
  }
  async function removeSource(url) {
    try { await call('addons.source_remove', { url }); await loadCat(true); }
    catch (e) { toast(_tr(String(e)), { error: true }); }
  }
  function catCard(e, i) {
    const official = e.official !== false;
    const have = list.find((a) => a.id === e.id);
    const upd = !!have && !have.error && ups.some((u) => u.id === e.id && (u.source_url || '') === (e.source_url || ''));
    const c = h('article', `plg-card is-cat${have ? ' is-have' : ''}`);
    c.style.setProperty('--i', String(i));
    const fl = [h('span', 'plg-flag is-accent', h('i'), official ? TRUST.official : TRUST.community)];
    if (e.kind === 'shell' || (Array.isArray(e.permissions) && e.permissions.includes('ui_shell'))) {
      fl.push(h('span', 'plg-flag is-accent', h('i'), _t("Оболочка")));
    }
    if (have) fl.push(upd ? h('span', 'plg-flag is-st-attn', h('i'), _t("Есть обновление")) : h('span', 'plg-flag is-st-on', h('i'), _t("Установлен")));
    const meta = [e.author, e.version && `v${e.version}`, !official && e.source].filter(Boolean).join(' · ');
    c.append(banner(e), h('div', 'plg-flags', ...fl),
      h('div', 'plg-body', h('div', 'plg-name', _t(e.name)), h('div', 'plg-meta', meta), h('p', 'plg-desc', _t(e.description || ''))));
    const wait = busy.has(key(e));
    const b = h('button', `btn ${have && !upd ? 'btn-ghost' : 'btn-primary'}`, h('span', 'lbl',
      wait ? _t("Установка…") : upd ? _t("Обновить") : have ? _t("Открыть") : _t("Установить")));
    b.type = 'button';
    b.disabled = wait;
    b.onclick = () => (have && !upd ? (have.error ? setTab('installed') : openDetail(e.id)) : installFrom(e));
    const ps = Array.isArray(e.permissions) ? e.permissions : [];
    const pBadge = ps.length ? h('span', 'plg-stat') : null;
    if (pBadge) {
      pBadge.innerHTML = SVG_SHIELD;
      pBadge.append(h('span', null, _t("Права: {0}", [String(ps.length)])));
      pBadge.title = ps.map((p) => PERM[p]?.[0] || p).join(', ');
    }
    const left = official ? nums(e) : (pBadge || h('span'));
    c.append(h('div', 'plg-foot', left, official && pBadge ? pBadge : null, h('span', 'grow'), stop(b)));
    return c;
  }
  function themeCatCard(e, i) {
    const official = e.official !== false;
    const k = `theme|${key(e)}`;
    const wait = busy.has(k);
    const c = h('article', 'plg-card is-cat');
    c.style.setProperty('--i', String(i));
    const fl = [
      h('span', 'plg-flag is-accent', h('i'), _t("Тема")),
      h('span', 'plg-flag', h('i'), official ? TRUST.official : TRUST.community),
    ];
    const meta = [e.author, e.version && `v${e.version}`, !official && e.source].filter(Boolean).join(' · ');
    c.append(banner(e), h('div', 'plg-flags', ...fl),
      h('div', 'plg-body', h('div', 'plg-name', _t(e.name)), h('div', 'plg-meta', meta), h('p', 'plg-desc', _t(e.description || ''))));
    const b = h('button', 'btn btn-primary', h('span', 'lbl', wait ? _t("Установка…") : _t("Установить")));
    b.type = 'button';
    b.disabled = wait;
    b.onclick = async () => {
      if (busy.has(k)) return;
      busy.add(k); renderCat();
      try {
        await call('themes.install_from', { id: e.id, source: e.source_url || '' });
        if (typeof window.reloadThemes === 'function') await window.reloadThemes();
        toast(_t("Тема «{0}» установлена", [e.name]));
      } catch (err) { toast(_tr(String(err)), { error: true }); }
      busy.delete(k); renderCat();
    };
    c.append(h('div', 'plg-foot', h('span', 'plg-stat', e.style === 'bare' ? _t("Полная тема") : _t("Надстройка")), h('span', 'grow'), stop(b)));
    return c;
  }
  function renderCat() {
    const box = document.getElementById('plg-catalog');
    if (!box) return;
    box.hidden = tab !== 'catalog';
    if (tab !== 'catalog') return;
    if (!cat.length && !catThemes.length && (catSt === 'idle' || catSt === 'loading')) {
      box.replaceChildren(h('div', 'plg-none', h('b', null, _t("Загрузка…"))));
      return;
    }
    if (!cat.length && !catThemes.length && catSt === 'err') {
      const b = h('button', 'btn btn-ghost', h('span', 'lbl', _t("Повторить")));
      b.type = 'button';
      b.onclick = () => loadCat(true);
      box.replaceChildren(h('div', 'plg-none', h('b', null, _t("Каталог недоступен")), h('p', null, _tr(catErr)), b));
      return;
    }
    const ok = (e) => !query || [e.name, _t(e.name), e.id, e.description, _t(e.description || '')].filter(Boolean).join(' ').toLowerCase().includes(query);
    // The official catalog comes first; the sources follow in the order they were added.
    const rank = (e) => (e.official === false ? 1 : 0);
    const inSource = (e) => !srcFilter || (srcFilter === 'official' ? e.official !== false : e.source_url === srcFilter);
    const shown = cat.filter((e) => ok(e) && inSource(e)).sort((x, y) => rank(x) - rank(y));
    const shownThemes = catThemes.filter((e) => ok(e) && inSource(e)).sort((x, y) => rank(x) - rank(y));
    const cards = [...shown.map(catCard), ...shownThemes.map((e, i) => themeCatCard(e, shown.length + i))];
    box.replaceChildren(sourcesBar(), ...(cards.length ? cards : [noneState()]));
  }
  async function loadCat(refresh) {
    if (catSt === 'loading') return;
    catSt = 'loading';
    renderCat();
    try {
      const r = await call('addons.catalog', { refresh: !!refresh });
      cat = Array.isArray(r?.plugins) ? r.plugins : [];
      catThemes = Array.isArray(r?.themes) ? r.themes : [];
      srcs = Array.isArray(r?.sources) ? r.sources : [];
      checkUpdates(false);
      if (srcFilter && srcFilter !== 'official' && !srcs.some((s) => s.url === srcFilter)) srcFilter = ''; // that source is gone
      catSt = 'ok';
    } catch (e) {
      catErr = String(e);
      catSt = 'err';
      if (cat.length) toast(_tr(catErr), { error: true });
    }
    render();
  }
  async function installFrom(e) {
    const id = e.id, k = key(e);
    if (busy.has(k)) return;
    busy.add(k);
    renderCat();
    let ok = false;
    try { list = (await call('addons.install_from', { id, source: e.source_url || '' })) || list; ok = true; } catch (err) { toast(_tr(String(err)), { error: true }); }
    busy.delete(k);
    render();
    if (!ok) return;
    mount();
    const a = list.find((x) => x.id === id);
    if (a?.pending) askPerms(a); else toast(_t("Плагин установлен"));
  }
  function setTab(t) {
    tab = t === 'dev' && devMode ? 'dev' : t === 'installed' ? 'installed' : 'catalog';
    try { localStorage.setItem('lane.plg.tab', tab); } catch { /* no storage */ }
    if (tab === 'catalog' && catSt !== 'ok') loadCat(false);
    render();
  }
  function tabs(need) {
    document.querySelectorAll('#plg-tabs .plg-tab').forEach((b) => {
      const on = b.dataset.tab === tab;
      b.classList.toggle('is-on', on);
      b.setAttribute('aria-selected', String(on));
    });
    const n = document.getElementById('plg-count');
    if (n) { n.textContent = list.length ? String(list.length) : ''; n.classList.toggle('is-attn', !!need); }
  }

  function render() {
    const box = document.getElementById('addon-list');
    if (!box) return;
    const on = list.filter(active).length, need = list.filter(attn).length;
    if (filter === 'attn' && !need) filter = 'all';
    document.getElementById('plg-filter')?.replaceChildren(...FILTERS.filter(([k]) => k !== 'attn' || need).map(([k, t]) => {
      const b = h('button', `chip${filter === k ? ' is-on' : ''}${k === 'attn' ? ' is-attn' : ''}`, t, h('b', null, String(list.filter((a) => pass(k, a)).length)));
      b.type = 'button';
      b.setAttribute('aria-pressed', String(filter === k));
      b.onclick = () => { filter = k; render(); };
      return b;
    }));
    const bar = document.getElementById('plg-bar');
    if (bar) bar.hidden = tab !== 'installed' || !list.length;
    const shown = list.filter((a) => pass(filter, a) && match(a));
    const banner = ups.length && list.length ? [updatesBanner()] : [];
    box.replaceChildren(...banner, ...(!list.length ? [emptyState()] : shown.length ? shown.map(card) : [noneState()]));
    box.hidden = tab !== 'installed';
    const devTab = document.getElementById('plg-tab-dev');
    if (devTab) devTab.hidden = !devMode;
    if (!devMode && tab === 'dev') tab = 'catalog';
    renderDev();
    tabs(need);
    renderCat();
    if (detail && document.getElementById('dlg-plugin')?.hasAttribute('data-open')) fill();
  }

  // ---------- Plugin details ----------
  // Sign-in plugins that are installed but would show nothing yet: switched off, or waiting for approval of
  // their permissions. The accounts page says so and offers the way in (see renderProviderHints in app.js).
  function providerHints() {
    return list
      .filter((a) => a.provider && !a.error && (!a.enabled || a.pending))
      .map((a) => ({ id: a.id, label: a.provider, pending: !!(a.enabled && a.pending) }));
  }
  function reveal(id) { setTab('installed'); openDetail(id); }
  function openDetail(id) {
    detail = id;
    disarm();
    fill();
    window.FUI.closeDlg();
    window.FUI.openDlg('dlg-plugin');
  }
  let uninstallArmed = 0;
  function disarm() {
    clearTimeout(armed);
    armed = 0;
    clearTimeout(uninstallArmed);
    uninstallArmed = 0;
    const b = document.getElementById('plg-revoke');
    if (b) {
      b.classList.remove('is-danger');
      b.querySelector('.lbl').textContent = _t("Отозвать права");
    }
    const u = document.getElementById('plg-uninstall');
    if (u) {
      u.classList.remove('is-danger');
      u.querySelector('.lbl').textContent = _t("Удалить плагин");
    }
  }
  function fill() {
    const a = list.find((x) => x.id === detail);
    const body = document.getElementById('plg-dlg-body');
    if (!body) return;
    if (!a || a.error) { window.FUI.closeDlg(); return; }
    const meta = [a.version && `v${a.version}`, a.author].filter(Boolean).join(' · ');
    const [st, stText] = state(a);
    const head = h('div', 'plg-dh', icon(a, 'is-big'),
      h('div', 'plg-who', h('h2', null, a.name ? _t(a.name) : a.id),
        h('div', 'plg-meta', trustBadge(a), meta ? h('span', null, meta) : null, h('span', `plg-state is-${st}`, h('i'), stText))),
      a.pending ? null : toggle(a));
    const parts = [head, h('p', 'plg-ddesc', (a.description && _t(a.description)) || _t("Автор не добавил описание."))];
    if (a.signature_error) parts.push(h('p', 'ap-warn', _t("Подпись нарушена: файлы плагина изменены после проверки.")));
    const rows = (a.permissions || []).map((p) => {
      const [label, desc, risky] = PERM[p.id] || [p.id, ''];
      const [k, t] = p.granted ? ['ok', _t("Разрешено")] : p.declined ? ['no', _t("Не разрешено")] : ['new', _t("Ждёт решения")];
      const extra = p.id === 'network' && a.hosts?.length ? ` ${a.hosts.join(', ')}` : '';
      return h('div', `plg-prow${risky ? ' is-risky' : ''}`, h('div', 'grow', h('div', 't', label), h('div', 's', desc + extra)), h('span', `plg-pst is-${k}`, t));
    });
    parts.push(h('div', 'plg-sec', h('h3', null, _t("Права")),
      rows.length ? h('div', 'plg-plist', ...rows) : h('div', 'hint', _t("Плагину не нужны особые права."))));
    if (a.settings?.length) {
      const vals = a.setting_values || {};
      const saveSetting = async (sid, val) => {
        try {
          const next = await call('addons.settings.set', { id: a.id, values: { [sid]: val } });
          a.setting_values = next;
          document.querySelectorAll(`iframe.addon-frame[data-addon="${CSS.escape(a.id)}"]`).forEach((f) => {
            f.contentWindow?.postMessage({ lane: 1, type: 'event', name: 'settings.changed', data: next }, '*');
          });
        } catch (err) { toast(_tr(String(err)), { error: true }); }
      };
      const srows = a.settings.map((s) => {
        const curV = s.id in vals ? vals[s.id] : s.default;
        const info = h('div', 'grow', h('div', 't', _t(s.label)), s.description ? h('div', 's', _t(s.description)) : null);
        if (s.type === 'toggle') {
          const sw = h('label', 'switch');
          const inp = h('input');
          inp.type = 'checkbox';
          inp.checked = !!curV;
          inp.onchange = () => saveSetting(s.id, inp.checked);
          sw.append(inp, h('i'));
          return h('div', 'plg-srow', info, sw);
        }
        if (s.type === 'number') {
          const valEl = h('span', 'plg-snum', `${curV}${s.unit || ''}`);
          const inp = h('input', 'range');
          inp.type = 'range';
          inp.min = String(s.min); inp.max = String(s.max); inp.step = String(s.step || 1); inp.value = String(curV);
          inp.oninput = () => { valEl.textContent = `${inp.value}${s.unit || ''}`; };
          inp.onchange = () => saveSetting(s.id, Number(inp.value));
          return h('div', 'plg-srow', info, valEl, inp);
        }
        if (s.type === 'select') {
          const sel = h('select', 'field plg-sctl');
          for (const ch of s.choices || []) {
            const opt = h('option', null, _t(ch.label));
            opt.value = ch.value;
            if (String(curV) === ch.value) opt.selected = true;
            sel.append(opt);
          }
          sel.onchange = () => saveSetting(s.id, sel.value);
          return h('div', 'plg-srow', info, sel);
        }
        const inp = h('input', 'field plg-sctl');
        inp.type = s.secret ? 'password' : 'text';
        inp.maxLength = 500;
        inp.value = String(curV ?? '');
        if (s.placeholder) inp.placeholder = _t(s.placeholder);
        inp.onchange = () => saveSetting(s.id, inp.value);
        return h('div', 'plg-srow', info, inp);
      });
      parts.push(h('div', 'plg-sec', h('h3', null, _t("Настройки")), h('div', 'plg-slist', ...srows)));
    }
    if (a.places?.length) {
      parts.push(h('div', 'plg-sec', h('h3', null, _t("Где работает")),
        h('div', 'plg-where', ...a.places.map((p) => h('span', 'plg-wchip', PLACE[p] || p)))));
    }
    if (active(a) && a.shell) {
      const sb = h('button', a.active_shell ? 'btn btn-ghost' : 'btn btn-primary',
        h('span', 'lbl', a.active_shell ? _t("Отключить оболочку") : _t("Включить оболочку")));
      sb.type = 'button';
      sb.onclick = () => { window.FUI.closeDlg(); act('addons.shell.set', { id: a.active_shell ? '' : a.id }); };
      parts.push(h('div', 'plg-sec', h('h3', null, _t("Полная оболочка")),
        h('p', 'plg-src-hint', _t("Заменяет весь интерфейс и взаимодействие лаунчера на свой экран. Всегда можно выйти через Ctrl+K, Ctrl+, или меню в трее.")),
        sb));
    }
    if (active(a) && a.pages?.length) {
      parts.push(h('div', 'plg-sec', h('h3', null, _t("Вкладки")), h('div', 'plg-pages', ...a.pages.map((p) => {
        const b = h('button', 'btn', h('span', 'lbl', p.title));
        b.type = 'button';
        b.onclick = () => { window.FUI.closeDlg(); openPage(a.id, p.id); };
        return b;
      }))));
    }
    parts.push(h('div', 'plg-id', a.id));
    body.replaceChildren(...parts);
    const pb = document.getElementById('plg-perms');
    if (pb) {
      pb.hidden = !a.permissions?.length;
      pb.querySelector('.lbl').textContent = a.pending ? (a.enabled ? _t("Новые права…") : _t("Разрешить…")) : _t("Права…");
    }
  }
  async function install() {
    try {
      const r = await invoke('pick_addon');
      if (!r) return;
      list = r;
      setTab('installed');
      mount();
      toast(_t("Плагин установлен. Разрешите его права, чтобы включить."));
    } catch (e) { toast(String(e), { error: true }); }
  }

  async function act(name, args) {
    try { list = (await call(name, args)) || []; } catch (e) { toast(String(e), { error: true }); }
    render();
    mount();
  }

  async function start() {
    try { list = (await call('addons.list')) || []; } catch { list = []; }
    try { setDev(!!(await call('settings.get'))?.developer_mode); } catch { /* dev mode stays off */ }
    render();
    mount();
    checkUpdates(false); // quietly: a failure (offline) just means no banner
    document.querySelector('#addon-folder')?.addEventListener('click', () => invoke('open_addons_folder').catch((e) => toast(String(e), { error: true })));
    document.querySelector('#addon-install')?.addEventListener('click', install);
    document.getElementById('plg-q')?.addEventListener('input', (e) => { query = e.target.value.trim().toLowerCase(); render(); });
    document.getElementById('plg-perms')?.addEventListener('click', () => {
      const a = list.find((x) => x.id === detail);
      if (a) askPerms(a);
    });
    document.getElementById('plg-revoke')?.addEventListener('click', (e) => {
      const b = e.currentTarget;
      if (!armed) {
        b.classList.add('is-danger');
        b.querySelector('.lbl').textContent = _t("Точно отозвать?");
        armed = setTimeout(disarm, 2600);
        return;
      }
      const id = detail;
      disarm();
      window.FUI.closeDlg();
      act('addons.revoke', { id });
    });
    document.getElementById('plg-uninstall')?.addEventListener('click', (e) => {
      const b = e.currentTarget;
      if (!uninstallArmed) {
        b.classList.add('is-danger');
        b.querySelector('.lbl').textContent = _t("Точно удалить?");
        uninstallArmed = setTimeout(disarm, 2600);
        return;
      }
      const id = detail;
      disarm();
      window.FUI.closeDlg();
      act('addons.uninstall', { id, delete_data: true });
    });
    document.addEventListener('visibilitychange', () => { if (document.visibilityState !== 'hidden' && devMode) devPoll(true); });
    window.__TAURI__?.event?.listen?.('lane:escape', (ev) => {
      const what = String(ev?.payload || '');
      if (what === 'settings') openNativeFromShell('settings');
      else if (what === 'themes') openNativeFromShell('themes');
      else if (what === 'reset') resetInterface();
    })?.catch?.(() => {});
    document.querySelector('#addon-reload')?.addEventListener('click', () => { act('addons.list'); loadCat(true); checkUpdates(true); });
    document.querySelectorAll('#plg-tabs .plg-tab').forEach((b) => b.addEventListener('click', () => setTab(b.dataset.tab)));
    document.getElementById('dlg-addon-perms')?.addEventListener('submit', (e) => {
      e.preventDefault();
      const permissions = [...document.querySelectorAll('#ap-list input:checked')].map((x) => x.value);
      window.FUI.closeDlg();
      if (asking) act('addons.approve', { id: asking, permissions });
    });
    const promptDlg = document.getElementById('dlg-addon-prompt');
    if (promptDlg) {
      promptDlg.addEventListener('submit', (e) => {
        e.preventDefault();
        const val = document.getElementById('aprm-val')?.value ?? '';
        const fn = promptWait; promptWait = null;
        window.FUI.closeDlg();
        fn?.(val);
      });
      promptDlg.addEventListener('dialog:close', () => {
        if (promptWait) { const fn = promptWait; promptWait = null; fn(null); }
      });
    }
  }

  // Theme switched live: tell running addons.
  const retheme = () => document.querySelectorAll('iframe.addon-frame').forEach((f) => f.contentWindow?.postMessage(themeMsg(), '*'));
  window.FAddons = Object.freeze({ providerHints, reveal, setDev, start, mount, retheme, emit, shown, openPage, buttons, commands, instance, openEscapeMenu, resetInterface });
})();