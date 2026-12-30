# Architecture

## Processes and Layers

```
┌──────────── WebView (ui/ + optional theme) ──────┐
│  DOM with data-action / data-state / data-id     │
│  vanilla JS (app.js) · sandboxed addon iframes   │
└───────────────┬──────────────────────────────────┘
                │ single IPC command: action(name, args)
┌───────────────▼──────────────────────────────────┐
│ app/ (Tauri 2 shell): window, tray, protocols,   │
│ single instance, file associations, updater      │
├──────────────────────────────────────────────────┤
│ lane-core                                        │
│  ActionRegistry → Caller::check → handler        │
│  accounts · msauth · yggdrasil · versions ·      │
│  instances · installers · game supervisor ·      │
│  modrinth/curseforge · worlds/backups ·          │
│  discord RPC · theme engine · addon host         │
└──────────────────────────────────────────────────┘
```

## Action Bus

- Every action has a name (`namespace.verb`), a required `Permission`, and a `bindable` flag.
- `Core::dispatch(caller, name, args)` is the single entry point. Unknown names and missing permissions are rejected.
- Callers:
  - `BuiltinUi` — built-in screens shipped with the launcher; full access.
  - `Theme` — only `bindable` actions triggered by a user click on a `data-action` element; sensitive actions (`game.launch`, sign-in) require native user confirmation unless explicitly trusted.
  - `Addon` — only actions whose permissions the user approved for that plugin.
- Addons may register actions only inside their own `<addon-id>.*` namespace.
- The UI sets `data-state` (`loading` / `success` / `error`) on running action elements so themes can style states in pure CSS.

## Permissions and Trust

| Tier | Example permissions | Notes |
| :--- | :--- | :--- |
| Theme | none (visuals only) | Pure CSS + declarative HTML templates, zero JavaScript |
| Interface | `accounts_read`, `instances_read`, `ui_pages`, `ui_overlay`, `storage` | Read-only views, UI slots, and scoped plugin storage |
| Function | `accounts_manage`, `instances_manage`, `instance_files`, `network`, `game_launch`, `rich_presence` | Mutates state or calls declared HTTPS hosts with user consent |
| Extended | `accounts_provide` | High-trust capabilities such as third-party account providers; reserved `process`/`internal` permissions are never granted to addons |

Trust badges: **Official** (shipped by the project), **Verified** (signed with a project Ed25519 key), and **Community** (unsigned third-party packages). Any modified file invalidates the signature and drops trust back to Community.

## Addon Runtime

- Each addon runs in a sandboxed iframe (`addon://`) with strict CSP and no Tauri globals; it communicates with the host only via `lane-sdk.js` (`window.lane`) over `postMessage`, mapped to `Core::dispatch(Caller::Addon { .. })`.
- Packages are verified ZIP archives containing `addon.json`, static assets, and an optional Ed25519 `signature.json`.
- Network access goes exclusively through `net.fetch` (`lane.fetch`), enforcing HTTPS, public IPs only (SSRF protection), manifest host allowlists, and strict response size limits.
- Third-party account providers implement a fixed contract (`accounts.provider.*`) and can never read other providers' secrets.

## Themes

- Themes are `.lanetheme` archives (or folders) containing `theme.json`, CSS stylesheets, optional icons/localized strings/user options, and optional declarative HTML templates per screen.
- Zero JavaScript is enforced both by strict CSP and by the theme validator rejecting `<script>` tags, `on*` event attributes, and unsafe URLs.
- Templates invoke actions via `data-action` and read state via `data-bind` / `data-state`.

## Accounts & Secrets Vault

- Microsoft authentication supports both an interactive OAuth2 + PKCE window and the OAuth2 device-code flow (`Xbox Live → XSTS → Minecraft Services`). Tokens never leave `lane-core`; the UI receives only public profile fields.
- Account secrets are encrypted in `accounts.secrets.enc` (Encrypt-then-MAC: HMAC-SHA256 subkey derivation + SHA-256-CTR + HMAC-SHA256 using OS CSPRNG keys/nonces), with a single 32-byte master key stored in the OS keychain (Windows Credential Manager, macOS Keychain, or Linux Secret Service). When no keychain is available (e.g., headless CI or `LANE_NO_KEYCHAIN=1`), secrets fall back to owner-only permissions on `accounts.json`.

## Performance & Recovery

- Single release binary (`opt-level = 3`, `lto = "fat"`, `codegen-units = 1`, `panic = "unwind"`, `strip = true`), zero JS bundler or framework.
- HTTP clients and TLS initialize lazily after first paint; initial render uses local files only.
- Holding `Shift` at launch, passing `--safe`, or picking Safe Mode from the tray starts Lane with only `app.*`, `settings.get`, and `safe.*` actions registered so broken themes or plugins can always be recovered.
