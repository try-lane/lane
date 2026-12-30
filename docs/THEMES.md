# Themes

A theme changes how Lane looks, up to the structure of screens. It contains **no code**.

Install: **Settings → Appearance → Themes folder → Open**, place the theme folder there, and click **Refresh** (or drag a `.lanetheme` archive onto the window).
A broken theme never breaks the launcher: it is shown as unavailable, or the default theme is used
with a message. Safe settings (`--safe`, Shift at start, tray) never load themes.

## Layout

```
themes/<id>/
  theme.json      tokens, CSS list, templates
  *.css           optional
  *.html          optional screen templates
  img/, fonts/    optional assets (png jpg webp gif svg woff2 woff ttf)
```

`theme.json`:

| field | meaning |
|---|---|
| `id` | folder name; `a-z 0-9 -`, up to 40 chars; `default` and `light` are reserved |
| `name` | shown in the picker, 1–60 chars |
| `version`, `author` | optional |
| `base` | `dark` or `light`: the built-in palette the theme starts from |
| `style` | `"extend"` (default, layers on top of built-in styling), `"bare"` (disables decorative sheets `data-lane-decor` — `shell/home/icons/mono/glass.css` — so the theme paints the app chrome from scratch while keeping inner views and widgets intact), or `"blank"` (also disables all component & screen skin sheets `data-lane-skin`, keeping only the structural kernel `tokens/layout/frost/perf.css` for fully custom desktop skins) |
| `description`, `tags`, `preview` | optional metadata for catalog & picker |
| `behavior` | safe interaction & widget archetypes: `instance_click` (`"open"` \| `"select"`), `instance_dblclick` (`"open"` \| `"launch"`), `window_controls` (`"windows"` \| `"macos"`), `modal_views` (array of screens from `settings`, `create`, `accounts`, `skins`, `plugins`, `discover`, `instance` that open as floating desktop windows over the live workspace with `Esc`/scrim close), `controls` (`switch`: `"toggle"` \| `"checkbox"`, `seg`: `"pill"` \| `"tabs"` \| `"radio"`, `group`: `"default"` \| `"fieldset"` \| `"card"` \| `"flat"`) |
| `icons` | optional `{ "<data-id>": "ico/file.svg" }` map (up to 64 safe SVG/image assets inside the theme folder). Exposes `--ico-<slot>` CSS variables **and** automatically injects `<img class="theme-ico">` onto matching `[data-id="<slot>"]` hosts (hiding the built-in `svg.mi`), enabling full-color desktop icon sets (e.g. `settings.nav.look`, `settings.nav.wall`, `settings.nav.game`, `settings.nav.stats`, `settings.nav.system`, `settings.nav.about`) |
| `strings`, `i18n` | declarative theme localization (0 JS): inline `strings: { "en": { "key": "Label" }, "ru": { … } }` and/or external `i18n: { "en": "i18n/en.json" }` files. Automatically translates `[data-t]`, `[data-t-tip]`, `[data-t-placeholder]` in templates and `options[].label` / `choices[].label` in Settings to match the launcher's active language |
| `options` | up to 16 declarative settings (`toggle`, `select`, `range`) automatically rendered in **Settings → Appearance → Theme options** and mapped to `css_var` (`--my-var`) and/or `attr` (`data-opt-<name>`) |
| `tokens` | CSS variables from `ui/tokens.css`, e.g. `"--accent": "#ffb86b"` |
| `css` | up to 8 CSS files, applied after the built-in CSS |
| `templates` | screen → HTML file; screens: `shell` (rail, top bar and `main`), `view.home`, `view.instance`, `view.empty`, `view.create`, `view.accounts`, `view.skins`, `view.discover`, `view.project`, `view.author`, `view.plugins`, `view.settings` |

Every screen can be rebuilt, Settings and the shell around the screens included, so a theme can change
the whole app. Because a theme can therefore hide anything, the way back never depends on the themed UI
(see «Getting back» below).

## Rebuilding the shell and Settings

- `shell` replaces the frame: `<div data-use="rail"></div>`, `<div data-use="topbar"></div>` and
  `<div data-use="main"></div>` are the three built-in blocks, in any order, any wrapper. **`main` is required**
  (all screens live in it); a shell without it is refused. Pieces you leave out are hidden, not deleted.
