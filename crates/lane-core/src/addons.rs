//! Addons: HTML/JS packages that run in an isolated iframe and reach the
//! core only through `dispatch(Caller::Addon{..})`, with exactly the permissions
//! the user approved. A folder `<data>/addons/<id>/` with an `addon.json`.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
    time::SystemTime,
};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::io::Read;

use crate::{
    themes::{safe_rel, valid_id},
    Caller, Permission, Trust,
};

/// UI slots (`data-slot`) an addon may mount into.
pub const SLOTS: [&str; 8] = [
    "rail.end",
    "topbar.end",
    "instance.end",
    "accounts.end",
    "discover.end",
    "settings.end",
    "menu.ctx.instance",
    "menu.instance",
];

/// Namespaces of built-in actions: no addon may take these ids.
pub const RESERVED: [&str; 31] = [
    "accounts",
    "addons",
    "app",
    "art",
    "catalog",
    "discord",
    "doctor",
    "exports",
    "files",
    "foreign",
    "game",
    "instances",
    "java",
    "loaders",
    "logs",
    "modpacks",
    "modrinth",
    "mods",
    "net",
    "options",
    "perf",
    "safe",
    "screenshots",
    "servers",
    "settings",
    "skins",
    "storage",
    "system",
    "themes",
    "versions",
    "worlds",
];

/// Files an addon may ship.
pub const ASSETS: [&str; 18] = [
    "html", "js", "mjs", "css", "json", "png", "jpg", "jpeg", "webp", "gif", "svg", "woff2",
    "woff", "ttf", "otf", "mp3", "ogg", "wav",
];

pub const STATE: &str = "addons.json";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Manifest {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub description: String,
    #[serde(default = "default_entry")]
    pub entry: String,
    #[serde(default)]
    pub permissions: BTreeSet<Permission>,
    #[serde(default)]
    pub slots: Vec<String>,
    /// Hosts the addon may reach through the core's `network` action.
    #[serde(default)]
    pub hosts: Vec<String>,
    /// Present on account-provider addons (needs `accounts_provide`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_provider: Option<ProviderInfo>,
    /// Own pages, each a tab in the rail (needs `ui_pages`).
    #[serde(default)]
    pub pages: Vec<Page>,
    #[serde(default)]
    pub actions: Vec<UiAction>,
    #[serde(default)]
    pub panels: Vec<Panel>,
    /// Declarative settings rendered natively inside the Plugin Details dialog.
    #[serde(default)]
    pub settings: Vec<AddonSetting>,
    /// HTML shown full-window while the game starts (needs `ui_overlay`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launch_overlay: Option<String>,
    /// Full-window custom launcher interface HTML file (needs `ui_shell`).
    /// Runs in an isolated fullscreen iframe with zero built-in Lane CSS.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shell: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Page {
    pub id: String,
    pub title: String,
    /// HTML file of the page, default `<id>.html`.
    #[serde(default)]
    pub entry: String,
}

pub const MAX_PAGES: usize = 4;

/// Native places where an addon action appears as a launcher button or menu item.
/// The launcher draws them in its own style; the addon only gets `{instance, place}`.
pub const ACTION_PLACES: [&str; 7] = [
    "instance.toolbar",
    "menu.instance",
    "menu.ctx.instance",
    "logs.toolbar",
    "crash",
    "palette",
    "palette.global",
];
/// Places where an addon panel is rendered inline, inside a launcher screen.
pub const PANEL_PLACES: [&str; 3] = ["instance.overview", "instance.tab", "home.panel"];
pub const MAX_ACTIONS: usize = 12;
pub const MAX_PANELS: usize = 4;
pub const MAX_SETTINGS: usize = 24;
pub const SETTINGS_MAX_BYTES: usize = 64 * 1024;

fn default_setting_step() -> f64 {
    1.0
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SettingChoice {
    pub value: String,
    pub label: String,
}

/// Declarative setting rendered natively by the launcher inside Plugin Details.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum AddonSetting {
    Toggle {
        id: String,
        label: String,
        #[serde(default)]
        description: String,
        #[serde(default)]
        default: bool,
    },
    Text {
        id: String,
        label: String,
        #[serde(default)]
        description: String,
        #[serde(default)]
        default: String,
        #[serde(default)]
        placeholder: String,
        #[serde(default)]
        secret: bool,
    },
    Number {
        id: String,
        label: String,
        #[serde(default)]
        description: String,
        min: f64,
        max: f64,
        #[serde(default = "default_setting_step")]
        step: f64,
        default: f64,
        #[serde(default)]
        unit: String,
    },
    Select {
        id: String,
        label: String,
        #[serde(default)]
        description: String,
        default: String,
        choices: Vec<SettingChoice>,
    },
}

impl AddonSetting {
    pub fn id(&self) -> &str {
        match self {
            Self::Toggle { id, .. }
            | Self::Text { id, .. }
            | Self::Number { id, .. }
            | Self::Select { id, .. } => id,
        }
    }

