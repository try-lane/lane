//! App lifecycle, safe mode recovery, settings, version catalog and options templates.

use serde::Deserialize;
use serde_json::{json, Value};

use super::{args, instance_by_id, InstanceArg};
use crate::{
    actions::ActionRegistry, instances, settings::Settings, store, versions, CoreError,
    Permission as P,
};

/// Default `options.txt` template copied into newly created instances.
pub(super) const OPT_TPL: &str = "options-template.txt";
/// Where the template came from: `{from, at}`.
pub(super) const OPT_TPL_META: &str = "options-template.json";

/// Copies the template into a fresh instance folder; an existing options.txt wins.
pub(super) fn apply_options_template(c: &crate::Core, gd: &std::path::Path) {
    let src = c.path(OPT_TPL);
    let dst = gd.join("options.txt");
    if src.is_file() && !dst.exists() {
        let _ = std::fs::copy(&src, &dst);
    }
}

fn opt_tpl_info(c: &crate::Core) -> Value {
    let Ok(text) = std::fs::read_to_string(c.path(OPT_TPL)) else {
        return json!({ "exists": false });
    };
    let meta: Value = std::fs::read(c.path(OPT_TPL_META))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or(Value::Null);
    json!({
        "exists": true,
        "keys": text.lines().filter(|l| l.contains(':')).count(),
        "from": meta.get("from").cloned().unwrap_or(Value::Null),
        "at": meta.get("at").cloned().unwrap_or(Value::Null),
    })
}

pub(super) fn register_safe(r: &mut ActionRegistry) {
    r.register(
        "app.info",
        P::Public,
        true,
        |c, _| async move { Ok(c.info()) },
    );
    r.register("app.ready", P::Public, false, |c, _| async move {
        let ms = c.mark_ready();
        // Lazily prune abandoned staged pack imports (>24 h old) off the startup path.
        let dir = c.data_dir.clone();
        tokio::task::spawn_blocking(move || crate::mrpack::prune_stale_imports(&dir));
        Ok(json!({ "startup_ms": ms }))
    });
    r.register("app.actions", P::Public, false, |c, _| async move {
        Ok(c.action_list())
    });

    // Safe mode: settings recovery only. Never fails even if `settings.json` is corrupted.
    // Redacts `cf_api_key` so public callers (addons/themes) can never read user secrets.
    r.register("settings.get", P::Public, false, |c, _| async move {
        let mut s = match c.settings() {
            Ok(s) => s.as_ref().clone(),
            Err(_) if c.safe_mode => Settings::default(),
            Err(e) => return Err(e),
        };
        let has_cf_key = !s.cf_api_key.is_empty();
        s.cf_api_key.clear();
        let mut v = serde_json::to_value(s)?;
        if let Some(obj) = v.as_object_mut() {
            obj.insert("cf_api_key_set".into(), json!(has_cf_key));
        }
        Ok(v)
    });
    r.register("safe.restore_theme", P::Internal, true, |c, _| async move {
        {
            let _g = c.state_lock.lock().await;
            if let Ok(st) = c.addons_state() {
                if !st.active_shell.is_empty() {
                    let mut next = st.as_ref().clone();
                    next.active_shell.clear();
                    let _ = c.save_addons_state(&next);
                }
            }
        }
        super::update_settings_safe(&c, |s| {
            s.theme = "default".into();
            s.colors.clear();
        })
        .await
    });
    r.register(
        "safe.disable_addons",
        P::Internal,
        true,
        |c, _| async move {
            {
                let _g = c.state_lock.lock().await;
                if let Ok(st) = c.addons_state() {
                    if !st.active_shell.is_empty() {
                        let mut next = st.as_ref().clone();
                        next.active_shell.clear();
                        let _ = c.save_addons_state(&next);
                    }
                }
            }
            super::update_settings_safe(&c, |s| s.addons_enabled = false).await
        },
    );
    r.register(
        "safe.reset_settings",
        P::Internal,
        true,
        |c, _| async move {
            let _g = c.state_lock.lock().await;
            if c.settings().is_err() {
                crate::store::quarantine(&c.path(crate::SETTINGS));
                c.invalidate_settings();
            }
            let fresh = Settings::default();
            c.save_settings(&fresh)?;
            Ok(serde_json::to_value(fresh)?)
        },
    );
    // Safe mode may only make things stricter: it turns the theme confirmations back on.
    // Turning them off is `settings.set`, which safe mode does not have.
    r.register("safe.confirm_on", P::Internal, false, |c, _| async move {
        super::update_settings_safe(&c, |s| {
            s.theme_confirm = true;
            s.trusted_themes.clear();
        })
        .await
    });
}