- `view.settings` can be rebuilt with the built-in settings pieces, which keep their behaviour:
  `settings.sections` (the side navigation), `settings.search`, `settings.main` (all panes, search results and the
  empty-search state), and each pane or individual card by its `data-id` (`settings.pane.look`, `settings.pane.wall`,
  `settings.pane.game`, `settings.pane.stats`, `settings.pane.system`, `settings.pane.about`, and cards such as
  `settings.look.motion`, `settings.look.layout`, `settings.security.confirm`).
  Enable Developer Mode in **Settings → System** and press `Ctrl+Shift+I` to inspect every `data-id` live. Use `sections` + `main` together to keep tabs and search working; embed
  single cards for a flat, one-page layout (their panes then stay as you place them).
- A theme controls **how** settings look and where they sit, never **what** they may do: a piece keeps its own
  handler and confirmations, and a theme still cannot change a setting itself (`settings.set` is `Internal`).

## Getting back

A theme may hide the way to Settings, so these never depend on the themed UI: **Ctrl+Alt+Shift+T** (asks, then
restores the default theme), safe settings (`--safe`, Shift at start, the tray), and the fact that the safe-mode screen
is never themed.

## Templates, Data Binding, Modal Views & Card Templates

- Built-in pieces keep their behaviour: `<div data-use="instance.play"></div>` puts the built-in element
  with that `data-id` here. Enable Developer Mode in **Settings → System** to use the live **`data-id` Inspector** (`Ctrl+Shift+I`) — hovering highlights every slot and clicking copies `<div data-use="..."></div>`.
- **Floating modal screens (`behavior.modal_views`)**: list screens such as `["settings", "create", "accounts"]` to open them as centered desktop windows over the live underlying view (`view.is-under-modal` + `view.is-modal` + `#modal-view-scrim`), closed via `Esc`, clicking the backdrop, or any button with `data-ui-close-view`.
- **Control archetypes (`behavior.controls`)**: switch built-in widgets globally without rewriting HTML — `switch: "checkbox"` renders crisp desktop checkboxes, `seg: "tabs"` / `"radio"` replaces sliding pills with flat Qt/native tabs or radio circles, and `group: "fieldset"` renders bordered `QGroupBox`-style frames.
- **Declarative theme i18n (`strings` / `i18n`)**: mark labels in theme HTML with `data-t="key"`, tooltips with `data-t-tip="key"`, and placeholders with `data-t-placeholder="key"`. Option labels (`options[].label`, `choices[].label`) resolve through the same dictionary.
- **Declarative bindings (0 JS)**:
  - `data-bind="selected.name"` (and `selected.meta`, `selected.version`, `selected.loader`, `selected.group`, `selected.playtime`, `selected.created`, `account.name`, `account.kind`, `instances.count`, `running.count`, `view`) fills `textContent`.
  - `data-bind-bg="selected.icon"` / `data-bind-src="selected.cover"` binds validated local cover/icon URLs.
  - `data-bind-if="selected.running"` / `data-bind-unless="selected.running"` toggles `hidden`.
- **Custom list/card templates**: place `<template data-tpl="instance.card">…</template>` inside `view.home`, `<template data-tpl="home.recent">…</template>` for recent cards, or `<template data-tpl="rail.instance">…</template>` inside `shell` for sidebar rows — all using `item.*` bindings (`item.name`, `item.meta`, `item.version`, `item.loader`, `item.icon`, `item.cover`, `item.running`, `item.selected`, `item.pinned`).
- **Safe UI triggers & actions**:
  - `data-view="settings"` navigates; `data-ui-close-view` closes an open modal view (or returns to `home`).
  - Selected-instance triggers: `data-ui-open="selected"` (open instance screen), `data-ui-settings="selected"` (instance settings), `data-ui-play="selected"` (launch with native `THEME_CONFIRM` protection unless theme is trusted), `data-ui-group="selected"`, `data-ui-duplicate="selected"`, `data-ui-export="selected"`, `data-ui-delete="selected"` (always opens native confirmation dialogs).
  - `data-action="<action>"` (+ optional `data-args='{"…"}'` or `data-args-instance="selected"`) calls a **bindable** action with theme rights (see «What a theme may call» below). While it runs the element gets `data-state` = `loading` / `success` / `error`.
- `href` / `src` may point only to theme files or `#…`.

## Theme Developer Mode & Publishing

- Enable **Developer Mode** (**Settings → System**) to unlock:
  - **Live hot-reload**: edits to `theme.json`, `.css`, `.html`, or `i18n/*.json` apply automatically every ~1.2 s with validator error toasts.
  - **`data-id` Inspector** (`Ctrl+Shift+I` or **Settings → Appearance → Inspector**).
  - **Starter generator** (**Settings → Appearance → Create theme…**): scaffolds `palette`, `layout`, `bare`, or `blank` themes directly into `<data>/themes/<id>/`.