    pub fn default_value(&self) -> Value {
        match self {
            Self::Toggle { default, .. } => Value::Bool(*default),
            Self::Text { default, .. } => Value::String(default.clone()),
            Self::Number { default, .. } => json!(*default),
            Self::Select { default, .. } => Value::String(default.clone()),
        }
    }

    fn coerce(&self, v: &Value) -> Option<Value> {
        match self {
            Self::Toggle { .. } => v.as_bool().map(Value::Bool),
            Self::Text { .. } => v.as_str().and_then(|s| {
                (s.chars().count() <= 500 && !s.chars().any(char::is_control))
                    .then(|| Value::String(s.to_owned()))
            }),
            Self::Number { min, max, .. } => v
                .as_f64()
                .and_then(|n| (n.is_finite() && n >= *min && n <= *max).then(|| json!(n))),
            Self::Select { choices, .. } => v.as_str().and_then(|s| {
                choices
                    .iter()
                    .any(|c| c.value == s)
                    .then(|| Value::String(s.to_owned()))
            }),
        }
    }
}

pub fn settings_path(data_dir: &Path, id: &str) -> PathBuf {
    data_dir.join("addon-data").join(id).join("settings.json")
}

/// Resolves all declared plugin settings to saved values or manifest defaults.
pub fn resolve_settings(m: &Manifest, saved: &BTreeMap<String, Value>) -> BTreeMap<String, Value> {
    let mut out = BTreeMap::new();
    for s in &m.settings {
        let val = saved
            .get(s.id())
            .and_then(|v| s.coerce(v))
            .unwrap_or_else(|| s.default_value());
        out.insert(s.id().to_owned(), val);
    }
    out
}

/// Validates a partial patch of plugin setting values against the manifest.
pub fn validate_settings_patch(
    m: &Manifest,
    patch: &BTreeMap<String, Value>,
) -> R<BTreeMap<String, Value>> {
    let mut out = BTreeMap::new();
    for (k, v) in patch {
        let s = m
            .settings
            .iter()
            .find(|s| s.id() == k)
            .ok_or_else(|| format!("settings: неизвестная опция {k}"))?;
        let coerced = s
            .coerce(v)
            .ok_or_else(|| format!("settings: неверное значение для {k}"))?;
        out.insert(k.clone(), coerced);
    }
    Ok(out)
}

/// A command the addon adds to the launcher's own buttons and menus.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct UiAction {
    pub id: String,
    pub title: String,
    /// Launcher icon name (`share`, `note`, `folder`, …).
    #[serde(default)]
    pub icon: String,
    #[serde(default)]
    pub places: Vec<String>,
}

/// An inline block of the addon inside a launcher screen (gets the instance id).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Panel {
    pub id: String,
    #[serde(default)]
    pub title: String,
    /// HTML file of the panel, default `<id>.html`.
    #[serde(default)]
    pub entry: String,
    pub place: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ProviderInfo {
    /// Name of the service shown on the accounts screen.
    pub label: String,
    /// authlib-injector API root of the service (https, host listed in
    /// `hosts`). The game then signs in, and loads skins and capes, there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub yggdrasil: Option<String>,
    /// Base URL of the service's sign-in API (https, host listed in `hosts`): the core asks
    /// `<auth_api>/validate` and `<auth_api>/refresh` to keep the session alive. Services that
    /// follow authlib-injector use `<yggdrasil>/authserver` (the default); Ely.by documents
    /// `https://authserver.ely.by/auth`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_api: Option<String>,
}

fn default_entry() -> String {
    "index.html".into()
}

/// What the user decided for one addon.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Entry {
    pub enabled: bool,
    pub granted: BTreeSet<Permission>,
    /// Requested permissions the user chose not to give. Not asked again
    /// until the user opens «Права…» themselves.
    pub declined: BTreeSet<Permission>,
    /// The catalog source it was installed from: `official` or the source's catalog URL.
    /// Empty for plugins put in by hand. Another source cannot replace it.
    pub source: String,
    /// Trust badge at the moment permissions were approved; if a later file change or
    /// manual zip drops the live trust below this level, permissions are revoked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approved_trust: Option<Trust>,
}

pub fn trust_rank(t: Trust) -> u8 {
    match t {
        Trust::Community => 0,
        Trust::Verified => 1,
        Trust::Official => 2,
    }
}

/// True when an approved addon's current signature/trust dropped below what the user approved.
pub fn trust_downgraded(data_dir: &Path, id: &str, e: &Entry) -> bool {
    let sig = crate::signing::check(&dir(data_dir).join(id), id);
    if sig.is_err() {
        return true;
    }
    let cur = sig.ok().flatten().unwrap_or(Trust::Community);
    e.approved_trust
        .is_some_and(|at| trust_rank(cur) < trust_rank(at))
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    pub addons: BTreeMap<String, Entry>,
    /// Active full-window custom shell addon id; empty = built-in Lane interface.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub active_shell: String,
}

