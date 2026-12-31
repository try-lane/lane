'use strict';

const grid = document.getElementById('grid');
const status = document.getElementById('status');

// Custom frameless window controls (only available in `ui_shell` frames).
document.getElementById('drag').addEventListener('mousedown', (e) => {
  if (e.button === 0 && !e.target.closest('button')) lane.window.startDragging();
});
document.getElementById('w-min').onclick = () => lane.window.minimize();
document.getElementById('w-max').onclick = () => lane.window.toggleMaximize();
document.getElementById('w-close').onclick = () => lane.window.close();

// Delegate any screens you didn't build yourself straight to Lane's built-in UI.
document.getElementById('btn-create').onclick = () => lane.ui.openNative('create');
document.getElementById('btn-catalog').onclick = () => lane.ui.openNative('discover');
document.getElementById('btn-plugins').onclick = () => lane.ui.openNative('plugins');
document.getElementById('btn-settings').onclick = () => lane.ui.openNative('settings');
document.getElementById('btn-menu').onclick = () => lane.ui.openMenu();

async function refresh() {
  try {
    const items = (await lane.call('instances.list')) || [];
    if (!items.length) {
      grid.innerHTML = '<div class="empty">No instances yet. Click "+ New" to create one.</div>';
      return;
    }
    grid.replaceChildren(...items.map((inst) => {
      const card = document.createElement('div');
      card.className = 'card';

      const top = document.createElement('div');
      top.className = 'card-top';
      const ico = document.createElement('img');
      ico.className = 'card-ico';
      ico.alt = '';
      ico.src = lane.artUrl(inst.id, 'icon');
      ico.onerror = () => { ico.style.visibility = 'hidden'; };

      const info = document.createElement('div');
      const name = document.createElement('div');
      name.className = 'card-name';
      name.textContent = inst.name;
      const meta = document.createElement('div');
      meta.className = 'card-meta';
      meta.textContent = `${inst.version} · ${inst.loader || 'vanilla'}`;
      info.append(name, meta);
      top.append(ico, info);

      const actions = document.createElement('div');
      actions.className = 'card-actions';
      const play = document.createElement('button');
      play.type = 'button';
      play.className = 'play';
      play.textContent = 'PLAY';
      play.onclick = async () => {
        status.textContent = `Launching ${inst.name}...`;
        try {
          await lane.call('game.launch', { instance: inst.id });
        } catch (err) {
          status.textContent = String(err.message || err);
        }
      };

      const open = document.createElement('button');
      open.type = 'button';
      open.textContent = 'DETAILS';
      open.onclick = () => lane.ui.openNative('instance', { instance: inst.id });

      actions.append(play, open);
      card.append(top, actions);
      return card;
    }));
  } catch (err) {
    status.textContent = String(err.message || err);
  }
}

lane.on('game.launching', (d) => { status.textContent = `Starting ${d?.instance || ''}...`; });
lane.on('game.launched', () => { status.textContent = 'Game running'; });
lane.on('game.exited', () => { status.textContent = 'Ready'; refresh(); });
lane.on('instance.changed', () => refresh());

refresh();
