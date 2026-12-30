// Mounting of theme templates (ui/themes.js) against the real ui/index.html, in jsdom.
// Run: npm i --no-save jsdom && node scripts/ui-mount-test.js   (exits 1 on any FAIL)
const { JSDOM } = require('jsdom'); const fs = require('fs'); const path = require('path');
const UI = path.join(__dirname, '..', 'ui');
let html=fs.readFileSync(path.join(UI, 'index.html'), 'utf8').replace(/<script[\s\S]*?<\/script>/g,'');
const dom=new JSDOM(html,{runScripts:'outside-only',url:'http://localhost/'});
const w=dom.window; w.CSS={escape:s=>String(s).replace(/["\\]/g,'\\$&')};
w.eval(fs.readFileSync(path.join(UI, 'themes.js'), 'utf8'));
const d=w.document, ok=(c,m)=>{console.log((c?'ok  ':'FAIL')+' '+m); if(!c) process.exitCode=1;};
const app=d.getElementById('app');
// 1. shell without main is refused and leaves the DOM alone
const before=app.children.length;
ok(w.FTheme.mount('t','shell','<div data-use="rail"></div>')===false,'shell without main refused');
ok(app.children.length===before && !app.dataset.themed,'DOM untouched after refusal');
// 2. shell with main: topbar above main inside a wrapper, rail dropped into the hidden spare
ok(w.FTheme.mount('t','shell','<div id="wrap"><div data-use="main"></div><div data-use="topbar"></div></div>')===true,'shell mounted');
const wrap=d.getElementById('wrap');
ok(wrap && wrap.firstElementChild.dataset.id==='main' && wrap.lastElementChild.dataset.id==='topbar','main then topbar inside the theme wrapper');
ok(app.querySelector('.theme-spare [data-id="rail"]'),'unused rail is in the hidden spare');
ok(d.querySelector('.view[data-id="view.settings"]') && wrap.contains(d.querySelector('.view[data-id="view.settings"]')),'settings view still inside main');
ok(!!d.getElementById('rail-list') && !!d.getElementById('account-btn'),'ids used by app.js still exist');
// 3. settings rebuilt: nav + main + one loose card
const ok3=w.FTheme.mount('t','view.settings','<h1>Мои настройки</h1><div class="x" data-use="settings.sections"></div><div data-use="settings.main"></div><div class="loose" data-use="settings.security.confirm"></div>');
const sec=d.querySelector('.view[data-id="view.settings"]');
ok(ok3 && sec.dataset.themed==='t','settings template mounted');
ok(sec.querySelector('.x#set-seg, .x[data-id="settings.sections"]') || sec.querySelector('[data-id="settings.sections"]'),'settings.sections placed');
ok(sec.querySelector('#set-main [data-id="settings.pane.look"]'),'panes stay inside settings.main');
const card=sec.querySelector('[data-id="settings.security.confirm"]');
ok(card && !card.closest('#set-main') && card.querySelector('#sec-confirm'),'single card taken out of settings.main, keeps its switch');
ok(!sec.querySelector('.theme-spare [data-id="settings.main"]'),'used pieces are not left in the spare');
// 4. every theme-written node is marked, built-ins are not
ok(sec.querySelector('h1').hasAttribute('data-from-theme'),'theme node marked data-from-theme');
ok(d.getElementById('sec-confirm').closest('[data-id="settings.security.confirm"]'), 'card wrapper keeps switch');
ok(!d.getElementById('sec-confirm').hasAttribute('data-from-theme'),'built-in switch itself is not marked as theme');
// 5. a data-action in a theme node is marked for theme rights
w.FTheme.mount('t','view.home','<button data-action="game.launch" id="b">x</button>');
ok(d.getElementById('b').hasAttribute('data-from-theme'),'theme button gets theme rights marker');

// 6. Theme style:bare/blank, controls, icons, strings i18n, options, behavior, data-bind & <template>
const decorLinks = [...d.querySelectorAll('link[data-lane-decor]')];
const skinLinks = [...d.querySelectorAll('link[data-lane-skin]')];
ok(decorLinks.length >= 5, 'index.html marks decorative sheets with data-lane-decor');
ok(skinLinks.length >= 5, 'index.html marks component/screen skin sheets with data-lane-skin');
w.FTheme.apply({
  id: 'prism-classic', base: 'dark', style: 'bare',
  behavior: {
    instance_click: 'select', instance_dblclick: 'launch', window_controls: 'macos',
    modal_views: ['settings'],
    controls: { switch: 'checkbox', seg: 'tabs', group: 'fieldset' },
  },
  icons: { 'settings.nav.look': 'ico/look.svg' },
  strings: {
    en: { 'opt.size': 'Icon size', 'btn.ok': 'OK', 'tip.ok': 'Close dialog' },
    ru: { 'opt.size': 'Размер иконок', 'btn.ok': 'ОК', 'tip.ok': 'Закрыть окно' },
  },
  tokens: { '--accent': '#3c7dd9' },
  options: [
    { id: 'icon_size', type: 'range', label: 'opt.size', min: 48, max: 96, step: 4, default: 68, unit: 'px', css_var: '--prism-icon' },
    { id: 'compact', type: 'toggle', label: 'Compact', default: false, attr: 'compact' },
  ],
  option_values: { icon_size: 80, compact: true },
  css: [],
});
ok(decorLinks.every((l) => l.disabled === true), 'style:bare disables decorative stylesheets');
ok(skinLinks.every((l) => l.disabled === false), 'style:bare keeps data-lane-skin stylesheets enabled');
ok(d.documentElement.dataset.winCtl === 'macos', 'behavior.window_controls sets data-win-ctl');
ok(d.documentElement.dataset.ctlSwitch === 'checkbox', 'behavior.controls.switch sets data-ctl-switch');
ok(d.documentElement.dataset.ctlSeg === 'tabs', 'behavior.controls.seg sets data-ctl-seg');
ok(d.documentElement.dataset.ctlGroup === 'fieldset', 'behavior.controls.group sets data-ctl-group');
ok(d.documentElement.style.getPropertyValue('--prism-icon') === '80px', 'range option sets CSS var with unit');
ok(d.documentElement.getAttribute('data-opt-compact') === 'on', 'toggle option sets data-opt-* attribute');
const navLook = d.querySelector('[data-id="settings.nav.look"]');
ok(navLook && navLook.dataset.hasThemeIco === '1' && !!navLook.querySelector('img.theme-ico'), 'icons replaces built-in [data-id] icon with img.theme-ico');
d.documentElement.lang = 'en';
ok(w.FTheme.t('opt.size') === 'Icon size', 'FTheme.t resolves en locale');
d.documentElement.lang = 'ru';
ok(w.FTheme.t('opt.size') === 'Размер иконок', 'FTheme.t resolves ru locale');

// style:blank disables BOTH data-lane-decor and data-lane-skin
w.FTheme.apply({ id: 'blank-skin', base: 'dark', style: 'blank', behavior: {}, tokens: {}, css: [] });
ok(decorLinks.every((l) => l.disabled === true) && skinLinks.every((l) => l.disabled === true), 'style:blank disables both decor and skin stylesheets');
ok(!navLook.querySelector('img.theme-ico') && !navLook.dataset.hasThemeIco, 'switching themes cleans up injected .theme-ico');

// Restore extend + strings for template binding tests
w.FTheme.apply({
  id: 't2', base: 'dark', style: 'extend',
  strings: {
    en: { 'btn.ok': 'OK', 'tip.ok': 'Close dialog' },
    ru: { 'btn.ok': 'ОК', 'tip.ok': 'Закрыть окно' },
  },
  tokens: {}, css: [],
});
ok(decorLinks.every((l) => l.disabled === false) && skinLinks.every((l) => l.disabled === false), 'style:extend re-enables all stylesheets');

// 7. Sanitization inside <template> + renderTemplate + syncBind + data-t localization
d.documentElement.lang = 'en';
w.FTheme.mount('t2', 'view.home',
  '<div id="b-name" data-bind="selected.name"></div><div id="b-run" data-bind-if="selected.running"></div>' +
  '<button id="b-ok" data-t="btn.ok" data-t-tip="tip.ok">ОК</button>' +
  '<template data-tpl="instance.card"><button class="tcard" onclick="alert(1)"><script>evil()</script><span data-bind="item.name"></span><em data-t="btn.ok"></em><i data-bind-bg="item.icon"></i></button></template>');
w.FTheme.syncBind({ 'selected.name': 'SMP 1.21', 'selected.running': false });
ok(d.getElementById('b-name').textContent === 'SMP 1.21', 'data-bind populates textContent');
ok(d.getElementById('b-run').hidden === true, 'data-bind-if hides when falsy');
ok(d.getElementById('b-ok').textContent === 'OK' && d.getElementById('b-ok').getAttribute('data-tip') === 'Close dialog', 'data-t and data-t-tip localize theme markup on mount');
const tplCard = w.FTheme.renderTemplate('instance.card', { 'item.name': 'Fabric Pack', 'item.icon': 'covers/forest.jpg' });
ok(tplCard && !tplCard.hasAttribute('onclick') && !tplCard.querySelector('script'), '<template> strips script tags and on* handlers');
ok(tplCard && tplCard.querySelector('span').textContent === 'Fabric Pack', 'renderTemplate binds item.name');
ok(tplCard && tplCard.querySelector('em').textContent === 'OK', 'renderTemplate localizes data-t inside template');
ok(tplCard && tplCard.querySelector('i').style.backgroundImage.includes('covers/forest.jpg'), 'renderTemplate binds safe item.icon');

// 8. Reference themes (prism-classic & macos-finder) mount cleanly on fresh index.html
for (const tid of ['prism-classic', 'macos-finder']) {
  const dom2 = new JSDOM(html, { runScripts: 'outside-only', url: 'http://localhost/' });
  const w2 = dom2.window; w2.CSS = { escape: (s) => String(s).replace(/["\\]/g, '\\$&') };
  w2.eval(fs.readFileSync(path.join(UI, 'themes.js'), 'utf8'));
  const tdir = path.join(__dirname, '..', 'docs', 'themes', tid);
  const manifest = JSON.parse(fs.readFileSync(path.join(tdir, 'theme.json'), 'utf8'));
  w2.document.documentElement.lang = 'en';
  w2.FTheme.apply(manifest);
  const sh = fs.readFileSync(path.join(tdir, 'shell.html'), 'utf8');
  const hm = fs.readFileSync(path.join(tdir, 'home.html'), 'utf8');
  ok(w2.FTheme.mount(tid, 'shell', sh) === true, `${tid}: shell.html mounts`);
  ok(w2.FTheme.mount(tid, 'view.home', hm) === true, `${tid}: home.html mounts`);
  if (manifest.templates['view.settings']) {
    const st = fs.readFileSync(path.join(tdir, manifest.templates['view.settings']), 'utf8');
    ok(w2.FTheme.mount(tid, 'view.settings', st) === true, `${tid}: settings.html mounts`);
  }
  ok(!!w2.document.getElementById('home-all') && !!w2.document.getElementById('account-btn'), `${tid}: core IDs preserved`);
  const sample = w2.FTheme.renderTemplate('instance.card', { 'item.name': 'Demo', 'item.meta': 'Fabric · 1.21.4', 'item.icon': 'covers/dawn.jpg', 'item.running': true });
  ok(!!sample && sample.textContent.includes('Demo'), `${tid}: instance.card template renders`);
}