type R<T> = Result<T, String>;

pub fn dir(data_dir: &Path) -> PathBuf {
    data_dir.join("addons")
}

/// A file of addon `id`, only if it really lies inside that addon's folder.
pub fn file(data_dir: &Path, id: &str, rel: &str) -> Option<PathBuf> {
    if !valid_id(id) || !safe_rel(rel, &ASSETS) {
        return None;
    }
    let root = dir(data_dir).join(id).canonicalize().ok()?;
    let p = root.join(rel).canonicalize().ok()?;
    (p.starts_with(&root) && p.is_file()).then_some(p)
}

fn valid_host(h: &str) -> bool {
    h.len() <= 253
        && h.split('.').count() >= 2
        && !h
            .rsplit('.')
            .next()
            .is_some_and(|l| l.chars().all(|c| c.is_ascii_digit()))
        && h.split('.').all(|l| {
            !l.is_empty()
                && l.len() <= 63
                && !l.starts_with('-')
                && !l.ends_with('-')
                && l.chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        })
}

/// Trust badge of an installed addon: from a valid `signature.json` by a
/// project key, otherwise «Сообщество».
pub fn trust(data_dir: &Path, id: &str) -> Trust {
    crate::signing::trust(&dir(data_dir).join(id), id)
}

type FileStamp = (Option<SystemTime>, u64);

fn file_stamp(p: &Path) -> FileStamp {
    fs::metadata(p)
        .map(|m| (m.modified().ok(), m.len()))
        .unwrap_or((None, 0))
}

