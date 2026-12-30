//! Themes: tokens + CSS + optional screen templates. No code, ever.
//!
//! A theme is a folder `<data>/themes/<id>/` with a `theme.json`. Everything is
//! checked on load and again when a file is served, so a theme cannot run script
//! or reach the network (the CSP blocks both as a second line of defence).

use std::{
    collections::{BTreeMap, HashMap},
    fs,
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
    time::SystemTime,
};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::settings::UiCustom;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Base {
    #[default]
    Dark,
    Light,
}

/// How the theme layers onto built-in CSS:
/// `extend` (default) rides on top of Lane's chrome; `bare` disables decorative chrome/home
/// sheets while keeping inner views and widgets styled; `blank` disables all visual component
/// and screen skins too, leaving only structural layout mechanics for a 100% custom design.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Style {
    #[default]
    Extend,
    Bare,
    Blank,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SwitchStyle {
    #[default]
    Toggle,
    Checkbox,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SegStyle {
    #[default]
    Pill,
    Tabs,
    Radio,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GroupStyle {
    #[default]
    Default,
    Fieldset,
    Card,
    Flat,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ControlStyles {
    pub switch: SwitchStyle,
    pub seg: SegStyle,
    pub group: GroupStyle,
}

/// Views a theme may present as floating modal windows over the underlying screen (e.g. Prism Settings).
pub const MODAL_VIEWS: [&str; 7] = [
    "settings", "create", "accounts", "skins", "plugins", "discover", "instance",
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum InstanceClick {
    #[default]
    Open,
    Select,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum InstanceDblClick {
    #[default]
    Open,
    Launch,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WindowControls {
    #[default]
    Windows,
    Macos,
}

/// Safe, validated interaction flags a theme may pick without running any script.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Behavior {
    pub instance_click: InstanceClick,
    pub instance_dblclick: InstanceDblClick,
    pub window_controls: WindowControls,
    pub controls: ControlStyles,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub modal_views: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OptionKind {
    Toggle,
    Select,
    Range,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OptionChoice {
    pub value: String,
    pub label: String,
}

/// Declarative user-configurable theme setting (rendered natively in Settings, mapped to a CSS
/// custom property and/or `data-opt-<attr>` on `<html>` — zero script).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ThemeOption {
    pub id: String,
    pub label: String,
    #[serde(rename = "type")]
    pub kind: OptionKind,
    pub default: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub css_var: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attr: Option<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub unit: String,
    #[serde(default)]
    pub min: f64,
    #[serde(default)]
    pub max: f64,
    #[serde(default)]
    pub step: f64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub choices: Vec<OptionChoice>,
}

/// Built-in themes: `(id, name, base)`. They live in `ui/tokens.css`.
pub const BUILTIN: [(&str, &str, Base); 2] = [
    ("default", "Тёмная", Base::Dark),
    ("light", "Светлая", Base::Light),
];

/// Screens a theme may replace: every screen of the app and the shell around them (rail,
/// top bar, `main`). Not the plugin host page (`view.addon`) and not the safe-mode screen,
/// which no theme ever loads. A theme can therefore hide anything, including the way to
/// Settings, so recovery does not depend on the themed UI: safe mode (`--safe`, Shift at
/// start, tray) and the Ctrl+Alt+Shift+T shortcut always bring the default theme back.
pub const SCREENS: [&str; 12] = [
    "shell",
    "view.home",
    "view.instance",
    "view.empty",
    "view.create",
    "view.accounts",
    "view.skins",
    "view.discover",
    "view.project",
    "view.author",
    "view.plugins",
    "view.settings",
];

/// Files a theme may ship next to its CSS.
pub const ASSETS: [&str; 10] = [
    "css", "png", "jpg", "jpeg", "webp", "gif", "svg", "woff2", "woff", "ttf",
];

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
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview: Option<String>,
    #[serde(default)]
    pub base: Base,
    #[serde(default)]
    pub style: Style,
    #[serde(default)]
    pub behavior: Behavior,
    #[serde(default)]
    pub tokens: BTreeMap<String, String>,
    #[serde(default)]
    pub css: Vec<String>,
    #[serde(default)]
    pub templates: BTreeMap<String, String>,
    #[serde(default)]
    pub icons: BTreeMap<String, String>,
    #[serde(default)]
    pub options: Vec<ThemeOption>,
    /// Inline localized strings `{ "en": { "key": "Text" }, "ru": { "key": "Текст" } }`.
    #[serde(default)]
    pub strings: BTreeMap<String, BTreeMap<String, String>>,
    /// External locale JSON files `{ "en": "i18n/en.json" }`, merged into `strings` on load.
    #[serde(default)]
    pub i18n: BTreeMap<String, String>,
    /// Interface editor edits shipped with the theme (numbers and known words only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ui: Option<UiCustom>,
}

type R<T> = Result<T, String>;

pub fn dir(data_dir: &Path) -> PathBuf {
    data_dir.join("themes")
}

pub fn builtin(id: &str) -> Option<(&'static str, &'static str, Base)> {
    BUILTIN.iter().copied().find(|b| b.0 == id)
}

pub fn valid_id(id: &str) -> bool {
    (1..=40).contains(&id.len())
        && !id.starts_with('-')
        && !id.ends_with('-')
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// Relative path inside the theme folder with one of `exts`. No `..`, no schemes.
pub fn safe_rel(p: &str, exts: &[&str]) -> bool {
    let lower = p.to_ascii_lowercase();
    !p.is_empty()
        && p.len() <= 120
        && p.split('/').all(|s| {
            !s.is_empty()
                && s != "."
                && s != ".."
                && s.chars()
                    .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
        })
        && exts.iter().any(|e| lower.ends_with(&format!(".{e}")))
}

pub fn check_token(k: &str, v: &str) -> R<()> {
    let key_ok = k.len() > 2
        && k.len() <= 50
        && k.starts_with("--")
        && k[2..]
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    if !key_ok {
        return Err(format!("токен {k}: имя должно быть вида --name"));
    }
    let l = v.to_ascii_lowercase();
    let bad_char = v
        .chars()
        .any(|c| matches!(c, ';' | '{' | '}' | '<' | '>' | '\\') || c.is_control());
    let bad_word = [
        "url(",
        "image-set(",
        "src(",
        "expression",
        "javascript:",
        "@",
    ]
    .iter()
    .any(|b| l.contains(b));
    if v.len() > 200 || bad_char || bad_word {
        return Err(format!("токен {k}: недопустимое значение"));
    }
    Ok(())
}

pub fn check_css(css: &str) -> R<()> {
    if css.len() > 256 * 1024 {
        return Err("CSS больше 256 КБ".into());
    }
    // Comments are dropped first (to nothing, so `u/**/rl(` turns into `url(` and is checked:
    // stricter than the browser, never looser).
    let l = strip_comments(&css.to_ascii_lowercase());
    // Backslash is banned outright: CSS escapes could spell `url(` invisibly.
    for bad in [
        "\\",
        "@import",
        "expression(",
        "javascript:",
        "behavior:",
        "-moz-binding",
        "image-set(",
        "src(",
        "</",
    ] {
        if l.contains(bad) {
            return Err(format!("CSS: запрещено «{bad}»"));
        }
    }
    let mut rest = l.as_str();
    while let Some(i) = rest.find("url(") {
        let after = &rest[i + 4..];
        let end = after.find(')').ok_or("CSS: незакрытый url(")?;
        let arg = after[..end].trim().trim_matches(|c| c == '"' || c == '\'');
        if !arg.starts_with("data:image/") && !safe_rel(arg, &ASSETS) {
            return Err(format!("CSS: url({arg}) — можно только файлы темы"));
        }
        rest = &after[end..];
    }
    Ok(())
}

/// Removes `/* … */`; an unterminated comment runs to the end, as in browsers.
fn strip_comments(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find("/*") {
        out.push_str(&rest[..i]);
        match rest[i + 2..].find("*/") {
            Some(e) => rest = &rest[i + 2 + e + 2..],
            None => return out,
        }
    }
    out.push_str(rest);
    out
}

pub fn check_template(html: &str) -> R<()> {
    if html.len() > 128 * 1024 {
        return Err("шаблон больше 128 КБ".into());
    }
    let l = html.to_ascii_lowercase();
    for tag in [
        "<script",
        "<iframe",
        "<frame",
        "<object",
        "<embed",
        "<link",
        "<meta",
        "<base",
        "<style",
        "<form",
        "<foreignobject",
        "<animate",
        "<set",
        "<math",
        "<portal",
    ] {
        if l.contains(tag) {
            return Err(format!("шаблон: тег {tag}> запрещён"));
        }
    }
    for bad in [
        "javascript:",
        "vbscript:",
        "srcdoc",
        "srcset",
        "formaction",
        "xlink:href",
    ] {
        if l.contains(bad) {
            return Err(format!("шаблон: «{bad}» запрещено"));
        }
    }
    // Walk real tags and their attributes (like the HTML tokenizer), so text such as
    // `alt="one = two"` or prose outside tags is never mistaken for an attribute.
    let b = l.as_bytes();
    let n = b.len();
    let ws = |c: u8| c.is_ascii_whitespace();
    let mut i = 0;
    while i < n {
        if b[i] != b'<' {
            i += 1;
            continue;
        }
        i += 1;
        if l[i..].starts_with("!--") {
            match l[i..].find("-->") {
                Some(e) => {
                    i += e + 3;
                    continue;
                }
                None => break,
            }
        }
        while i < n && !(ws(b[i]) || b[i] == b'/' || b[i] == b'>') {
            i += 1;
        }
        loop {
            while i < n && (ws(b[i]) || b[i] == b'/') {
                i += 1;
            }
            if i >= n || b[i] == b'>' {
                i += 1;
                break;
            }
            let s = i;
            while i < n && !(ws(b[i]) || matches!(b[i], b'/' | b'>' | b'=')) {
                i += 1;
            }
            let name = &l[s..i];
            let mut j = i;
            while j < n && ws(b[j]) {
                j += 1;
            }
            let mut val = "";
            if j < n && b[j] == b'=' {
                j += 1;
                while j < n && ws(b[j]) {
                    j += 1;
                }
                if j < n && (b[j] == b'"' || b[j] == b'\'') {
                    let q = b[j] as char;
                    let vs = j + 1;
                    let ve = l[vs..].find(q).map_or(n, |e| vs + e);
                    val = &l[vs..ve];
                    i = (ve + 1).min(n);
                } else {
                    let vs = j;
                    while j < n && !(ws(b[j]) || b[j] == b'>') {
                        j += 1;
                    }
                    val = &l[vs..j];
                    i = j;
                }
            }
            check_attr(name, val)?;
        }
    }
    Ok(())
}

fn check_attr(name: &str, val: &str) -> R<()> {
    if name.starts_with("on") {
        return Err(format!("шаблон: обработчик {name}= запрещён"));
    }
    if name == "style" {
        return Err("шаблон: атрибут style запрещён — стили только в CSS темы".into());
    }
    if matches!(
        name,
        "href" | "src" | "action" | "background" | "poster" | "data"
    ) {
        let v = val.trim();
        if !(v.is_empty() || v.starts_with('#') || safe_rel(v, &ASSETS)) {
            return Err(format!("шаблон: {name}=\"{v}\" — только файлы темы или #"));
        }
    }
    Ok(())
}

fn read_text(data_dir: &Path, id: &str, rel: &str, max: u64) -> R<String> {
    let p = file(data_dir, id, rel).ok_or(format!("{rel}: файл не найден"))?;
    let len = fs::metadata(&p).map_err(|e| format!("{rel}: {e}"))?.len();
    if len > max {
        return Err(format!("{rel}: слишком большой файл"));
    }
    fs::read_to_string(&p).map_err(|e| format!("{rel}: {e}"))
}

/// A file of theme `id`, only if it really lies inside that theme's folder.
pub fn file(data_dir: &Path, id: &str, rel: &str) -> Option<PathBuf> {
    if !valid_id(id) || !(safe_rel(rel, &ASSETS) || safe_rel(rel, &["html", "json"])) {
        return None;
    }
    let root = dir(data_dir).join(id).canonicalize().ok()?;
    let p = root.join(rel).canonicalize().ok()?;
    (p.starts_with(&root) && p.is_file()).then_some(p)
}

fn valid_slug(s: &str, max: usize, allow_dot: bool) -> bool {
    !s.is_empty()
        && s.len() <= max
        && s.bytes()
            .next()
            .is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        && s.chars().all(|c| {
            c.is_ascii_lowercase()
                || c.is_ascii_digit()
                || c == '-'
                || c == '_'
                || (allow_dot && c == '.')
        })
}

const OPT_UNITS: [&str; 6] = ["", "px", "%", "rem", "em", "ms"];

fn check_option_def(o: &ThemeOption) -> R<()> {
    if !valid_slug(&o.id, 32, false) {
        return Err(format!("options.{}: неверный id опции", o.id));
    }
    if o.label.trim().is_empty() || o.label.chars().count() > 60 {
        return Err(format!("options.{}: label от 1 до 60 символов", o.id));
    }
    if let Some(var) = &o.css_var {
        check_token(var, "0")?;
    }
    if let Some(attr) = &o.attr {
        if !valid_slug(attr, 32, false) {
            return Err(format!("options.{}: неверный attr «{attr}»", o.id));
        }
    }
    if !OPT_UNITS.contains(&o.unit.as_str()) {
        return Err(format!(
            "options.{}: недопустимая единица «{}»",
            o.id, o.unit
        ));
    }
    match o.kind {
        OptionKind::Toggle => {
            if !o.default.is_boolean() {
                return Err(format!("options.{}: для toggle нужен bool", o.id));
            }
        }
        OptionKind::Range => {
            if !o.min.is_finite()
                || !o.max.is_finite()
                || !o.step.is_finite()
                || o.min >= o.max
                || o.step <= 0.0
            {
                return Err(format!("options.{}: неверный диапазон min/max/step", o.id));
            }
            let Some(v) = o.default.as_f64() else {
                return Err(format!("options.{}: для range нужно число", o.id));
            };
            if !v.is_finite() || v < o.min || v > o.max {
                return Err(format!("options.{}: default вне диапазона", o.id));
            }
        }
        OptionKind::Select => {
            if !(2..=16).contains(&o.choices.len()) {
                return Err(format!("options.{}: для select нужно 2–16 вариантов", o.id));
            }
            for c in &o.choices {
                if c.value.is_empty() || c.label.trim().is_empty() || c.label.chars().count() > 60 {
                    return Err(format!("options.{}: пустой вариант выбора", o.id));
                }
                // Reuse CSS token value guard so choice values can safely enter CSS vars / attrs.
                check_token("--opt", &c.value)?;
            }
            let Some(def) = o.default.as_str() else {
                return Err(format!("options.{}: для select нужна строка", o.id));
            };
            if !o.choices.iter().any(|c| c.value == def) {
                return Err(format!(
                    "options.{}: default «{def}» не найден в choices",
                    o.id
                ));
            }
        }
    }
    Ok(())
}

/// Resolves saved option overrides against a theme's declared defaults.
pub fn resolve_options(
    m: &Manifest,
    saved: Option<&BTreeMap<String, Value>>,
) -> BTreeMap<String, Value> {
    let mut out = BTreeMap::new();
    for o in &m.options {
        let v = saved
            .and_then(|s| s.get(&o.id))
            .filter(|v| option_value_ok(o, v))
            .cloned()
            .unwrap_or_else(|| o.default.clone());
        out.insert(o.id.clone(), v);
    }
    out
}

fn option_value_ok(o: &ThemeOption, v: &Value) -> bool {
    match o.kind {
        OptionKind::Toggle => v.is_boolean(),
        OptionKind::Range => v
            .as_f64()
            .is_some_and(|n| n.is_finite() && n >= o.min && n <= o.max),
        OptionKind::Select => v
            .as_str()
            .is_some_and(|s| o.choices.iter().any(|c| c.value == s)),
    }
}

/// Validates a partial map of option values against a theme's manifest.
pub fn validate_option_patch(
    m: &Manifest,
    patch: &BTreeMap<String, Value>,
) -> R<BTreeMap<String, Value>> {
    let mut clean = BTreeMap::new();
    for (k, v) in patch {
        let opt = m
            .options
            .iter()
            .find(|o| o.id == *k)
            .ok_or_else(|| format!("options: неизвестная опция «{k}»"))?;
        if !option_value_ok(opt, v) {
            return Err(format!("options.{k}: недопустимое значение"));
        }
        clean.insert(k.clone(), v.clone());
    }
    Ok(clean)
}

type FileStamp = (Option<SystemTime>, u64);

fn file_stamp(p: &Path) -> FileStamp {
    fs::metadata(p)
        .map(|m| (m.modified().ok(), m.len()))
        .unwrap_or((None, 0))
}

type ThemeCacheEntry = (Vec<(PathBuf, FileStamp)>, Manifest);
type ThemeCacheMap = HashMap<(PathBuf, String), ThemeCacheEntry>;

fn theme_cache() -> &'static Mutex<ThemeCacheMap> {
    static CACHE: OnceLock<Mutex<ThemeCacheMap>> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

/// Loads and fully checks an installed theme, memoized while its manifest, CSS
/// and template files are unchanged on disk.
pub fn load(data_dir: &Path, id: &str) -> R<Manifest> {
    if !valid_id(id) {
        return Err("неверный id темы".into());
    }
    const MAX_CACHE: usize = 128;
    let cache = theme_cache();
    let key = (data_dir.to_path_buf(), id.to_owned());
    if let Some((stamps, m)) = cache.lock().unwrap_or_else(|e| e.into_inner()).get(&key) {
        if stamps.iter().all(|(p, st)| file_stamp(p) == *st) {
            return Ok(m.clone());
        }
    }
    let manifest_path = file(data_dir, id, "theme.json").ok_or("theme.json: файл не найден")?;
    let mut stamps = vec![(manifest_path.clone(), file_stamp(&manifest_path))];
    let text = read_text(data_dir, id, "theme.json", 64 * 1024)?;
    let m: Manifest = serde_json::from_str(&text).map_err(|e| format!("theme.json: {e}"))?;
    if m.id != id {
        return Err("id в theme.json не совпадает с именем папки".into());
    }
    if builtin(id).is_some() {
        return Err("id занят встроенной темой".into());
    }
    if m.name.trim().is_empty() || m.name.chars().count() > 60 {
        return Err("name: от 1 до 60 символов".into());
    }
    if m.description.chars().count() > 240 {
        return Err("description: не длиннее 240 символов".into());
    }
    if m.tags.len() > 8
        || m.tags
            .iter()
            .any(|t| t.trim().is_empty() || t.chars().count() > 24)
    {
        return Err("tags: до 8 тегов, каждый до 24 символов".into());
    }
    if let Some(pv) = &m.preview {
        if !safe_rel(pv, &["png", "jpg", "jpeg", "webp"]) || file(data_dir, id, pv).is_none() {
            return Err(format!("preview: {pv} — нужен файл изображения темы"));
        }
    }
    let mut m = m;
    if let Some(u) = m.ui.take() {
        m.ui = Some(u.checked().map_err(|e| format!("theme.json: {e}"))?);
    }
    if m.behavior.modal_views.len() > MODAL_VIEWS.len()
        || m.behavior
            .modal_views
            .iter()
            .any(|v| !MODAL_VIEWS.contains(&v.as_str()))
    {
        return Err("behavior.modal_views: неизвестный экран".into());
    }
    let valid_loc = |loc: &str| {
        (2..=8).contains(&loc.len()) && loc.chars().all(|c| c.is_ascii_lowercase() || c == '-')
    };
    if m.i18n.len() > 16 {
        return Err("i18n: не больше 16 языков".into());
    }
    for (loc, rel) in &m.i18n {
        if !valid_loc(loc) {
            return Err(format!("i18n: неверный код языка «{loc}»"));
        }
        if !safe_rel(rel, &["json"]) {
            return Err(format!("i18n.{loc}: нужен относительный .json файл темы"));
        }
        let ip = file(data_dir, id, rel).ok_or(format!("i18n.{loc}: файл {rel} не найден"))?;
        stamps.push((ip.clone(), file_stamp(&ip)));
        let raw = read_text(data_dir, id, rel, 64 * 1024)?;
        let map: BTreeMap<String, String> =
            serde_json::from_str(&raw).map_err(|e| format!("i18n.{loc}: {e}"))?;
        let entry = m.strings.entry(loc.clone()).or_default();
        for (k, v) in map {
            entry.entry(k).or_insert(v);
        }
    }
    if m.strings.len() > 16 {
        return Err("strings: не больше 16 языков".into());
    }
    for (loc, map) in &m.strings {
        if !valid_loc(loc) {
            return Err(format!("strings: неверный код языка «{loc}»"));
        }
        if map.len() > 256 {
            return Err(format!("strings.{loc}: не больше 256 строк"));
        }
        for (k, v) in map {
            if k.is_empty()
                || k.chars().count() > 80
                || k.chars().any(char::is_control)
                || v.chars().count() > 400
                || v.chars().any(char::is_control)
            {
                return Err(format!("strings.{loc}: недопустимая строка «{k}»"));
            }
        }
    }
    if m.tokens.len() > 300 || m.css.len() > 8 {
        return Err("слишком много токенов или CSS-файлов".into());
    }
    for (k, v) in &m.tokens {
        check_token(k, v)?;
    }
    if m.icons.len() > 64 {
        return Err("icons: не больше 64 иконок".into());
    }
    for (slot, rel) in &m.icons {
        if !valid_slug(slot, 32, true) {
            return Err(format!("icons: неверный слот «{slot}»"));
        }
        if !safe_rel(rel, &["svg", "png", "webp"]) {
            return Err(format!("icons.{slot}: нужен svg/png/webp файл темы"));
        }
        let ip = file(data_dir, id, rel).ok_or(format!("icons.{slot}: файл {rel} не найден"))?;
        stamps.push((ip.clone(), file_stamp(&ip)));
    }
    if m.options.len() > 24 {
        return Err("options: не больше 24 опций".into());
    }
    let mut seen_opts = std::collections::HashSet::new();
    for o in &m.options {
        check_option_def(o)?;
        if !seen_opts.insert(o.id.as_str()) {
            return Err(format!("options: дублирующийся id «{}»", o.id));
        }
    }
    for c in &m.css {
        if !safe_rel(c, &["css"]) {
            return Err(format!("css: {c} — нужен относительный путь к .css"));
        }
        let cp = file(data_dir, id, c).ok_or(format!("{c}: файл не найден"))?;
        stamps.push((cp, file_stamp(&dir(data_dir).join(id).join(c))));
        check_css(&read_text(data_dir, id, c, 256 * 1024)?)?;
    }
    for (screen, t) in &m.templates {
        if !SCREENS.contains(&screen.as_str()) {
            return Err(format!("templates: экран {screen} нельзя заменить"));
        }
        if !safe_rel(t, &["html"]) {
            return Err(format!("templates: {t} — нужен относительный путь к .html"));
        }
        let tp = file(data_dir, id, t).ok_or(format!("{t}: файл не найден"))?;
        stamps.push((tp.clone(), file_stamp(&tp)));
        let html = read_text(data_dir, id, t, 128 * 1024)?;
        check_template(&html)?;
        // All screens live inside `main`: a shell without it would be an empty window.
        if screen == "shell"
            && !html.contains("data-use=\"main\"")
            && !html.contains("data-use='main'")
        {
            return Err(
                "templates: в shell нужен <div data-use=\"main\"></div>, иначе экранов не будет"
                    .into(),
            );
        }
    }
    let mut g = cache.lock().unwrap_or_else(|e| e.into_inner());
    if g.len() >= MAX_CACHE && !g.contains_key(&key) {
        g.clear();
    }
    g.insert(key, (stamps, m.clone()));
    Ok(m)
}

fn builtin_json(b: (&str, &str, Base)) -> Value {
    json!({ "id": b.0, "name": b.1, "base": b.2, "style": Style::Extend,
            "behavior": Behavior::default(), "builtin": true,
            "tokens": {}, "css": [], "templates": [], "icons": {},
            "strings": {}, "options": [], "option_values": {}, "ui": null })
}

/// Hash of the installed theme's files (see `signing::tree_hash`); `None` if it is not installed.
pub fn tree_hash(data_dir: &Path, id: &str) -> Option<String> {
    if builtin(id).is_some() || !valid_id(id) {
        return None;
    }
    crate::signing::tree_hash(&dir(data_dir).join(id))
}

/// The theme the UI should apply now. A broken theme falls back to the default one.
pub fn current(data_dir: &Path, active: &str) -> Value {
    current_with_options(data_dir, active, None)
}

/// Same as [`current`], merging the user's saved per-theme option values.
pub fn current_with_options(
    data_dir: &Path,
    active: &str,
    saved_options: Option<&BTreeMap<String, Value>>,
) -> Value {
    if let Some(b) = builtin(active) {
        return builtin_json(b);
    }
    match load(data_dir, active) {
        Ok(m) => {
            let option_values = resolve_options(&m, saved_options);
            json!({
                "id": m.id, "name": m.name, "version": m.version, "author": m.author,
                "description": m.description, "tags": m.tags, "preview": m.preview,
                "base": m.base, "style": m.style, "behavior": m.behavior, "builtin": false,
                "tokens": m.tokens, "css": m.css, "icons": m.icons, "strings": m.strings,
                "options": m.options, "option_values": option_values, "ui": m.ui,
                "templates": m.templates.keys().collect::<Vec<_>>(),
            })
        }
        Err(e) => {
            let mut v = builtin_json(BUILTIN[0]);
            v["fallback"] = json!({ "theme": active, "error": e });
            v
        }
    }
}

/// Deletes an installed custom theme folder and drops it from the load cache.
pub fn remove(data_dir: &Path, id: &str) -> R<()> {
    if !valid_id(id) || builtin(id).is_some() {
        return Err("встроенную тему нельзя удалить".into());
    }
    let target = dir(data_dir).join(id);
    if !target.is_dir() {
        return Err("тема не найдена".into());
    }
    fs::remove_dir_all(&target).map_err(|e| format!("удаление темы: {e}"))?;
    theme_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(&(data_dir.to_path_buf(), id.to_owned()));
    Ok(())
}

/// Lightweight directory mtime/size stamp used by Theme Dev Mode for live reload.
pub fn watch_stamp(data_dir: &Path, id: &str) -> Option<String> {
    if !valid_id(id) || builtin(id).is_some() {
        return None;
    }
    let root = dir(data_dir).join(id);
    if !root.is_dir() {
        return None;
    }
    let mut files = Vec::new();
    collect(&root, "", 0, &mut files).ok()?;
    let mut max_ms = 0u128;
    let mut bytes = 0u64;
    for rel in &files {
        if let Ok(md) = fs::metadata(root.join(rel)) {
            bytes = bytes.saturating_add(md.len());
            if let Ok(t) = md.modified() {
                if let Ok(d) = t.duration_since(std::time::UNIX_EPOCH) {
                    max_ms = max_ms.max(d.as_millis());
                }
            }
        }
    }
    Some(format!("{}-{max_ms}-{bytes}", files.len()))
}

/// Scaffolds a ready-to-edit starter theme in `<data>/themes/<id>/` (`palette` | `layout` | `bare`).
pub fn create_starter(data_dir: &Path, name: &str, kind: &str) -> R<String> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 60 {
        return Err("название: от 1 до 60 символов".into());
    }
    if !matches!(kind, "palette" | "layout" | "bare" | "blank") {
        return Err("шаблон: ожидается palette, layout, bare или blank".into());
    }
    let id = new_id(data_dir, name);
    let to = dir(data_dir).join(&id);
    fs::create_dir_all(&to).map_err(|e| e.to_string())?;
    let mut templates = BTreeMap::new();
    let style = match kind {
        "bare" => Style::Bare,
        "blank" => Style::Blank,
        _ => Style::Extend,
    };
    let css_body = match kind {
        "palette" => "/* Custom palette overrides */\n:root {\n  --accent: #7dd3fc;\n  --on-accent: #07131a;\n}\n",
        "layout" => "/* Custom shell layout */\n.custom-bar {\n  display: flex;\n  align-items: center;\n  gap: 8px;\n  padding: 6px 12px;\n  background: var(--surface-2);\n  border-bottom: 1px solid var(--line);\n}\n",
        _ => "/* Bare/Blank theme: full visual control from a clean canvas */\n:root {\n  --bg: #111318;\n  --surface-1: #181b22;\n  --surface-2: #222631;\n  --text: #f4f6fb;\n  --text-2: #a9b1c6;\n  --accent: #38bdf8;\n  --on-accent: #07131a;\n}\n.bare-shell { display: grid; grid-template-rows: 44px 1fr; height: 100vh; background: var(--bg); color: var(--text); }\n.bare-top { display: flex; align-items: center; gap: 10px; padding: 0 12px; background: var(--surface-1); }\n.bare-top .spacer { flex: 1; }\n",
    };
    if matches!(kind, "layout" | "bare" | "blank") {
        templates.insert("shell".into(), "shell.html".into());
        let shell_html = if matches!(kind, "bare" | "blank") {
            "<div class=\"bare-shell\">\n  <div class=\"bare-top\" data-tauri-drag-region>\n    <div data-use=\"topbar.nav\"></div>\n    <div data-use=\"topbar.crumbs\"></div>\n    <div class=\"spacer\" data-tauri-drag-region></div>\n    <div data-use=\"account-button\"></div>\n    <div data-use=\"topbar.window\"></div>\n  </div>\n  <div data-use=\"main\"></div>\n</div>\n"
        } else {
            "<div data-use=\"rail\"></div>\n<div data-use=\"topbar\"></div>\n<div data-use=\"main\"></div>\n"
        };
        fs::write(to.join("shell.html"), shell_html).map_err(|e| e.to_string())?;
    }
    fs::write(to.join("theme.css"), css_body).map_err(|e| e.to_string())?;
    let m = Manifest {
        id: id.clone(),
        name: name.to_owned(),
        version: "0.1.0".into(),
        author: "You".into(),
        description: String::new(),
        tags: vec![kind.to_owned()],
        preview: None,
        base: Base::Dark,
        style,
        behavior: Behavior::default(),
        tokens: BTreeMap::new(),
        css: vec!["theme.css".into()],
        templates,
        icons: BTreeMap::new(),
        options: Vec::new(),
        strings: BTreeMap::new(),
        i18n: BTreeMap::new(),
        ui: None,
    };
    let res = serde_json::to_vec_pretty(&m)
        .map_err(|e| e.to_string())
        .and_then(|j| fs::write(to.join("theme.json"), j).map_err(|e| e.to_string()))
        .and_then(|_| load(data_dir, &id).map(|_| ()));
    if let Err(e) = res {
        let _ = fs::remove_dir_all(&to);
        return Err(e);
    }
    Ok(id)
}

/// Built-in themes first, then installed ones (broken ones listed with `error`).
pub fn list(data_dir: &Path) -> Vec<Value> {
    let mut out: Vec<Value> = BUILTIN.iter().map(|b| builtin_json(*b)).collect();
    let mut ids: Vec<String> = fs::read_dir(dir(data_dir))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().is_dir())
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| valid_id(n))
        .collect();
    ids.sort();
    for id in ids {
        out.push(match load(data_dir, &id) {
            Ok(m) => json!({
                "id": m.id, "name": m.name, "version": m.version, "author": m.author,
                "description": m.description, "tags": m.tags, "preview": m.preview,
                "base": m.base, "style": m.style, "behavior": m.behavior,
                "builtin": false, "has_options": !m.options.is_empty(),
                "templates": m.templates.keys().collect::<Vec<_>>(),
            }),
            Err(e) => json!({ "id": id, "name": id, "builtin": false, "error": e }),
        });
    }
    out
}

/// Checked HTML of the active theme's template for `screen`, if it has one.
pub fn template(data_dir: &Path, active: &str, screen: &str) -> R<Option<String>> {
    if builtin(active).is_some() {
        return Ok(None);
    }
    let m = load(data_dir, active)?;
    let Some(rel) = m.templates.get(screen) else {
        return Ok(None);
    };
    let html = read_text(data_dir, active, rel, 128 * 1024)?;
    check_template(&html)?;
    Ok(Some(html))
}

/// Folder-safe id from a display name; unique among installed and built-in themes.
pub fn new_id(data_dir: &Path, name: &str) -> String {
    const RU: [(&str, &str); 33] = [
        ("а", "a"),
        ("б", "b"),
        ("в", "v"),
        ("г", "g"),
        ("д", "d"),
        ("е", "e"),
        ("ё", "e"),
        ("ж", "zh"),
        ("з", "z"),
        ("и", "i"),
        ("й", "y"),
        ("к", "k"),
        ("л", "l"),
        ("м", "m"),
        ("н", "n"),
        ("о", "o"),
        ("п", "p"),
        ("р", "r"),
        ("с", "s"),
        ("т", "t"),
        ("у", "u"),
        ("ф", "f"),
        ("х", "h"),
        ("ц", "c"),
        ("ч", "ch"),
        ("ш", "sh"),
        ("щ", "sch"),
        ("ъ", ""),
        ("ы", "y"),
        ("ь", ""),
        ("э", "e"),
        ("ю", "yu"),
        ("я", "ya"),
    ];
    let mut slug = String::new();
    for c in name.to_lowercase().chars() {
        let mut b = [0u8; 4];
        let cs: &str = c.encode_utf8(&mut b);
        let t = RU.iter().find(|(k, _)| *k == cs).map(|(_, v)| *v);
        match t {
            Some(v) => slug.push_str(v),
            None if c.is_ascii_alphanumeric() => slug.push(c),
            None => {
                if !slug.ends_with('-') {
                    slug.push('-')
                }
            }
        }
    }
    let base: String = slug.trim_matches('-').chars().take(32).collect();
    let base = if base.trim_matches('-').is_empty() {
        "theme".to_string()
    } else {
        base.trim_end_matches('-').to_string()
    };
    let free = |id: &str| builtin(id).is_none() && !dir(data_dir).join(id).exists();
    if free(&base) {
        return base;
    }
    (2..1000)
        .map(|n| format!("{base}-{n}"))
        .find(|id| free(id))
        .unwrap_or_else(|| format!("{base}-x"))
}

fn copy_tree(from: &Path, to: &Path, depth: u8) -> std::io::Result<()> {
    fs::create_dir_all(to)?;
    for e in fs::read_dir(from)?.flatten() {
        let (src, dst) = (e.path(), to.join(e.file_name()));
        let ft = e.file_type()?;
        if ft.is_dir() && depth < 4 {
            copy_tree(&src, &dst, depth + 1)?;
        } else if ft.is_file() {
            fs::copy(&src, &dst)?;
        }
    }
    Ok(())
}

/// Saves the active theme plus `ui` as a new installed theme named `name`; returns its id.
/// Saves the active theme plus the editor's edits (`ui`) and the user's base
/// colours (`tokens`, already resolved to CSS custom properties) as a new theme.
pub fn save(
    data_dir: &Path,
    active: &str,
    name: &str,
    ui: UiCustom,
    tokens: BTreeMap<String, String>,
) -> R<String> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 60 {
        return Err("название: от 1 до 60 символов".into());
    }
    if tokens.len() > 60 {
        return Err("слишком много цветов".into());
    }
    for (k, v) in &tokens {
        check_token(k, v)?;
    }
    let id = new_id(data_dir, name);
    let to = dir(data_dir).join(&id);
    let mut m = match builtin(active) {
        Some(b) => Manifest {
            id: String::new(),
            name: String::new(),
            version: String::new(),
            author: String::new(),
            description: String::new(),
            tags: Vec::new(),
            preview: None,
            base: b.2,
            style: Style::Extend,
            behavior: Behavior::default(),
            tokens: BTreeMap::new(),
            css: vec![],
            templates: BTreeMap::new(),
            icons: BTreeMap::new(),
            options: Vec::new(),
            strings: BTreeMap::new(),
            i18n: BTreeMap::new(),
            ui: None,
        },
        None => {
            let m = load(data_dir, active)?;
            copy_tree(&dir(data_dir).join(active), &to, 0)
                .map_err(|e| format!("копирование темы: {e}"))?;
            m
        }
    };
    let ui = m.ui.take().unwrap_or_default().layered(&ui).checked()?;
    m.ui = (ui != UiCustom::default()).then_some(ui);
    m.tokens.extend(tokens);
    m.id = id.clone();
    m.name = name.to_string();
    m.version = "1.0.0".into();
    let res = fs::create_dir_all(&to)
        .map_err(|e| e.to_string())
        .and_then(|_| serde_json::to_vec_pretty(&m).map_err(|e| e.to_string()))
        .and_then(|j| fs::write(to.join("theme.json"), j).map_err(|e| e.to_string()))
        .and_then(|_| load(data_dir, &id).map(|_| ()));
    if let Err(e) = res {
        let _ = fs::remove_dir_all(&to);
        return Err(e);
    }
    Ok(id)
}

/// Files a `.lanetheme` archive may carry: the manifest, templates, assets and a readme.
const PACKAGE: [&str; 14] = [
    "json", "html", "css", "png", "jpg", "jpeg", "webp", "gif", "svg", "woff2", "woff", "ttf",
    "md", "txt",
];
const MAX_FILES: usize = 512;
const MAX_BYTES: u64 = 32 << 20;

/// Archive litter added by file managers; skipped, never installed.
fn junk(n: &str) -> bool {
    n.starts_with("__MACOSX/")
        || n.rsplit('/')
            .next()
            .is_some_and(|b| matches!(b, ".DS_Store" | "Thumbs.db" | "desktop.ini"))
}

/// Installs a theme from a `.lanetheme` archive (zip): `theme.json` at the top of the
/// archive or inside one top folder. An installed theme with the same id is
/// replaced only if the new one passes every check; otherwise the old one stays.
pub fn install_zip(data_dir: &Path, zip_path: &Path) -> R<String> {
    use std::io::Read;
    let f = fs::File::open(zip_path).map_err(|_| "файл не найден".to_string())?;
    let mut z = zip::ZipArchive::new(f).map_err(|_| "это не файл темы (.lanetheme)".to_string())?;
    if z.len() > MAX_FILES {
        return Err(format!("в архиве больше {MAX_FILES} файлов"));
    }
    let names: Vec<String> = (0..z.len())
        .filter_map(|i| z.by_index(i).ok().map(|e| e.name().replace('\\', "/")))
        .filter(|n| !junk(n))
        .collect();
    let prefix = if names.iter().any(|n| n == "theme.json") {
        String::new()
    } else {
        let top = names
            .first()
            .and_then(|n| n.split('/').next())
            .unwrap_or_default()
            .to_owned();
        let p = format!("{top}/");
        if top.is_empty()
            || !names.iter().all(|n| n.starts_with(&p))
            || !names.iter().any(|n| *n == format!("{p}theme.json"))
        {
            return Err("в архиве нет theme.json".into());
        }
        p
    };
    let mut raw = Vec::new();
    z.by_name(&format!("{prefix}theme.json"))
        .map_err(|_| "в архиве нет theme.json".to_string())?
        .take(64 * 1024 + 1)
        .read_to_end(&mut raw)
        .map_err(|e| format!("theme.json: {e}"))?;
    let id = serde_json::from_slice::<Value>(&raw)
        .ok()
        .and_then(|v| v["id"].as_str().map(str::to_owned))
        .filter(|id| valid_id(id) && builtin(id).is_none())
        .ok_or("theme.json: неверный id")?;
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
    use std::io::Read;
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
        if !safe_rel(&rel, &PACKAGE) {
            return Err(format!("{rel}: недопустимое имя или тип файла"));
        }
        let mut data = Vec::new();
        (&mut e)
            .take(MAX_BYTES + 1)
            .read_to_end(&mut data)
            .map_err(|_| "архив повреждён".to_string())?;
        total += data.len() as u64;
        if total > MAX_BYTES {
            return Err("тема больше 32 МБ".into());
        }
        let out = to.join(&rel);
        if let Some(d) = out.parent() {
            fs::create_dir_all(d).map_err(|e| e.to_string())?;
        }
        fs::write(&out, data).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Packs installed theme `id` into a `.lanetheme` archive (zip with `theme.json` at the top).
pub fn export_zip(data_dir: &Path, id: &str, out: &Path) -> R<()> {
    use std::io::Write;
    load(data_dir, id)?;
    let root = dir(data_dir).join(id);
    let mut files = Vec::new();
    collect(&root, "", 0, &mut files).map_err(|e| e.to_string())?;
    let mut part = out.as_os_str().to_owned();
    part.push(format!(".{}.lanetheme-part", uuid::Uuid::new_v4()));
    let part = PathBuf::from(part);
    let res = (|| -> R<()> {
        let f = fs::File::create(&part).map_err(|e| e.to_string())?;
        let mut w = zip::ZipWriter::new(f);
        let o = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        for rel in &files {
            let data = fs::read(root.join(rel)).map_err(|e| format!("{rel}: {e}"))?;
            w.start_file(rel.as_str(), o).map_err(|e| e.to_string())?;
            w.write_all(&data).map_err(|e| e.to_string())?;
        }
        let f = w.finish().map_err(|e| e.to_string())?;
        f.sync_all().map_err(|e| e.to_string())?;
        Ok(())
    })();
    match res {
        Ok(()) => fs::rename(&part, out).map_err(|e| e.to_string()),
        Err(e) => {
            let _ = fs::remove_file(&part);
            Err(e)
        }
    }
}

fn collect(d: &Path, pre: &str, depth: u8, out: &mut Vec<String>) -> std::io::Result<()> {
    if depth > 6 {
        return Ok(());
    }
    let mut es: Vec<_> = fs::read_dir(d)?.flatten().collect();
    es.sort_by_key(|e| e.file_name());
    for e in es {
        let name = e.file_name().to_string_lossy().into_owned();
        let rel = if pre.is_empty() {
            name
        } else {
            format!("{pre}/{name}")
        };
        let t = e.file_type()?;
        if t.is_symlink() {
            continue;
        }
        if t.is_dir() {
            collect(&e.path(), &rel, depth + 1, out)?;
        } else if t.is_file() && safe_rel(&rel, &PACKAGE) {
            out.push(rel);
        }
        if out.len() > MAX_FILES {
            return Err(std::io::Error::other("слишком много файлов"));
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

    const M: &str = r##"{"id":"neon","name":"Неон","base":"dark","tokens":{"--accent":"#ff2a6d"},"css":["theme.css"]}"##;

    #[test]
    fn installs_replaces_rolls_back_and_exports() {
        let d = std::env::temp_dir().join(format!("fl-tinst-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&d).unwrap();
        let z = d.join("a.lanetheme");
        let css = |d: &Path| fs::read_to_string(dir(d).join("neon/theme.css")).unwrap();
        // One top folder, with macOS litter around it.
        zip_of(
            &z,
            &[
                ("neon/theme.json", M),
                ("neon/theme.css", "a{color:red}"),
                ("__MACOSX/neon/._theme.css", "x"),
            ],
        );
        assert_eq!(install_zip(&d, &z).unwrap(), "neon");
        // Flat layout replaces in place.
        zip_of(
            &z,
            &[
                ("theme.json", M),
                ("theme.css", "a{color:blue}"),
                ("README.md", "hi"),
            ],
        );
        assert_eq!(install_zip(&d, &z).unwrap(), "neon");
        assert!(css(&d).contains("blue"));
        // A broken update keeps the working theme.
        zip_of(&z, &[("theme.json", M), ("theme.css", "@import 'x.css';")]);
        assert!(install_zip(&d, &z).is_err());
        assert!(css(&d).contains("blue"));
        // Built-in ids, escaping paths, scripts and non-archives are refused.
        zip_of(&z, &[("theme.json", r#"{"id":"default","name":"x"}"#)]);
        assert!(install_zip(&d, &z).is_err());
        zip_of(
            &z,
            &[
                ("theme.json", M),
                ("theme.css", "a{}"),
                ("../evil.css", "a{}"),
            ],
        );
        assert!(install_zip(&d, &z).is_err());
        zip_of(
            &z,
            &[
                ("theme.json", M),
                ("theme.css", "a{}"),
                ("x.js", "alert(1)"),
            ],
        );
        assert!(install_zip(&d, &z).is_err());
        zip_of(&z, &[("readme.txt", "no manifest")]);
        assert!(install_zip(&d, &z).is_err());
        fs::write(&z, "nope").unwrap();
        assert!(install_zip(&d, &z).is_err());
        assert!(css(&d).contains("blue"));
        // Export round-trips.
        let out = d.join("neon.lanetheme");
        export_zip(&d, "neon", &out).unwrap();
        fs::remove_dir_all(dir(&d).join("neon")).unwrap();
        assert_eq!(install_zip(&d, &out).unwrap(), "neon");
        assert_eq!(load(&d, "neon").unwrap().tokens["--accent"], "#ff2a6d");
        assert!(dir(&d).join("neon/README.md").is_file());
        assert!(export_zip(&d, "default", &out).is_err());
        // No temporary folders are left behind.
        let left: Vec<_> = fs::read_dir(dir(&d))
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with('.'))
            .collect();
        assert!(left.is_empty());
        let _ = fs::remove_dir_all(&d);
    }
}

#[cfg(test)]
mod save_tests {
    use super::*;

    #[test]
    fn saves_editor_edits_as_a_theme() {
        let d = std::env::temp_dir().join(format!("fl-theme-save-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        let ui: UiCustom = serde_json::from_value(json!({ "radius": { "card": 150 } })).unwrap();
        let id = save(&d, "light", "Моя тема", ui, BTreeMap::new()).unwrap();
        assert_eq!(id, "moya-tema");
        let m = load(&d, &id).unwrap();
        assert_eq!(m.base, Base::Light);
        assert_eq!(m.ui.unwrap().radius["card"], 150);
        let over: UiCustom = serde_json::from_value(json!({ "radius": { "card": 200 } })).unwrap();
        let id2 = save(&d, &id, "Моя тема", over, BTreeMap::new()).unwrap();
        assert_eq!(id2, "moya-tema-2");
        assert_eq!(load(&d, &id2).unwrap().ui.unwrap().radius["card"], 300);
        assert!(save(&d, "default", "  ", UiCustom::default(), BTreeMap::new()).is_err());
        let t: BTreeMap<String, String> = [
            ("--accent".to_string(), "#ff8800".to_string()),
            (
                "--glass".to_string(),
                "rgba(14, 16, 22, var(--glass-a))".to_string(),
            ),
        ]
        .into();
        let id3 = save(&d, "default", "Цвета", UiCustom::default(), t).unwrap();
        let m3 = load(&d, &id3).unwrap();
        assert_eq!(m3.tokens["--accent"], "#ff8800");
        assert!(m3.tokens["--glass"].contains("var(--glass-a)"));
        let bad: BTreeMap<String, String> = [("--accent".to_string(), "url(x)".to_string())].into();
        assert!(save(&d, "default", "Плохо", UiCustom::default(), bad).is_err());
        let _ = fs::remove_dir_all(&d);
    }
}
