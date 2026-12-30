use std::{fs, path::PathBuf};

use lane_core::themes;

fn tmp(files: &[(&str, &str)]) -> PathBuf {
    let d = std::env::temp_dir().join(format!("fl-themes-{}", uuid_like()));
    for (p, c) in files {
        let p = d.join("themes").join(p);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, c).unwrap();
    }
    fs::create_dir_all(&d).unwrap();
    d
}

fn uuid_like() -> String {
    use std::sync::atomic::{AtomicU32, Ordering};
    static N: AtomicU32 = AtomicU32::new(0);
    format!(
        "{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    )
}

const GOOD: &str = r##"{"id":"night","name":"Ночь","base":"dark",
  "tokens":{"--accent":"#9ecbff","--font-ui":"\"Inter\", sans-serif"},
  "css":["theme.css"],"templates":{"view.instance":"t/instance.html"}}"##;

#[test]
fn good_theme_loads_and_lists() {
    let d = tmp(&[
        ("night/theme.json", GOOD),
        ("night/theme.css", ".hero{background:url(img/bg.webp)}"),
        (
            "night/t/instance.html",
            r##"<div data-slot="hero"><button data-action="game.launch">Играть</button><a href="#x">x</a></div>"##,
        ),
    ]);
    let m = themes::load(&d, "night").unwrap();
    assert_eq!(m.tokens["--accent"], "#9ecbff");
    let l = themes::list(&d);
    assert_eq!(l.len(), 3);
    assert!(l[2].get("error").is_none(), "{:?}", l[2]);
    let cur = themes::current(&d, "night");
    assert_eq!(cur["templates"][0], "view.instance");
    assert!(themes::template(&d, "night", "view.instance")
        .unwrap()
        .is_some());
    assert!(themes::template(&d, "night", "view.create")
        .unwrap()
        .is_none());
}

#[test]
fn bad_css_is_rejected() {
    for css in [
        "a{background:url(https://evil.example/x.png)}",
        "@import 'x.css';",
        "a{background:url(../../secret.png)}",
        "a{b\\61 ckground:u\\72l(http://x)}",
        "a{background:image-set('https://x/y.png' 1x)}",
    ] {
        assert!(themes::check_css(css).is_err(), "{css}");
    }
    assert!(themes::check_css("a{background:url('img/a.png');color:red}").is_ok());
    // Comments are ignored, but cannot be used to split a forbidden word.
    assert!(themes::check_css("/* url() and @import in a comment */ a{color:red}").is_ok());
    assert!(themes::check_css("a{background:u/**/rl(https://x/y.png)}").is_err());
    assert!(themes::check_css("@im/**/port 'x.css';").is_err());
}

#[test]
fn bad_templates_are_rejected() {
    for html in [
        "<script>alert(1)</script>",
        r#"<img src="x.png" onerror="alert(1)">"#,
        r#"<a href="javascript:alert(1)">x</a>"#,
        r#"<a href="https://example.com">x</a>"#,
        r#"<div/onclick=alert(1)>"#,
        "<iframe src=x.html>",
        r#"<svg><animate attributeName="href" to="x"/></svg>"#,
        r#"<a title='x>' onclick=alert(1)>x</a>"#,
        r#"<div style="background:url(https://x)">"#,
    ] {
        assert!(themes::check_template(html).is_err(), "{html}");
    }
    assert!(themes::check_template(
        r#"<img src="img/a.png" alt="one = two"><button data-action="x.y">Да</button>"#
    )
    .is_ok());
}

#[test]
fn tokens_are_checked() {
    assert!(themes::check_token("--accent", "#fff").is_ok());
    assert!(themes::check_token("accent", "#fff").is_err());
    assert!(themes::check_token("--bg", "url(x.png)").is_err());
    assert!(themes::check_token("--bg", "red; } body { display:none").is_err());
}