/// Loads and fully checks an installed addon, memoized while `addon.json` and
/// its referenced HTML entry files remain unchanged on disk.
pub fn load(data_dir: &Path, id: &str) -> R<Manifest> {
    if !valid_id(id) {
        return Err("неверный id плагина".into());
    }
    if RESERVED.contains(&id) {
        return Err("id занят встроенными действиями".into());
    }
    const MAX_CACHE: usize = 128;
    type Entry = (Vec<(PathBuf, FileStamp)>, Manifest);
    static CACHE: OnceLock<Mutex<HashMap<(PathBuf, String), Entry>>> = OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    let key = (data_dir.to_path_buf(), id.to_owned());
    if let Some((stamps, m)) = cache.lock().unwrap_or_else(|e| e.into_inner()).get(&key) {
        if stamps
            .iter()
            .all(|(p, st)| p.is_file() && file_stamp(p) == *st)
        {
            return Ok(m.clone());
        }
    }
    let p = file(data_dir, id, "addon.json").ok_or("addon.json не найден")?;
    let mut stamps = vec![(p.clone(), file_stamp(&p))];
    let bytes = fs::read(&p).map_err(|e| format!("addon.json: {e}"))?;
    if bytes.len() > 64 * 1024 {
        return Err("addon.json: слишком большой файл".into());
    }
    let mut m: Manifest = serde_json::from_slice(&bytes).map_err(|e| format!("addon.json: {e}"))?;
    if m.id != id {
        return Err(format!(
            "Папка плагина «{id}» должна называться так же, как его id в addon.json («{}»). Переименуйте папку или поправьте id",
            m.id
        ));
    }
    if m.name.trim().is_empty() || m.name.chars().count() > 60 {
        return Err("name: от 1 до 60 символов".into());
    }
    let entry_path = safe_rel(&m.entry, &["html"])
        .then(|| file(data_dir, id, &m.entry))
        .flatten()
        .ok_or_else(|| format!("entry: {} — нужен .html внутри папки", m.entry))?;
    stamps.push((entry_path.clone(), file_stamp(&entry_path)));
    // Any package may ask for any right that exists; the badge changes how much it is
    // trusted (consent dialog, catalog), not what it may ask for.
    for p in &m.permissions {
        match p {
            Permission::Internal => return Err("право internal недоступно плагинам".into()),
            p if p.reserved() => {
                return Err(format!("право {p:?} зарезервировано и недоступно плагинам"))
            }
            _ => {}
        }
    }
    if m.slots.len() > 8 || m.slots.iter().any(|s| !SLOTS.contains(&s.as_str())) {
        return Err("slots: неизвестный слот".into());
    }
    if m.hosts.len() > 16 || m.hosts.iter().any(|h| !valid_host(h)) {
        return Err("hosts: нужны имена хостов без схемы и пути".into());
    }
    if !m.hosts.is_empty() && !m.permissions.contains(&Permission::Network) {
        return Err("hosts требуют права network".into());
    }
    if let Some(p) = &mut m.account_provider {
        if !m.permissions.contains(&Permission::AccountsProvide) {
            return Err("account_provider требует права accounts_provide".into());
        }
        if !(1..=40).contains(&p.label.trim().chars().count()) {
            return Err("account_provider.label: от 1 до 40 символов".into());
        }
        if let Some(y) = p.yggdrasil.as_mut() {
            let norm = crate::net::check_url(y, &m.hosts)
                .map_err(|e| format!("account_provider.yggdrasil: {e}"))?;
            *y = norm.to_string();
        }
        if let Some(a) = p.auth_api.as_mut() {
            let norm = crate::net::check_url(a, &m.hosts)
                .map_err(|e| format!("account_provider.auth_api: {e}"))?;
            *a = norm.to_string();
        }
    }
    if !m.pages.is_empty() && !m.permissions.contains(&Permission::UiPages) {
        return Err("pages требуют права ui_pages".into());
    }
    if m.pages.len() > MAX_PAGES {
        return Err(format!("pages: не больше {MAX_PAGES}"));
    }
    let mut seen = HashSet::new();
    for p in &mut m.pages {
        if !valid_id(&p.id) || !seen.insert(p.id.clone()) {
            return Err(format!("pages: неверный или повторный id {}", p.id));
        }
        if !(1..=30).contains(&p.title.trim().chars().count()) {
            return Err("pages.title: от 1 до 30 символов".into());
        }
        if p.entry.is_empty() {
            p.entry = format!("{}.html", p.id);
        }
        let page_path = safe_rel(&p.entry, &["html"])
            .then(|| file(data_dir, id, &p.entry))
            .flatten()
            .ok_or_else(|| format!("pages.entry: {} — нужен .html внутри папки", p.entry))?;
        stamps.push((page_path.clone(), file_stamp(&page_path)));
    }
    if (!m.actions.is_empty() || !m.panels.is_empty())
        && !m.permissions.contains(&Permission::UiPages)
    {
        return Err("actions и panels требуют права ui_pages".into());
    }
    if m.actions.len() > MAX_ACTIONS {
        return Err(format!("actions: не больше {MAX_ACTIONS}"));
    }
    if m.panels.len() > MAX_PANELS {
        return Err(format!("panels: не больше {MAX_PANELS}"));
    }
    let mut seen = HashSet::new();
    for a in &m.actions {
        if !valid_id(&a.id) || !seen.insert(a.id.clone()) {
            return Err(format!("actions: неверный или повторный id {}", a.id));
        }
        if !(1..=40).contains(&a.title.trim().chars().count()) {
            return Err("actions.title: от 1 до 40 символов".into());
        }
        if a.icon.len() > 24 || !a.icon.chars().all(|c| c.is_ascii_lowercase() || c == '-') {
            return Err(format!("actions.icon: неверное имя {}", a.icon));
        }
        if a.places.is_empty()
            || a.places.len() > ACTION_PLACES.len()
            || a.places
                .iter()
                .any(|x| !ACTION_PLACES.contains(&x.as_str()))
        {
            return Err(format!("actions.places: неизвестное место у {}", a.id));
        }
    }
    let mut seen = HashSet::new();
    for p in &mut m.panels {
        if !valid_id(&p.id) || !seen.insert(p.id.clone()) {
            return Err(format!("panels: неверный или повторный id {}", p.id));
        }
        if p.title.chars().count() > 40 {
            return Err("panels.title: не больше 40 символов".into());
        }
        if !PANEL_PLACES.contains(&p.place.as_str()) {
            return Err(format!("panels.place: неизвестное место {}", p.place));
        }
        if p.entry.is_empty() {
            p.entry = format!("{}.html", p.id);
        }
        let panel_path = safe_rel(&p.entry, &["html"])
            .then(|| file(data_dir, id, &p.entry))
            .flatten()
            .ok_or_else(|| format!("panels.entry: {} — нужен .html внутри папки", p.entry))?;
        stamps.push((panel_path.clone(), file_stamp(&panel_path)));
    }
    if m.settings.len() > MAX_SETTINGS {
        return Err(format!("settings: не больше {MAX_SETTINGS}"));
    }
    let mut seen_settings = HashSet::new();
    for s in &m.settings {
        let sid = s.id();
        let ok_sid = !sid.is_empty()
            && sid.len() <= 40
            && sid
                .bytes()
                .next()
                .is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
            && sid
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_');
        if !ok_sid || !seen_settings.insert(sid.to_owned()) {
            return Err(format!("settings: неверный или повторный id {sid}"));
        }
        match s {
            AddonSetting::Toggle {
                label, description, ..
            } => {
                if !(1..=60).contains(&label.trim().chars().count()) {
                    return Err(format!("settings.{sid}.label: от 1 до 60 символов"));
                }
                if description.chars().count() > 200 {
                    return Err(format!(
                        "settings.{sid}.description: не больше 200 символов"
                    ));
                }
            }
            AddonSetting::Text {
                label,
                description,
                default,
                placeholder,
                ..
            } => {
                if !(1..=60).contains(&label.trim().chars().count()) {
                    return Err(format!("settings.{sid}.label: от 1 до 60 символов"));
                }
                if description.chars().count() > 200 {
                    return Err(format!(
                        "settings.{sid}.description: не больше 200 символов"
                    ));
                }
                if default.chars().count() > 500 || default.chars().any(char::is_control) {
                    return Err(format!("settings.{sid}.default: неверное значение"));
                }
                if placeholder.chars().count() > 100 {
                    return Err(format!(
                        "settings.{sid}.placeholder: не больше 100 символов"
                    ));
                }
            }
            AddonSetting::Number {
                label,
                description,
                min,
                max,
                step,
                default,
                unit,
                ..
            } => {
                if !(1..=60).contains(&label.trim().chars().count()) {
                    return Err(format!("settings.{sid}.label: от 1 до 60 символов"));
                }
                if description.chars().count() > 200 {
                    return Err(format!(
                        "settings.{sid}.description: не больше 200 символов"
                    ));
                }
                if !min.is_finite()
                    || !max.is_finite()
                    || !step.is_finite()
                    || !default.is_finite()
                    || *min >= *max
                    || *step <= 0.0
                    || *default < *min
                    || *default > *max
                {
                    return Err(format!("settings.{sid}: неверный диапазон чисел"));
                }
                if unit.chars().count() > 12 {
                    return Err(format!("settings.{sid}.unit: не больше 12 символов"));
                }
            }
            AddonSetting::Select {
                label,
                description,
                default,
                choices,
                ..
            } => {
                if !(1..=60).contains(&label.trim().chars().count()) {
                    return Err(format!("settings.{sid}.label: от 1 до 60 символов"));
                }
                if description.chars().count() > 200 {
                    return Err(format!(
                        "settings.{sid}.description: не больше 200 символов"
                    ));
                }
                if choices.is_empty() || choices.len() > 16 {
                    return Err(format!("settings.{sid}.choices: от 1 до 16 вариантов"));
                }
                for ch in choices {
                    if ch.value.is_empty()
                        || ch.value.chars().count() > 40
                        || ch.value.chars().any(char::is_control)
                        || !(1..=40).contains(&ch.label.trim().chars().count())
                    {
                        return Err(format!("settings.{sid}.choices: неверный вариант"));
                    }
                }
                if !choices.iter().any(|c| c.value == *default) {
                    return Err(format!(
                        "settings.{sid}.default: значение не входит в choices"
                    ));
                }
            }
        }
    }
    if let Some(o) = &m.launch_overlay {
        if !m.permissions.contains(&Permission::UiOverlay) {
            return Err("launch_overlay требует права ui_overlay".into());
        }
        let ov_path = safe_rel(o, &["html"])
            .then(|| file(data_dir, id, o))
            .flatten()
            .ok_or_else(|| format!("launch_overlay: {o} — нужен .html внутри папки"))?;
        stamps.push((ov_path.clone(), file_stamp(&ov_path)));
    }
    if let Some(sh) = &m.shell {
        if !m.permissions.contains(&Permission::UiShell) {
            return Err("shell требует права ui_shell".into());
        }
        let sh_path = safe_rel(sh, &["html"])
            .then(|| file(data_dir, id, sh))
            .flatten()
            .ok_or_else(|| format!("shell: {sh} — нужен .html внутри папки"))?;
        stamps.push((sh_path.clone(), file_stamp(&sh_path)));
    }
    let mut g = cache.lock().unwrap_or_else(|e| e.into_inner());
    if g.len() >= MAX_CACHE && !g.contains_key(&key) {
        g.clear();
    }
    g.insert(key, (stamps, m.clone()));
    Ok(m)
}