pub(super) fn register(r: &mut ActionRegistry) {
    // Shell look (wallpaper, glass, cover, palette) and motion. `look` is a partial patch.
    r.register("settings.set", P::Internal, false, |c, a| async move {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct A {
            look: Option<Value>,
            reduce_motion: Option<bool>,
            onboarded: Option<bool>,
            theme_confirm: Option<bool>,
            developer_mode: Option<bool>,
            loader_priority: Option<Vec<String>>,
            ui: Option<Value>,
            game: Option<instances::InstanceSettings>,
            javas: Option<std::collections::BTreeMap<String, String>>,
            colors: Option<
                std::collections::BTreeMap<String, std::collections::BTreeMap<String, String>>,
            >,
            mirror: Option<String>,
            discord: Option<bool>,
            discord_idle: Option<bool>,
            discord_hide_server: Option<bool>,
            cf_proxy: Option<String>,
            cf_api_key: Option<String>,
        }
        let A {
            look,
            reduce_motion,
            onboarded,
            theme_confirm,
            developer_mode,
            loader_priority,
            ui,
            game,
            javas,
            colors,
            mirror,
            discord,
            discord_idle,
            discord_hide_server,
            cf_proxy,
            cf_api_key,
        } = args(a)?;
        // Rich Presence is shown in the name of a Discord application; without
        // one there is nothing to show it as.
        if discord == Some(true) && crate::discord::client_id().is_none() {
            return Err(CoreError::BadArgs(
                "Discord: в этой сборке не задан id приложения (LANE_DISCORD_CLIENT_ID)".into(),
            ));
        }
        if let Some(m) = &colors {
            crate::settings::check_colors(m).map_err(CoreError::BadArgs)?;
        }
        if let Some(j) = &javas {
            crate::settings::check_javas(j).map_err(CoreError::BadArgs)?;
        }
        if let Some(g) = &game {
            g.validate()?;
        }
        if let Some(m) = &mirror {
            let ok =
                matches!(m.as_str(), "auto" | "mojang" | "bmclapi") || crate::mirror::valid_base(m);
            if !ok {
                return Err(CoreError::BadArgs(
                    "mirror: ожидается auto, mojang, bmclapi или https-адрес своего зеркала".into(),
                ));
            }
        }
        if let Some(p) = &cf_proxy {
            let t = p.trim();
            if !t.is_empty() && !crate::curseforge::valid_proxy(t) {
                return Err(CoreError::BadArgs(
                    "cf_proxy: ожидается публичный https-адрес прокси CurseForge".into(),
                ));
            }
        }
        if let Some(k) = &cf_api_key {
            if k.len() > 256 || k.chars().any(char::is_control) {
                return Err(CoreError::BadArgs("cf_api_key: недопустимый ключ".into()));
            }
        }
        let _g = c.state_lock.lock().await;
        let mut s = c.settings()?.as_ref().clone();
        if let Some(p) = look {
            let base = s.look.clone().unwrap_or_default();
            s.look = Some(base.patch(&p).map_err(CoreError::BadArgs)?);
        }
        if let Some(m) = reduce_motion {
            s.reduce_motion = m;
        }
        if let Some(o) = onboarded {
            s.onboarded = o;
        }
        if let Some(t) = theme_confirm {
            s.theme_confirm = t;
        }
        if let Some(d) = developer_mode {
            s.developer_mode = d;
        }
        if let Some(p) = loader_priority {
            if p.len() > 8 {
                return Err(CoreError::BadArgs(
                    "loader_priority: слишком много значений".into(),
                ));
            }
            s.loader_priority = crate::settings::loader_order(&p)
                .into_iter()
                .map(String::from)
                .collect();
        }
        if let Some(u) = ui {
            let u: crate::settings::UiCustom =
                serde_json::from_value(u).map_err(|e| CoreError::BadArgs(format!("ui: {e}")))?;
            s.ui = u.checked().map_err(CoreError::BadArgs)?;
        }
        if let Some(g) = game {
            s.game = g;
        }
        if let Some(j) = javas {
            s.javas = j
                .into_iter()
                .map(|(k, v)| (k, v.trim().to_owned()))
                .collect();
        }
        if let Some(m) = colors {
            s.colors = m
                .into_iter()
                .filter(|(_, t)| !t.is_empty())
                .map(|(b, t)| {
                    (
                        b,
                        t.into_iter()
                            .map(|(k, v)| (k, v.to_ascii_lowercase()))
                            .collect(),
                    )
                })
                .collect();
        }
        if let Some(m) = mirror {
            s.mirror = m;
        }
        if let Some(d) = discord {
            s.discord = d;
        }
        if let Some(i) = discord_idle {
            s.discord_idle = i;
        }
        if let Some(h) = discord_hide_server {
            s.discord_hide_server = h;
        }
        if let Some(p) = cf_proxy {
            s.cf_proxy = p.trim().trim_end_matches('/').to_owned();
        }
        if let Some(k) = cf_api_key {
            s.cf_api_key = k.trim().to_owned();
        }
        c.save_settings(&s)?;
        if discord.is_some() || discord_idle.is_some() || discord_hide_server.is_some() {
            c.discord_kick();
        }
        let has_cf_key = !s.cf_api_key.is_empty();
        s.cf_api_key.clear();
        let mut v = serde_json::to_value(s)?;
        if let Some(obj) = v.as_object_mut() {
            obj.insert("cf_api_key_set".into(), json!(has_cf_key));
        }
        Ok(v)
    });

    r.register("versions.list", P::Public, true, |c, a| async move {
        #[derive(Deserialize, Default)]
        #[serde(default)]
        struct A {
            snapshots: bool,
        }
        let A { snapshots } = args(a)?;
        versions::list(&c, snapshots).await
    });

    r.register("options.template", P::Internal, false, |c, _| async move {
        Ok(opt_tpl_info(&c))
    });
    r.register(
        "options.template_from",
        P::Internal,
        false,
        |c, a| async move {
            let InstanceArg { instance } = args(a)?;
            let i = instance_by_id(&c, &instance)?;
            let src = i.game_dir(&c.instances_root()).join("options.txt");
            if !src.is_file() {
                return Err(CoreError::msg(
                    "В этой сборке ещё нет options.txt — запустите её один раз",
                ));
            }
            let bytes = std::fs::read(&src)?;
            crate::game::download::write_atomic(&c.path(OPT_TPL), &bytes)?;
            let meta = json!({ "from": i.name, "at": crate::unix_now() });
            store::save(&c.path(OPT_TPL_META), &meta, false)?;
            Ok(opt_tpl_info(&c))
        },
    );
    r.register(
        "options.template_clear",
        P::Internal,
        false,
        |c, _| async move {
            for f in [OPT_TPL, OPT_TPL_META] {
                let _ = std::fs::remove_file(c.path(f));
            }
            Ok(opt_tpl_info(&c))
        },
    );
}