#[test]
fn broken_or_mismatched_theme_falls_back() {
    let d = tmp(&[
        ("other/theme.json", GOOD), // id "night" in folder "other"
        (
            "bad/theme.json",
            r#"{"id":"bad","name":"B","css":["x.css"]}"#,
        ),
        ("bad/x.css", "@import 'y.css';"),
    ]);
    assert!(themes::load(&d, "other").is_err());
    let cur = themes::current(&d, "bad");
    assert_eq!(cur["id"], "default");
    assert_eq!(cur["fallback"]["theme"], "bad");
    assert!(themes::list(&d)
        .iter()
        .all(|t| t["builtin"] == true || t.get("error").is_some()));
    assert!(themes::file(&d, "bad", "../other/theme.json").is_none());
}
#[test]
fn shipped_example_theme_is_valid() {
    let d = std::env::temp_dir().join(format!("fl-themes-ex-{}", uuid_like()));
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/themes/example");
    let dst = d.join("themes/example");
    fs::create_dir_all(&dst).unwrap();
    for f in ["theme.json", "theme.css", "empty.html"] {
        fs::copy(src.join(f), dst.join(f)).unwrap();
    }
    let m = themes::load(&d, "example").unwrap();
    assert_eq!(m.templates["view.empty"], "empty.html");
}

fn copy_dir_all(src: &std::path::Path, dst: &std::path::Path) {
    fs::create_dir_all(dst).unwrap();
    for e in fs::read_dir(src).unwrap().flatten() {
        let from = e.path();
        let to = dst.join(e.file_name());
        if from.is_dir() {
            copy_dir_all(&from, &to);
        } else {
            fs::copy(&from, &to).unwrap();
        }
    }
}

/// The shipped example themes pass every check and survive a `.lanetheme` round trip.
#[test]
fn shipped_themes_load_and_pack() {
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/themes");
    for id in ["example", "cyberpunk", "prism-classic", "macos-finder"] {
        let d = tmp(&[]);
        let to = d.join("themes").join(id);
        copy_dir_all(&src.join(id), &to);
        themes::load(&d, id).unwrap_or_else(|e| panic!("{id}: {e}"));
        let out = d.join(format!("{id}.lanetheme"));
        themes::export_zip(&d, id, &out).unwrap();
        fs::remove_dir_all(&to).unwrap();
        assert_eq!(themes::install_zip(&d, &out).unwrap(), id);
        let _ = fs::remove_dir_all(&d);
    }
}

fn theme_with(templates: &str, files: &[(&str, &str)]) -> std::path::PathBuf {
    let manifest = format!(
        r##"{{"id":"full","name":"Полная","base":"dark","tokens":{{}},"css":[],"templates":{templates}}}"##
    );
    let mut all: Vec<(&str, &str)> = vec![("full/theme.json", manifest.leak())];
    all.extend_from_slice(files);
    tmp(&all)
}

/// A theme may rebuild the whole app: every screen, Settings included, and the shell.
#[test]
fn every_screen_and_the_shell_can_be_themed() {
    let d = theme_with(
        r#"{"shell":"s.html","view.settings":"set.html","view.home":"home.html","view.plugins":"pl.html","view.skins":"sk.html","view.project":"pr.html","view.author":"au.html"}"#,
        &[
            (
                "full/s.html",
                r##"<div data-use="topbar"></div><div data-use="main"></div>"##,
            ),
            (
                "full/set.html",
                r##"<div data-use="settings.sections"></div><div data-use="settings.main"></div>"##,
            ),
            ("full/home.html", "<p>h</p>"),
            ("full/pl.html", "<p>p</p>"),
            ("full/sk.html", "<p>s</p>"),
            ("full/pr.html", "<p>r</p>"),
            ("full/au.html", "<p>a</p>"),
        ],
    );
    let m = themes::load(&d, "full").unwrap();
    assert_eq!(m.templates.len(), 7);
    assert!(themes::template(&d, "full", "view.settings")
        .unwrap()
        .is_some());
    assert!(themes::template(&d, "full", "shell").unwrap().is_some());
}