pub fn installed_ids(data_dir: &Path) -> Vec<String> {
    let mut ids: Vec<String> = fs::read_dir(dir(data_dir))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().is_dir())
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| valid_id(n))
        .collect();
    ids.sort();
    ids
}

/// Installed addons with their state; `pending` = requested but not yet approved.
pub fn list(data_dir: &Path, st: &State) -> Vec<Value> {
    installed_ids(data_dir)
        .into_iter()
        .map(|id| match load(data_dir, &id) {
            Ok(m) => {
                let e = st.addons.get(&id).cloned().unwrap_or_default();
                let perms: Vec<Value> = m
                    .permissions
                    .iter()
                    .filter(|p| **p != Permission::Public)
                    .map(|p| {
                        json!({ "id": p, "tier": p.tier(),
                                "granted": e.granted.contains(p), "declined": e.declined.contains(p) })
                    })
                    .collect();
                // Something new to decide: requested, neither given nor refused.
                let pending = perms
                    .iter()
                    .any(|p| p["granted"] == false && p["declined"] == false);
                let ok = |q: Permission| m.permissions.contains(&q) && e.granted.contains(&q);
                let pages: Vec<&Page> = if ok(Permission::UiPages) { m.pages.iter().collect() } else { vec![] };
                let ui = ok(Permission::UiPages);
                let actions: Vec<&UiAction> = if ui { m.actions.iter().collect() } else { vec![] };
                let panels: Vec<&Panel> = if ui { m.panels.iter().collect() } else { vec![] };
                let mut places: Vec<&str> = m
                    .actions
                    .iter()
                    .flat_map(|a| a.places.iter().map(String::as_str))
                    .chain(m.panels.iter().map(|p| p.place.as_str()))
                    .collect();
                places.sort_unstable();
                places.dedup();
                let overlay = m.launch_overlay.as_ref().filter(|_| ok(Permission::UiOverlay));
                let shell = m.shell.as_ref().filter(|_| ok(Permission::UiShell));
                let sig = crate::signing::check(&dir(data_dir).join(&id), &id);
                let trust = sig.as_ref().ok().and_then(|t| *t).unwrap_or(Trust::Community);
                let downgraded = sig.is_err()
                    || e.approved_trust
                        .is_some_and(|at| trust_rank(trust) < trust_rank(at));
                let signature_error = sig.err();
                let enabled = e.enabled && !downgraded;
                let pending = pending || downgraded;
                let is_active_shell =
                    enabled && !pending && shell.is_some() && st.active_shell == id;
                let setting_values = if m.settings.is_empty() {
                    BTreeMap::new()
                } else {
                    let saved: BTreeMap<String, Value> =
                        crate::store::load(&settings_path(data_dir, &id)).unwrap_or_default();
                    resolve_settings(&m, &saved)
                };
                json!({
                    "id": m.id, "name": m.name, "version": m.version, "author": m.author,
                    "description": m.description, "trust": trust,
                    "signature_error": signature_error,
                    "permissions": perms, "slots": m.slots, "hosts": m.hosts,
                    "entry": m.entry, "enabled": enabled, "pending": pending,
                    "trust_downgraded": downgraded,
                    "provider": m.account_provider.as_ref().map(|p| p.label.clone()),
                    "source": e.source,
                    "account_provider": m.account_provider,
                    "pages": pages, "launch_overlay": overlay,
                    "shell": shell, "wants_shell": m.shell.is_some(),
                    "active_shell": is_active_shell,
                    "actions": actions, "panels": panels, "places": places,
                    "settings": m.settings, "setting_values": setting_values,
                    "wants_pages": !m.pages.is_empty(),
                    "wants_overlay": m.launch_overlay.is_some(),
                })
            }
            Err(e) => json!({ "id": id, "name": id, "error": e }),
        })
        .collect()
}

