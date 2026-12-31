# Lane Official Catalog (`try-lane/catalog`)

Unified community & official catalog for **Lane** plugins, full **Custom Shells**, and zero-JS **Themes**.

Everything merged into [`catalog.json`](catalog.json) appears directly inside Lane (**Plugins → Catalog**) and in Discord via **Lain** (`/catalog`).

## How to Submit Your Plugin, Custom Shell, or Theme

1. Build and test your package locally in Lane (**Developer Mode** — see [CREATORS.md](https://github.com/try-lane/lane/blob/main/docs/CREATORS.md)).
2. Create a GitHub Release in your repository containing your `.zip` (plugin/shell) or `.lanetheme` (theme) archive.
3. Compute the exact SHA-256 checksum and file size:
   ```sh
   sha256sum my-package.zip
   ```
4. Fork this repository, add your entry to `catalog.json` (`plugins` array for plugins & custom shells, `themes` array for `.lanetheme` packages), and open a Pull Request.
5. Automated CI downloads your archive, verifies its SHA-256, validates `addon.json` / `theme.json`, and checks that no reserved permissions or dangerous files are present.

## Entry Format

### Plugin or Custom Shell (`plugins[]`)
```json
{
  "id": "my-shell",
  "name": "My Custom Shell",
  "author": "your-github",
  "description": "Short description shown on the catalog card.",
  "version": "1.0.0",
  "kind": "shell",
  "permissions": ["ui_shell", "instances_read", "game_launch"],
  "url": "https://github.com/try-lane/catalog/releases/download/plugins/my-shell.zip",
  "sha256": "<64-char-hex-sha256>",
  "size": 12345
}
```
*(Omit `"kind"` or use `"plugin"` for regular plugins; use `"kind": "shell"` for full-window Custom Shells.)*

### Theme (`themes[]`)
```json
{
  "id": "my-theme",
  "name": "My Theme",
  "author": "your-github",
  "description": "Short description of the visual style.",
  "version": "1.0.0",
  "base": "dark",
  "style": "blank",
  "tags": ["minimal", "monochrome"],
  "url": "https://github.com/try-lane/catalog/releases/download/themes/my-theme.lanetheme",
  "sha256": "<64-char-hex-sha256>",
  "size": 8192
}
```