- Pack & publish for the unified `lane-catalog.json` feed with zero dependencies:
  ```bash
  node scripts/pack-release.js path/to/my-theme --out dist/my-theme.lanetheme --catalog lane-catalog.json
  ```
  See `docs/templates/publish-catalog.yml` for automated GitHub Releases publishing.

## What a theme may call

A theme is markup and CSS from anyone, and its CSS can make any element cover the window, so a
click on a theme element is not proof that the user meant it. A theme can therefore bind only
harmless actions: lists and info (`app.info`, `versions.list`, `accounts.list`, `instances.list`,
`accounts.providers.list`), opening folders (`instances.folder`, `logs.folder`, `screenshots.folder`,
`worlds.folder`, `worlds.backups_folder`), `accounts.select`, `accounts.microsoft.begin`, `instances.create`,
`game.stop`, `game.launch`, `accounts.microsoft.authorize` and the `safe.*` recovery actions.

- `game.launch` and `accounts.microsoft.authorize` ask the user in a **native dialog every time**
  («Тема … просит действие»). The dialog names the theme by its id and the instance by its name; a theme
  cannot restyle or cover it.
- The user can turn these dialogs off in **Settings → System → Confirmations** (`theme_confirm`, on by
  default) — for people who trust the authors of their themes. Turning it off asks once, in a native
  dialog; only the user can do it (`settings.set` is `Internal`, so no theme or plugin can). Safe mode
  can only turn it back on (`safe.confirm_on`), never off.
- **Trusting a theme.** Instead of turning everything off, the user can trust one theme: **Settings → Appearance →
  Trust this theme**, or the third button in the confirmation box itself. A trusted theme
  is not asked about `game.launch` / sign-in. Trust is bound to the theme's **files** (a hash of all of them), not
  to the author name in `theme.json` (which anyone can write): when the theme is updated or edited, the question
  comes back. Trusting asks once in a native dialog; only the user can do it (`themes.trust` is `Internal`);
  safe mode can only take trust away (`safe.confirm_on` clears every trust and turns the dialogs on).
- Everything that changes or deletes data or installs content (`accounts.remove`, `instances.update`,
  `instances.duplicate`, `game.install`, all `mods.*`, `doctor.fix`, …) is **not** bindable. To show
  those controls, embed the built-in piece with `data-use` — it keeps its own behaviour and confirmations.
- The exact list is locked by the test `bindable_actions_are_exactly_the_safe_set`.
- A `.lanetheme` installed from a file or dropped on the window is **not switched on by itself**: the
  launcher asks first (native dialog). Safe settings (`--safe`, Shift at start, tray) always bring back
  the default theme.

## Sharing a theme as one file

A `.lanetheme` file is a zip of the theme folder with `theme.json` at the top (a single top folder is also accepted). Drop it onto the launcher window or use **Settings → Appearance → Theme from file → Install…** (then confirm switching it on); **Share** saves the current custom theme as `<id>.lanetheme`. Installing runs the same checks as loading, and a broken update never replaces a working theme with the same id. Allowed files: json, html, css, images, fonts, md, txt; up to 512 files and 32 MB.

## What is rejected

- Tags: `script iframe frame object embed link meta base style form portal foreignObject animate set math`.
- Attributes: `on*`, `style`, `srcdoc`, `srcset`, `formaction`, `xlink:href`, `javascript:` / `vbscript:` URLs.
- CSS: `@import`, backslash escapes, `expression(`, `image-set(`, `url()` to anything but theme files or `data:image/…`.
- Token values: `url(`, `;`, braces, `<`, `>`, `\`, `@`, longer than 200 chars.

Everything is checked by the core when a theme is loaded and again when a file is served; the CSP
blocks script and network as a second line of defence.

## Reference Themes (1:1 Desktop Layouts, 0 JS)

- [`docs/themes/prism-classic`](themes/prism-classic) — full Qt Fusion dark Prism Launcher recreation (`style: "bare"`, floating modal Settings dialog over the live Home workspace, square checkboxes, flat tabs, `QGroupBox` fieldsets, colorful custom SVG tab icons, full EN/RU theme i18n, top toolbar, icon grid via `<template data-tpl="instance.card">`, full right-hand Instance Inspector).
- [`docs/themes/macos-finder`](themes/macos-finder) — native light macOS Finder split-view (`style: "bare"`, `window_controls: "macos"` traffic lights on top-left, labeled sidebar, unified toolbar, EN/RU theme i18n, theme options).
- [`docs/themes/example`](themes/example) & [`docs/themes/cyberpunk`](themes/cyberpunk) — smaller extend-mode examples.
