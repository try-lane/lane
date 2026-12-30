'use strict';
// Theme Developer Mode: live hot-reload when editing a custom theme on disk,
// hover `data-id` inspector (copies `<div data-use="..."></div>`), and quick starter creator.
// Zero cost when Developer Mode is off.
(() => {
  let pollT = 0;
  let lastStamp = '';
  let lastErr = '';
  let inspecting = false;
  let boxEl = null;
  let tipEl = null;
  let lastHit = null;

  function syncDevRow() {
    const row = $('#theme-dev-row');
    if (row) row.hidden = !S.devMode;
    if (S.devMode) startWatch();
    else { stopWatch(); stopInspector(); }
  }

  function startWatch() {
    if (pollT) return;
    lastStamp = '';
    lastErr = '';
    pollT = setInterval(async () => {
      if (!S.devMode || document.hidden || !S.theme || S.theme.builtin) return;
      const r = await call('themes.stamp').catch(() => null);
      if (!r || r.id !== S.theme.id) return;
      if (r.error) {
        if (r.error !== lastErr) {
          lastErr = r.error;
          toast(_t("Ошибка темы: {0}", [r.error]), { error: true, ms: 5000 });
        }
        return;
      }
      lastErr = '';
      if (!r.stamp) return;
      if (!lastStamp) { lastStamp = r.stamp; return; }
      if (r.stamp === lastStamp) return;
      lastStamp = r.stamp;
      const cur = await call('themes.current').catch(() => null);
      if (!cur) return;
      const prevTpl = (S.theme.templates || []).join(',');
      const nextTpl = (cur.templates || []).join(',');
      S.theme = cur;
      if (prevTpl !== nextTpl || nextTpl.length > 0) {
        toast(_t("Шаблон темы обновлён — перезагружаю…"), { ms: 900 });
        setTimeout(() => location.reload(), 250);
        return;
      }
      await applyTheme(cur, false, r.stamp);
      window.FAddons?.retheme?.();
      toast(_t("Тема обновлена"), { ms: 1200 });
    }, 1200);
  }

  function stopWatch() {
    if (!pollT) return;
    clearInterval(pollT);
    pollT = 0;
  }

  // ---------- Hover `data-id` Inspector ----------
  function ensureOverlay() {
    if (boxEl) return;
    boxEl = document.createElement('div');
    boxEl.className = 'tdev-box';
    tipEl = document.createElement('div');
    tipEl.className = 'tdev-tip';
    document.body.append(boxEl, tipEl);
  }

  function moveInspector(e) {
    if (!inspecting) return;
    const hit = e.target?.closest?.('[data-id]');
    lastHit = hit || null;
    if (!hit) { boxEl.hidden = tipEl.hidden = true; return; }
    const r = hit.getBoundingClientRect();
    boxEl.hidden = tipEl.hidden = false;
    boxEl.style.transform = `translate(${Math.round(r.left)}px, ${Math.round(r.top)}px)`;
    boxEl.style.width = `${Math.round(r.width)}px`;
    boxEl.style.height = `${Math.round(r.height)}px`;
    const id = hit.getAttribute('data-id');
    tipEl.textContent = `data-id="${id}" · ${_t("клик — скопировать data-use")}`;
    const ty = Math.max(8, r.top > 34 ? r.top - 30 : r.bottom + 6);
    const tx = Math.max(8, Math.min(window.innerWidth - 320, r.left));
    tipEl.style.transform = `translate(${Math.round(tx)}px, ${Math.round(ty)}px)`;
  }

  function clickInspector(e) {
    if (!inspecting) return;
    e.preventDefault();
    e.stopPropagation();
    const hit = lastHit || e.target?.closest?.('[data-id]');
    if (hit) {
      const snippet = `<div data-use="${hit.getAttribute('data-id')}"></div>`;
      navigator.clipboard?.writeText?.(snippet).catch(() => {});
      toast(_t("Скопировано: {0}", [snippet]), { ms: 2000 });
    }
    stopInspector();
  }

  function keyInspector(e) {
    if (inspecting && e.key === 'Escape') {
      e.preventDefault();
      e.stopPropagation();
      stopInspector();
    }
  }

  function startInspector() {
    if (!S.devMode) return;
    ensureOverlay();
    inspecting = true;
    document.documentElement.setAttribute('data-tdev-inspect', 'on');
    addEventListener('pointermove', moveInspector, true);
    addEventListener('click', clickInspector, true);
    addEventListener('keydown', keyInspector, true);
    toast(_t("Инспектор data-id: наведите и кликните по элементу (Esc — выход)"), { ms: 2400 });
  }

  function stopInspector() {
    if (!inspecting) return;
    inspecting = false;
    lastHit = null;
    document.documentElement.removeAttribute('data-tdev-inspect');
    removeEventListener('pointermove', moveInspector, true);
    removeEventListener('click', clickInspector, true);
    removeEventListener('keydown', keyInspector, true);
    if (boxEl) boxEl.hidden = true;
    if (tipEl) tipEl.hidden = true;
  }

  $('#theme-dev-inspect')?.addEventListener('click', () => (inspecting ? stopInspector() : startInspector()));
  addEventListener('keydown', (e) => {
    if (S.devMode && (e.ctrlKey || e.metaKey) && e.shiftKey && e.code === 'KeyI') {
      e.preventDefault();
      inspecting ? stopInspector() : startInspector();
    }
  });

  // ---------- Starter theme creation ----------
  $('#theme-dev-new')?.addEventListener('click', () => {
    const inp = $('#tdev-name');
    if (inp) inp.value = '';
    FUI.openDlg('dlg-theme-new');
    requestAnimationFrame(() => inp?.focus());
  });
  $('#dlg-theme-new')?.addEventListener('submit', async (e) => {
    e.preventDefault();
    const name = $('#tdev-name')?.value?.trim();
    const kind = $('#tdev-kind')?.value || 'palette';
    if (!name) return;
    try {
      const res = await call('themes.create', { name, kind });
      FUI.closeDlg();
      if (res?.list) renderThemes(res.list, S.theme);
      toast(_t("Тема создана в папке themes/{0}", [res.id]));
      invoke('open_themes_folder').catch(() => {});
    } catch (err) { toast(String(err), { error: true }); }
  });

  document.addEventListener('look:change', syncDevRow);
  $('#dev-mode')?.addEventListener('change', () => setTimeout(syncDevRow, 150));
  window.FThemeDev = { sync: syncDevRow, inspect: startInspector };
})();