/// Files a plugin archive may contain.
const PACKAGE: [&str; 20] = [
    "html", "js", "mjs", "css", "json", "png", "jpg", "jpeg", "webp", "gif", "svg", "woff2",
    "woff", "ttf", "otf", "mp3", "ogg", "wav", "md", "txt",
];
const MAX_FILES: usize = 1024;
const MAX_BYTES: u64 = 64 << 20;

/// Installs a plugin from a `.zip`, as published in any repository's releases:
/// `addon.json` at the top of the archive or inside one top folder. An
/// installed copy with the same id is replaced only if the new one loads; its
/// approval stays, and new permissions are asked about again.
/// Archive litter added by file managers; skipped, never installed.
fn junk(n: &str) -> bool {
    n.starts_with("__MACOSX/")
        || n.rsplit('/')
            .next()
            .is_some_and(|b| matches!(b, ".DS_Store" | "Thumbs.db" | "desktop.ini"))
}

/// Where `addon.json` sits in a plugin archive (at the top or inside one top folder) and its text.
fn locate_manifest(z: &mut zip::ZipArchive<fs::File>) -> R<(String, Vec<u8>)> {
    if z.len() > MAX_FILES {
        return Err(format!("в архиве больше {MAX_FILES} файлов"));
    }
    let names: Vec<String> = (0..z.len())
        .filter_map(|i| z.by_index(i).ok().map(|e| e.name().replace('\\', "/")))
        .filter(|n| !junk(n))
        .collect();
    let prefix = if names.iter().any(|n| n == "addon.json") {
        String::new()
    } else {
        let top = names
            .first()
            .and_then(|n| n.split('/').next())
            .unwrap_or_default();
        let p = format!("{top}/");
        if top.is_empty()
            || !names.iter().all(|n| n.starts_with(&p))
            || !names.iter().any(|n| *n == format!("{p}addon.json"))
        {
            return Err("в архиве нет addon.json".into());
        }
        p
    };
    let mut raw = Vec::new();
    z.by_name(&format!("{prefix}addon.json"))
        .map_err(|_| "в архиве нет addon.json".to_string())?
        .take(64 * 1024 + 1)
        .read_to_end(&mut raw)
        .map_err(|e| format!("addon.json: {e}"))?;
    Ok((prefix, raw))
}