/// All screens live in `main`; a shell without it would be a blank window.
#[test]
fn a_shell_without_main_is_refused() {
    let d = theme_with(
        r#"{"shell":"s.html"}"#,
        &[("full/s.html", r##"<div data-use="rail"></div>"##)],
    );
    let e = themes::load(&d, "full").unwrap_err();
    assert!(e.contains("main"), "{e}");
}

/// Plugin pages stay out of reach: the host of a sandboxed plugin is not a theme's to rebuild.
#[test]
fn the_plugin_host_page_cannot_be_themed() {
    let d = theme_with(r#"{"view.addon":"a.html"}"#, &[("full/a.html", "<p>x</p>")]);
    assert!(themes::load(&d, "full").is_err());
}

#[test]
fn theme_options_icons_create_and_remove() {
    let d = tmp(&[]);
    let created = themes::create_starter(&d, "My Bare", "bare").unwrap();
    assert_eq!(created, "my-bare");
    let m = themes::load(&d, &created).unwrap();
    assert_eq!(m.style, themes::Style::Bare);
    assert!(themes::watch_stamp(&d, &created).is_some());

    // Theme with options + icons + behavior validates and resolves patches safely.
    let rich = tmp(&[
        (
            "rich/theme.json",
            r##"{
              "id":"rich","name":"Rich","base":"light","style":"bare",
              "behavior":{"instance_click":"select","instance_dblclick":"launch","window_controls":"macos"},
              "icons":{"rail.home":"ico/home.svg"},
              "options":[
                {"id":"size","type":"range","label":"Size","min":40,"max":100,"step":4,"default":64,"unit":"px","css_var":"--sz"},
                {"id":"compact","type":"toggle","label":"Compact","default":false,"attr":"compact"},
                {"id":"accent","type":"select","label":"Accent","default":"#007aff","css_var":"--accent","choices":[
                  {"value":"#007aff","label":"Blue"},{"value":"#34c759","label":"Green"}
                ]}
              ],
              "css":["theme.css"],
              "templates":{}
            }"##,
        ),
        ("rich/theme.css", "body{color:var(--text)}"),
        (
            "rich/ico/home.svg",
            "<svg xmlns='http://www.w3.org/2000/svg'/>",
        ),
    ]);
    let rm = themes::load(&rich, "rich").unwrap();
    assert_eq!(rm.options.len(), 3);
    assert_eq!(rm.icons["rail.home"], "ico/home.svg");

    let mut patch = std::collections::BTreeMap::new();
    patch.insert("size".into(), serde_json::json!(80));
    patch.insert("compact".into(), serde_json::json!(true));
    patch.insert("accent".into(), serde_json::json!("#34c759"));
    let clean = themes::validate_option_patch(&rm, &patch).unwrap();
    let resolved = themes::resolve_options(&rm, Some(&clean));
    assert_eq!(resolved["size"], serde_json::json!(80));
    assert_eq!(resolved["compact"], serde_json::json!(true));
    assert_eq!(resolved["accent"], serde_json::json!("#34c759"));

    // Out-of-range or unknown choice is rejected.
    let mut bad = std::collections::BTreeMap::new();
    bad.insert("size".into(), serde_json::json!(999));
    assert!(themes::validate_option_patch(&rm, &bad).is_err());
    let mut bad_sel = std::collections::BTreeMap::new();
    bad_sel.insert("accent".into(), serde_json::json!("#ff0000"));
    assert!(themes::validate_option_patch(&rm, &bad_sel).is_err());

    // Remove deletes installed theme cleanly and refuses built-ins.
    assert!(themes::remove(&d, "default").is_err());
    themes::remove(&d, "my-bare").unwrap();
    assert!(themes::load(&d, "my-bare").is_err());
}

#[test]
fn theme_blank_modals_controls_and_i18n() {
    // 1. Starter supports `blank` (zero built-in skin sheets).
    let d = tmp(&[]);
    let created = themes::create_starter(&d, "Blank Canvas", "blank").unwrap();
    assert_eq!(created, "blank-canvas");
    let bm = themes::load(&d, &created).unwrap();
    assert_eq!(bm.style, themes::Style::Blank);

    // 2. Modal views, control archetypes, inline strings + external i18n/*.json merge cleanly.
    let rich = tmp(&[
        (
            "qt/theme.json",
            r##"{
              "id":"qt","name":"Qt Skin","base":"dark","style":"blank",
              "behavior":{
                "instance_click":"select",
                "instance_dblclick":"launch",
                "modal_views":["settings","create"],
                "controls":{"switch":"checkbox","seg":"radio","group":"fieldset"}
              },
              "strings":{"en":{"ok":"OK","title":"Qt"},"ru":{"ok":"ОК"}},
              "i18n":{"en":"i18n/en.json","de":"i18n/de.json"},
              "css":["theme.css"],
              "templates":{}
            }"##,
        ),
        ("qt/theme.css", "body{color:var(--text)}"),
        ("qt/i18n/en.json", r#"{"ok":"Accept","extra":"Extra"}"#),
        ("qt/i18n/de.json", r#"{"ok":"OK","title":"Qt DE"}"#),
    ]);
    let qm = themes::load(&rich, "qt").unwrap();
    assert_eq!(qm.style, themes::Style::Blank);
    assert_eq!(qm.behavior.modal_views, vec!["settings", "create"]);
    assert_eq!(qm.behavior.controls.switch, themes::SwitchStyle::Checkbox);
    assert_eq!(qm.behavior.controls.seg, themes::SegStyle::Radio);
    assert_eq!(qm.behavior.controls.group, themes::GroupStyle::Fieldset);
    // Inline strings take precedence over external file or merge cleanly: verify both keys exist.
    assert_eq!(qm.strings["en"]["title"], "Qt");
    assert_eq!(qm.strings["en"]["extra"], "Extra");
    assert_eq!(qm.strings["de"]["title"], "Qt DE");
    let cur = themes::current(&rich, "qt");
    assert_eq!(cur["style"], "blank");
    assert_eq!(cur["behavior"]["controls"]["switch"], "checkbox");
    assert_eq!(cur["strings"]["de"]["title"], "Qt DE");

    // 3. Invalid modal_views and invalid i18n locales/paths are rejected.
    let bad_modal = tmp(&[(
        "badm/theme.json",
        r#"{"id":"badm","name":"Bad","behavior":{"modal_views":["nope"]}}"#,
    )]);
    assert!(themes::load(&bad_modal, "badm").is_err());

    let bad_i18n_key = tmp(&[(
        "badk/theme.json",
        r#"{"id":"badk","name":"Bad","strings":{"EN!":{"a":"b"}}}"#,
    )]);
    assert!(themes::load(&bad_i18n_key, "badk").is_err());

    let bad_i18n_path = tmp(&[(
        "badp/theme.json",
        r#"{"id":"badp","name":"Bad","i18n":{"en":"../escape.json"}}"#,
    )]);
    assert!(themes::load(&bad_i18n_path, "badp").is_err());

    // 4. Shipped prism-classic declares floating modal Settings, Qt controls, custom icons, and EN/RU i18n.
    let src =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/themes/prism-classic");
    let pd = tmp(&[]);
    copy_dir_all(&src, &pd.join("themes/prism-classic"));
    let pm = themes::load(&pd, "prism-classic").unwrap();
    assert!(pm.behavior.modal_views.iter().any(|v| v == "settings"));
    assert_eq!(pm.behavior.controls.switch, themes::SwitchStyle::Checkbox);
    assert_eq!(pm.behavior.controls.seg, themes::SegStyle::Tabs);
    assert_eq!(pm.behavior.controls.group, themes::GroupStyle::Fieldset);
    assert!(pm.icons.len() >= 6);
    assert!(pm.templates.contains_key("view.settings"));
    assert!(pm.strings.contains_key("en") && pm.strings.contains_key("ru"));
    let _ = fs::remove_dir_all(&pd);
}
