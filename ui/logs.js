// Logs tab: launcher output (current / previous launch) or the game's latest.log, followed live while
// the game runs. Search, levels, copy, wrap, clear. Offsets are byte-exact (CRLF-safe) and the DOM is
// capped: only the newest LIMIT matching lines are rendered, older ones come in on request.
(() => {
  const { $, toast } = FUI;
  const box = $('#tab-logs'), view = $('#log-view'), find = $('#log-find');
  const MAX = 5000, STEP = 1500;
  const enc = new TextEncoder();
  const bytes = (s) => enc.encode(s).length;
  // Each line keeps its raw byte length (`n`, incl. "\r\n" or "\n") so offsets never drift on Windows.
  let lines = [], head = 0, tail = 0, inst = null, timer = 0, seq = 0, level = 'all', q = '', stick = true, fresh = 0, running = false, exists = false;
  let file = 'output', limit = STEP, wrap = localStorage.getItem('lane.logWrap') !== '0';

  const visible = () => !box.hidden && S.view === 'instance' && document.visibilityState !== 'hidden';
  const kind = (t) => (/\b(ERROR|FATAL|SEVERE)\b|^\s+at |^Caused by:|Exception(:|$)/.test(t) ? 'error' : /\bWARN(ING)?\b/.test(t) ? 'warn' : '');
  // `atEnd`: the text may stop mid-line; that piece is left for the next read.
  function parse(text, atEnd) {
    const parts = text.split('\n');
    const last = parts.pop();
    const add = parts.map((raw) => { const t = raw.endsWith('\r') ? raw.slice(0, -1) : raw; return { t, k: kind(t), n: bytes(raw) + 1 }; });
    if (!atEnd && last) add.push({ t: last.replace(/\r$/, ''), k: kind(last), n: bytes(last) });
    return { add, cut: atEnd ? bytes(last) : 0 };
  }
  const size = (arr) => arr.reduce((s, l) => s + l.n, 0);
  const match = (l) => (level === 'all' || (level === 'warn' ? !!l.k : l.k === 'error')) && (!q || l.t.toLowerCase().includes(q));
  function hl(d, s) {
    if (!q) { d.append(s); return; }
    const low = s.toLowerCase();
    let i = 0, j;
    while ((j = low.indexOf(q, i)) !== -1) { d.append(s.slice(i, j), el('mark', {}, s.slice(j, j + q.length))); i = j + q.length; }
    d.append(s.slice(i));
  }
  function line(l, isNew) {
    const d = el('div', { class: `ll${l.k ? ` is-${l.k}` : ''}${isNew ? ' is-new' : ''}` });
    const m = /^(\[[0-9:.]+\])( ?\[[^\]]*\]:?)?/.exec(l.t);
    if (m) { d.append(el('span', { class: 'ts' }, m[1])); if (m[2]) d.append(el('span', { class: 'src' }, m[2])); }
    hl(d, m ? l.t.slice(m[0].length) : l.t);
    return d;
  }
  function moreBtn(label, fn) {
    const b = el('button', { class: 'btn btn-sm btn-ghost log-more', type: 'button' }, el('span', { class: 'lbl' }, label));
    b.addEventListener('click', () => fn(b));
    return b;
  }
  function render() {
    const shown = lines.filter(match);
    const frag = document.createDocumentFragment();
    const hiddenOld = shown.length - limit;
    if (shown.length) {
      if (hiddenOld > 0) frag.append(moreBtn(_t("Показать ещё"), () => { const h = view.scrollHeight, top = view.scrollTop; limit += STEP; stick = false; render(); view.scrollTop = view.scrollHeight - h + top; }));
      else if (head > 0) frag.append(moreBtn(_t("Показать раньше"), earlier));
      for (const l of hiddenOld > 0 ? shown.slice(-limit) : shown) frag.append(line(l));
    } else {
      const act = !lines.length && head > 0 ? moreBtn(_t("Показать раньше"), earlier) : null;
      frag.append(emptyState(ES_ICO.log, (!exists ? _t("Лог появится после первого запуска") : lines.length ? _t("Ничего не найдено") : _t("Лог пуст")), null, act));
    }
    view.replaceChildren(frag);
    $('#log-hits').textContent = q && lines.length ? String(shown.length) : '';
    if (stick) view.scrollTop = view.scrollHeight;
  }
  function append(add) {
    if (!add.length) return;
    lines.push(...add);
    const drop = lines.length - MAX;
    if (drop > 0) { head += size(lines.slice(0, drop)); lines.splice(0, drop); }
    const vis = add.filter(match);
    if (view.querySelector('.table-empty')) render();
    else if (vis.length) {
      const frag = document.createDocumentFragment();
      for (const l of vis) frag.append(line(l, true));
      view.append(frag);
      // Keep the DOM bounded during long sessions: trim the oldest rendered rows.
      const rows = view.querySelectorAll('.ll');
      const extra = rows.length - limit;
      for (let i = 0; i < extra; i++) rows[i].remove();
      if (extra > 0 && !view.querySelector('.log-more')) {
        view.prepend(moreBtn(_t("Показать ещё"), () => { const h = view.scrollHeight, top = view.scrollTop; limit += STEP; stick = false; render(); view.scrollTop = view.scrollHeight - h + top; }));
      }
    }
    if (stick) view.scrollTop = view.scrollHeight;
    else if (vis.length) { fresh += vis.length; $('#log-jump .t').textContent = `${fresh} ${fresh === 1 ? _t("новая строка") : _t("новых строк")}`; $('#log-jump').hidden = false; }
  }
  function setRunning(on) { running = !!on; $('#log-live').hidden = !running || file === 'prev'; }
  const schedule = () => { clearTimeout(timer); timer = visible() && file !== 'prev' ? setTimeout(poll, running ? 700 : 3000) : 0; };
  const req = (extra) => call('instances.log', { instance: inst ?? S.current, file, ...extra });

  async function load() {
    const id = S.current, my = ++seq;
    if (inst !== id) view.replaceChildren(...[0, 1, 2, 3, 4, 5].map((n) => el('div', { class: `ll sk w${n % 3}` })));
    const r = await call('instances.log', { instance: id, file }).catch(() => null);
    if (my !== seq) return;
    inst = id; stick = true; fresh = 0; limit = STEP; $('#log-jump').hidden = true;
    exists = !!r?.exists;
    const atEnd = !!r?.running && file !== 'prev';
    const { add, cut } = r ? parse(r.text, atEnd) : { add: [], cut: 0 };
    lines = add.slice(-MAX);
    head = r ? r.start + size(add.slice(0, add.length - lines.length)) : 0;
    tail = r ? r.end - cut : 0;
    setRunning(r?.running);
    render();
    schedule();
  }
  async function poll() {
    timer = 0;
    if (!visible() || inst !== S.current) return;
    const my = seq;
    const r = await req({ from: tail }).catch(() => null);
    if (my !== seq) return;
    if (r) {
      setRunning(r.running);
      if (r.reset || (!exists && r.exists)) { inst = null; load(); return; }
      // Only hold back a trailing partial line while the process is still writing.
      const atEnd = !!r.running && file !== 'prev';
      const { add, cut } = parse(r.text, atEnd);
      tail = r.end - cut;
      append(add);
    }
    schedule();
  }
  async function earlier(btn) {
    btn.dataset.state = 'loading';
    const my = seq;
    const r = await req({ before: head }).catch(() => null);
    if (my !== seq) return;
    if (!r) { btn.dataset.state = 'error'; return; }
    const h = view.scrollHeight, top = view.scrollTop;
    const older = parse(r.text, false).add;
    lines = older.concat(lines);
    head = r.start; stick = false; limit += older.length;
    render();
    view.scrollTop = view.scrollHeight - h + top;
  }

  view.classList.toggle('is-nowrap', !wrap);
  const wrapBtn = $('#log-wrap');
  wrapBtn?.setAttribute('aria-pressed', String(wrap));
  wrapBtn?.addEventListener('click', () => {
    wrap = !wrap;
    localStorage.setItem('lane.logWrap', wrap ? '1' : '0');
    wrapBtn.setAttribute('aria-pressed', String(wrap));
    view.classList.toggle('is-nowrap', !wrap);
  });
  // Clears the view only; the file on disk stays. New output keeps arriving.
  $('#log-clear')?.addEventListener('click', () => { lines = []; head = tail; limit = STEP; fresh = 0; $('#log-jump').hidden = true; stick = true; render(); });
  $('#log-file')?.addEventListener('change', (e) => { file = e.target.value || 'output'; inst = null; load(); });

  view.addEventListener('scroll', () => {
    stick = view.scrollHeight - view.scrollTop - view.clientHeight < 24;
    if (stick && fresh) { fresh = 0; $('#log-jump').hidden = true; }
  });
  $('#log-jump').addEventListener('click', () => { view.scrollTo({ top: view.scrollHeight, behavior: document.documentElement.dataset.motion === 'off' ? 'auto' : 'smooth' }); });
  let qt = 0;
  find.addEventListener('input', () => { clearTimeout(qt); qt = setTimeout(() => { q = find.value.trim().toLowerCase(); stick = true; limit = STEP; render(); }, 120); });
  find.addEventListener('keydown', (e) => { if (e.key === 'Escape' && find.value) { e.stopPropagation(); find.value = ''; q = ''; render(); } });
  $('#log-level').addEventListener('click', (e) => {
    const b = e.target.closest('[data-lv]');
    if (!b) return;
    $('#log-level').querySelectorAll('[data-lv]').forEach((x) => x.setAttribute('aria-selected', String(x === b)));
    level = b.dataset.lv; stick = true; limit = STEP; render();
  });
  $('#log-copy').addEventListener('click', async () => {
    const text = lines.filter(match).map((l) => l.t).join('\n');
    if (!text) return;
    try { await navigator.clipboard.writeText(text); toast(q || level !== 'all' ? _t("Найденные строки скопированы") : _t("Лог скопирован")); } catch (e) { toast(String(e), { error: true }); }
  });
  $('#log-folder').addEventListener('click', () => invoke('open_logs_folder', { instance: S.current }).catch((e) => toast(String(e), { error: true })));
  $('#ip-tabs').addEventListener('click', (e) => { if (e.target.closest('[data-tab="logs"]')) { if (inst !== S.current) load(); else { render(); schedule(); } } });
  // Live tail pauses while the window is hidden and catches up on return.
  document.addEventListener('visibilitychange', () => { if (document.visibilityState === 'hidden') { clearTimeout(timer); timer = 0; } else if (inst === S.current && visible()) poll(); });
  window.FLogs = { reset() { if (inst !== S.current) { inst = null; if (visible()) load(); } else if (!timer) schedule(); }, restart() { if (file === 'prev') { const s = $('#log-file'); if (s) s.value = 'output'; file = 'output'; } inst = null; if (visible()) load(); } };
})();