/// The manifest of a plugin archive, read without installing anything: `(id, permissions)`.
pub fn zip_manifest(zip_path: &Path) -> R<(String, Vec<String>)> {
    let f = fs::File::open(zip_path).map_err(|_| "файл не найден".to_string())?;
    let mut z = zip::ZipArchive::new(f).map_err(|_| "это не архив .zip".to_string())?;
    let (_, raw) = locate_manifest(&mut z)?;
    let v: Value =
        serde_json::from_slice(&raw).map_err(|_| "addon.json: неверный JSON".to_string())?;
    let id = v["id"].as_str().unwrap_or_default().to_owned();
    let perms = v["permissions"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|p| p.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default();
    Ok((id, perms))
}

pub fn install_zip(data_dir: &Path, zip_path: &Path) -> R<String> {
    let f = fs::File::open(zip_path).map_err(|_| "файл не найден".to_string())?;
    let mut z = zip::ZipArchive::new(f).map_err(|_| "это не архив .zip".to_string())?;
    let (prefix, raw) = locate_manifest(&mut z)?;
    let id = serde_json::from_slice::<Value>(&raw)
        .ok()
        .and_then(|v| v["id"].as_str().map(str::to_owned))
        .filter(|id| valid_id(id) && !RESERVED.contains(&id.as_str()))
        .ok_or("addon.json: неверный id")?;
    let root = dir(data_dir);
    fs::create_dir_all(&root).map_err(|e| e.to_string())?;
    let tmp = root.join(format!(".install-{}", uuid::Uuid::new_v4()));
    if let Err(e) = extract(&mut z, &prefix, &tmp) {
        let _ = fs::remove_dir_all(&tmp);
        return Err(e);
    }
    let dest = root.join(&id);
    let old = root.join(format!(".old-{}", uuid::Uuid::new_v4()));
    let had = dest.exists();
    if had {
        fs::rename(&dest, &old).map_err(|e| e.to_string())?;
    }
    if let Err(e) = fs::rename(&tmp, &dest) {
        if had {
            let _ = fs::rename(&old, &dest);
        }
        let _ = fs::remove_dir_all(&tmp);
        return Err(e.to_string());
    }
    if let Err(e) = load(data_dir, &id) {
        let _ = fs::remove_dir_all(&dest);
        if had {
            let _ = fs::rename(&old, &dest);
        }
        return Err(e);
    }
    let _ = fs::remove_dir_all(&old);
    Ok(id)
}

fn extract(z: &mut zip::ZipArchive<fs::File>, prefix: &str, to: &Path) -> R<()> {
    let mut total = 0u64;
    for i in 0..z.len() {
        let mut e = z.by_index(i).map_err(|_| "архив повреждён".to_string())?;
        let name = e.name().replace('\\', "/");
        if junk(&name) {
            continue;
        }
        let rel = name.strip_prefix(prefix).unwrap_or_default().to_owned();
        if e.is_dir() || rel.is_empty() {
            continue;
        }
        if e.unix_mode().is_some_and(|m| m & 0o170000 == 0o120000) {
            return Err("ссылки в архиве не допускаются".into());
        }
        if !safe_rel(&rel, &PACKAGE) || crate::fs_safe::safe_rel(&rel).is_err() {
            return Err(format!("{rel}: недопустимое имя или тип файла"));
        }
        let rem = MAX_BYTES.saturating_sub(total);
        let mut data = Vec::new();
        (&mut e)
            .take(rem + 1)
            .read_to_end(&mut data)
            .map_err(|_| "архив повреждён".to_string())?;
        total += data.len() as u64;
        if total > MAX_BYTES {
            return Err("плагин больше 64 МБ".into());
        }
        let out = to.join(&rel);
        crate::fs_safe::ensure_no_symlinks(to, &out).map_err(|e| e.to_string())?;
        if let Some(d) = out.parent() {
            fs::create_dir_all(d).map_err(|e| e.to_string())?;
        }
        fs::write(&out, data).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Caller for a running addon: enabled only, with permissions both approved
/// and still requested by the current manifest, and without a trust downgrade.
pub fn caller(data_dir: &Path, st: &State, id: &str) -> Option<Caller> {
    let e = st.addons.get(id).filter(|e| e.enabled)?;
    if trust_downgraded(data_dir, id, e) {
        return None;
    }
    let m = load(data_dir, id).ok()?;
    let granted: HashSet<Permission> = m.permissions.intersection(&e.granted).copied().collect();
    Some(Caller::Addon {
        id: id.into(),
        granted,
    })
}

/// Completely removes an installed plugin folder (and optionally its `addon-data/<id>`).
pub fn uninstall(data_dir: &Path, id: &str, delete_data: bool) -> Result<(), crate::CoreError> {
    if !valid_id(id) {
        return Err(crate::CoreError::BadArgs("неверный id плагина".into()));
    }
    let folder = dir(data_dir).join(id);
    if folder.exists() {
        fs::remove_dir_all(&folder)?;
    }
    if delete_data {
        let data = data_dir.join("addon-data").join(id);
        if data.exists() {
            fs::remove_dir_all(&data)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod install_tests {
    use super::*;
    use std::io::Write;

    fn zip_of(path: &Path, files: &[(&str, &str)]) {
        let mut w = zip::ZipWriter::new(fs::File::create(path).unwrap());
        let o = zip::write::SimpleFileOptions::default();
        for (n, b) in files {
            w.start_file(*n, o).unwrap();
            w.write_all(b.as_bytes()).unwrap();
        }
        w.finish().unwrap();
    }

    #[test]
    fn install_from_zip() {
        let d = std::env::temp_dir().join(format!("fl-inst-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&d).unwrap();
        let z = d.join("p.zip");
        let m = r#"{"id":"ely-by","name":"Ely.by","permissions":["network"],"hosts":["authserver.ely.by"]}"#;
        zip_of(
            &z,
            &[
                ("plugin-elyby/addon.json", m),
                ("plugin-elyby/index.html", "<p>x</p>"),
            ],
        );
        assert_eq!(install_zip(&d, &z).unwrap(), "ely-by");
        assert!(dir(&d).join("ely-by/index.html").is_file());
        // Reinstall replaces in place.
        zip_of(&z, &[("addon.json", m), ("index.html", "<p>y</p>")]);
        assert_eq!(install_zip(&d, &z).unwrap(), "ely-by");
        assert_eq!(
            fs::read_to_string(dir(&d).join("ely-by/index.html")).unwrap(),
            "<p>y</p>"
        );
        // Escaping paths and code files are refused; the installed copy stays.
        zip_of(
            &z,
            &[
                ("addon.json", m),
                ("index.html", "<p>z</p>"),
                ("../evil.html", "x"),
            ],
        );
        assert!(install_zip(&d, &z).is_err());
        zip_of(
            &z,
            &[
                ("addon.json", m),
                ("index.html", "<p>z</p>"),
                ("run.exe", "x"),
            ],
        );
        assert!(install_zip(&d, &z).is_err());
        // A manifest that does not load is rolled back.
        zip_of(
            &z,
            &[
                ("addon.json", r#"{"id":"ely-by","name":""}"#),
                ("index.html", "<p>z</p>"),
            ],
        );
        assert!(install_zip(&d, &z).is_err());
        assert_eq!(
            fs::read_to_string(dir(&d).join("ely-by/index.html")).unwrap(),
            "<p>y</p>"
        );
        // yggdrasil must be https on a listed host.
        let bad = r#"{"id":"ely-by","name":"E","permissions":["network"],"hosts":["authserver.ely.by"],
            "account_provider":{"label":"Ely.by","yggdrasil":"https://evil.example/api"}}"#;
        fs::write(dir(&d).join("ely-by/addon.json"), bad).unwrap();
        assert!(load(&d, "ely-by").is_err());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn actions_and_panels() {
        let d = std::env::temp_dir().join(format!("fl-act-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&d).unwrap();
        let z = d.join("p.zip");
        let good = r#"{"id":"demo-x","name":"Demo","permissions":["ui_pages"],
            "actions":[{"id":"go","title":"Go","icon":"share","places":["logs.toolbar","crash"]}],
            "panels":[{"id":"note","place":"instance.overview","entry":"index.html"}]}"#;
        zip_of(&z, &[("addon.json", good), ("index.html", "<p>x</p>")]);
        assert_eq!(install_zip(&d, &z).unwrap(), "demo-x");
        let bad = [
            // unknown place
            r#"{"id":"demo-x","name":"Demo","permissions":["ui_pages"],
                "actions":[{"id":"go","title":"Go","places":["nowhere"]}]}"#,
            // no ui_pages
            r#"{"id":"demo-x","name":"Demo",
                "actions":[{"id":"go","title":"Go","places":["crash"]}]}"#,
            // panel file missing
            r#"{"id":"demo-x","name":"Demo","permissions":["ui_pages"],
                "panels":[{"id":"note","place":"instance.overview","entry":"nope.html"}]}"#,
            // duplicate action id
            r#"{"id":"demo-x","name":"Demo","permissions":["ui_pages"],
                "actions":[{"id":"go","title":"A","places":["crash"]},{"id":"go","title":"B","places":["crash"]}]}"#,
            // bad icon name
            r#"{"id":"demo-x","name":"Demo","permissions":["ui_pages"],
                "actions":[{"id":"go","title":"Go","icon":"../x","places":["crash"]}]}"#,
        ];
        for b in bad {
            zip_of(&z, &[("addon.json", b), ("index.html", "<p>x</p>")]);
            assert!(install_zip(&d, &z).is_err(), "{b}");
        }
        // Panel entry defaults to <id>.html.
        let def = r#"{"id":"demo-x","name":"Demo","permissions":["ui_pages"],
            "panels":[{"id":"note","place":"instance.overview"}]}"#;
        zip_of(
            &z,
            &[
                ("addon.json", def),
                ("index.html", "<p>x</p>"),
                ("note.html", "<p>n</p>"),
            ],
        );
        assert_eq!(install_zip(&d, &z).unwrap(), "demo-x");
        let _ = fs::remove_dir_all(&d);
    }
}
