# Build & Publish for Lane

Lane is built to let creators customize **everything** — from small utility plugins and zero-JS CSS themes to completely custom launcher interfaces (**Custom Shells**) with zero built-in CSS and full control over layout, animations, and interactions.

---

## Choose What to Build

| Type | What it can do | Needs JS? | Starter |
| :--- | :--- | :---: | :--- |
| **Plugin** (`.zip`) | Add pages, toolbar actions, inline widgets, account providers, Discord RPC, mod tools | Yes (sandboxed) | [`docs/addons/example`](addons/example) |
| **Custom Shell** (`.zip`) | **Replace 100% of Lane's UI & interaction flow** (blank canvas, any framework, custom titlebar, zero Lane CSS) | Yes (sandboxed) | [`docs/addons/shell-starter`](addons/shell-starter) |
| **Theme** (`.lanetheme`) | Zero-JS colors, typography, wallpapers, custom layouts, or `style: "blank"` pure CSS redesigns | No | [`docs/THEMES.md`](THEMES.md) |

---

## 1. Create a Full Custom Shell in 2 Minutes

A Custom Shell is a regular plugin folder with `"shell": "shell.html"` and `"ui_shell"` in `addon.json`.

```json
{
  "id": "my-shell",
  "name": "My Shell",
  "version": "1.0.0",
  "author": "You",
  "description": "My completely custom Lane interface.",
  "entry": "index.html",
  "shell": "shell.html",
  "permissions": ["ui_shell", "instances_read", "game_launch"]
}
```

Include `<script src="lane-sdk.js"></script>` in `shell.html`. Lane serves `lane-sdk.js` automatically inside your sandbox — you can bundle Vanilla JS, React, Svelte, Vue, Tailwind, Canvas, Three.js, custom fonts (`.woff2`/`.ttf`/`.otf`), or UI audio (`.mp3`/`.ogg`/`.wav`).

### Core APIs for Custom Shells

```js
// Read and launch instances
const instances = await lane.call('instances.list');
await lane.call('game.launch', { instance: instances[0].id });

// Local instance icons/covers & safe proxied remote thumbnails
img.src = lane.artUrl(inst.id, 'icon');       // or 'cover'
modImg.src = lane.rimgUrl(mod.icon_url);

// Custom frameless window controls (titlebar drag + min/max/close)
dragBar.onmousedown = (e) => { if (e.button === 0) lane.window.startDragging(); };
minBtn.onclick = () => lane.window.minimize();
maxBtn.onclick = () => lane.window.toggleMaximize();
closeBtn.onclick = () => lane.window.close();

// Don't want to rebuild every single screen? Delegate any screen to Lane!
settingsBtn.onclick = () => lane.ui.openNative('settings');
themesBtn.onclick   = () => lane.ui.openNative('themes');
pluginsBtn.onclick  = () => lane.ui.openNative('plugins');
catalogBtn.onclick  = () => lane.ui.openNative('discover');
accountsBtn.onclick = () => lane.ui.openNative('accounts');
detailsBtn.onclick  = () => lane.ui.openNative('instance', { instance: inst.id });

// Open Lane's isolated System Escape Menu anytime
menuBtn.onclick = () => lane.ui.openMenu();
```

### You Can Never Trap a Player

Even if a Custom Shell omits every settings button (or crashes on load):
- **`Ctrl+K`** opens Lane's isolated Shadow DOM System Menu (Settings, Themes & Shells, Plugins, Accounts, Reset to Default).
- **`Ctrl+,`** jumps straight to Settings.
- **`Ctrl+Alt+Shift+T`** resets the active shell and theme back to default Lane.
- **Right-click the system tray icon** → *Settings* / *Themes & Shells* / *Reset Interface* (handled natively in Rust — impossible to block).
- If a shell fails to load `lane-sdk.js` within 4.5 s, a recovery bar appears automatically.

---

## 2. Live Development (Hot Reload)

1. Open **Settings → System** and enable **Developer Mode**.
2. Go to **Plugins → Development → Link folder…** and select your folder (the folder name must match `id` in `addon.json`).
3. Edit any HTML/CSS/JS file — Lane repacks and reloads your plugin or shell automatically within 1 second, streaming console logs and errors straight to the Developer Log.

---

## 3. Publish So Everyone Can Download It in 1 Click

### Option A — Publish to the Official Community Catalog (`try-lane/catalog`)

1. Pack your release `.zip` (or `.lanetheme`) and compute its SHA-256:
   ```sh
   node scripts/pack-release.js path/to/my-shell --url https://github.com/<you>/<repo>/releases/download/v1.0.0/my-shell.zip
   ```
2. Upload the `.zip` to a GitHub Release in your own repository.
3. Open a Pull Request to **`https://github.com/try-lane/catalog`** adding your entry to `catalog.json` (set `"kind": "shell"` for Custom Shells).
4. Automated CI verifies your SHA-256 and manifest. Once merged, **every Lane player sees it in Plugins → Catalog and installs it in 1 click**.

### Option B — Publish Your Own Source (`lane-catalog.json`)

Prefer to host your own catalog independently? Add a `lane-catalog.json` to any GitHub repository (see [`docs/templates/publish-catalog.yml`](templates/publish-catalog.yml)). Players paste `owner/repo` once in **Plugins → Catalog → Add Source** and receive automatic updates directly from your releases.
