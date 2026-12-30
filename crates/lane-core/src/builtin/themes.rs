//! Theme actions: list, switch, trust, save, install, and export.

use serde::Deserialize;
use serde_json::json;

use super::{args, update_settings};
use crate::{actions::ActionRegistry, themes, CoreError, Permission as P};

pub(super) fn register(r: &mut ActionRegistry) {
    r.register("themes.list", P::Public, false, |c, _| async move {
        let dir = c.data_dir.clone();
        let list = tokio::task::spawn_blocking(move || themes::list(&dir))
            .await
            .map_err(|e| CoreError::msg(e.to_string()))?;
        Ok(json!(list))
    });
    r.register("themes.current", P::Public, false, |c, _| async move {
        let s = c.settings()?;
        Ok(themes::current_with_options(
            &c.data_dir,
            &s.theme,
            s.theme_options.get(&s.theme),
        ))
    });
    // "Trust this theme": its confirmations are skipped while its files stay exactly as they are.
    r.register("themes.trust", P::Internal, false, |c, a| async move {
        #[derive(Deserialize)]
        struct A {
            theme: String,
        }
        let A { theme } = args(a)?;
        let dir = c.data_dir.clone();
        let id = theme.clone();
        let hash = tokio::task::spawn_blocking(move || -> Result<String, CoreError> {
            themes::load(&dir, &id).map_err(CoreError::BadArgs)?;
            themes::tree_hash(&dir, &id)
                .ok_or_else(|| CoreError::BadArgs("тему нельзя считать: проверьте её файлы".into()))
        })
        .await
        .map_err(|e| CoreError::msg(e.to_string()))??;
        update_settings(&c, |s| {
            s.trusted_themes.insert(theme, hash);
        })
        .await
    });
    r.register("themes.untrust", P::Internal, false, |c, a| async move {
        #[derive(Deserialize)]
        struct A {
            theme: String,
        }
        let A { theme } = args(a)?;
        update_settings(&c, |s| {
            s.trusted_themes.remove(&theme);
        })
        .await
    });
    // Ids of themes that are trusted right now (files unchanged since they were trusted).
    r.register("themes.trusted", P::Internal, false, |c, _| async move {
        let s = c.settings()?;
        let dir = c.data_dir.clone();
        let trusted = s.trusted_themes.clone();
        let ids: Vec<String> = tokio::task::spawn_blocking(move || {
            trusted
                .into_iter()
                .filter(|(id, h)| themes::tree_hash(&dir, id).as_deref() == Some(h.as_str()))
                .map(|(id, _)| id)
                .collect()
        })
        .await
        .map_err(|e| CoreError::msg(e.to_string()))?;
        Ok(json!({ "trusted": ids }))
    });
    r.register("themes.set", P::Internal, false, |c, a| async move {
        #[derive(Deserialize)]
        struct A {
            theme: String,
        }
        let A { theme } = args(a)?;
        if themes::builtin(&theme).is_none() {
            themes::load(&c.data_dir, &theme).map_err(CoreError::BadArgs)?;
        }
        update_settings(&c, |s| s.theme = theme).await?;
        let s = c.settings()?;
        Ok(themes::current_with_options(
            &c.data_dir,
            &s.theme,
            s.theme_options.get(&s.theme),
        ))
    });
    r.register("themes.remove", P::Internal, false, |c, a| async move {
        #[derive(Deserialize)]
        struct A {
            id: String,
        }
        let A { id } = args(a)?;
        let _g = c.state_lock.lock().await;
        let dir = c.data_dir.clone();
        let rm = id.clone();
        tokio::task::spawn_blocking(move || themes::remove(&dir, &rm).map_err(CoreError::BadArgs))
            .await
            .map_err(|e| CoreError::msg(e.to_string()))??;
        let mut s = c.settings()?.as_ref().clone();
        if s.theme == id {
            s.theme = "default".into();
        }
        s.trusted_themes.remove(&id);
        s.theme_options.remove(&id);
        c.save_settings(&s)?;
        let dir = c.data_dir.clone();
        let active = s.theme.clone();
        let opts = s.theme_options.get(&active).cloned();
        let (list, current) = tokio::task::spawn_blocking(move || {
            (
                themes::list(&dir),
                themes::current_with_options(&dir, &active, opts.as_ref()),
            )
        })
        .await
        .map_err(|e| CoreError::msg(e.to_string()))?;
        Ok(json!({ "list": list, "current": current }))
    });
    r.register(
        "themes.options.set",
        P::Internal,
        false,
        |c, a| async move {
            #[derive(Deserialize)]
            struct A {
                #[serde(default)]
                theme: Option<String>,
                values: std::collections::BTreeMap<String, serde_json::Value>,
            }
            let A { theme, values } = args(a)?;
            let _g = c.state_lock.lock().await;
            let mut s = c.settings()?.as_ref().clone();
            let id = theme.unwrap_or_else(|| s.theme.clone());
            let dir = c.data_dir.clone();
            let tid = id.clone();
            let clean = tokio::task::spawn_blocking(move || {
                let m = themes::load(&dir, &tid).map_err(CoreError::BadArgs)?;
                themes::validate_option_patch(&m, &values).map_err(CoreError::BadArgs)
            })
            .await
            .map_err(|e| CoreError::msg(e.to_string()))??;
            let entry = s.theme_options.entry(id.clone()).or_default();
            for (k, v) in clean {
                entry.insert(k, v);
            }
            c.save_settings(&s)?;
            Ok(themes::current_with_options(
                &c.data_dir,
                &s.theme,
                s.theme_options.get(&s.theme),
            ))
        },
    );
    r.register("themes.stamp", P::Internal, false, |c, _| async move {
        let s = c.settings()?;
        if !s.developer_mode {
            return Ok(json!({ "id": s.theme, "stamp": serde_json::Value::Null }));
        }
        let dir = c.data_dir.clone();
        let id = s.theme.clone();
        let (stamp, err) = tokio::task::spawn_blocking(move || {
            let st = themes::watch_stamp(&dir, &id);
            let err = if themes::builtin(&id).is_none() {
                themes::load(&dir, &id).err()
            } else {
                None
            };
            (st, err)
        })
        .await
        .map_err(|e| CoreError::msg(e.to_string()))?;
        Ok(json!({ "id": s.theme, "stamp": stamp, "error": err }))
    });
    r.register("themes.create", P::Internal, false, |c, a| async move {
        let s = c.settings()?;
        if !s.developer_mode {
            return Err(CoreError::Denied("включите режим разработчика".into()));
        }
        #[derive(Deserialize)]
        struct A {
            name: String,
            #[serde(default = "starter_palette")]
            kind: String,
        }
        fn starter_palette() -> String {
            "palette".into()
        }
        let A { name, kind } = args(a)?;
        let dir = c.data_dir.clone();
        let (id, list) = tokio::task::spawn_blocking(move || -> Result<_, CoreError> {
            let id = themes::create_starter(&dir, &name, &kind).map_err(CoreError::BadArgs)?;
            let list = themes::list(&dir);
            Ok((id, list))
        })
        .await
        .map_err(|e| CoreError::msg(e.to_string()))??;
        let path = themes::dir(&c.data_dir).join(&id);
        Ok(json!({ "id": id, "path": path, "list": list }))
    });
    r.register("themes.template", P::Public, false, |c, a| async move {
        #[derive(Deserialize)]
        struct A {
            screen: String,
        }
        let A { screen } = args(a)?;
        let s = c.settings()?;
        // A broken template must never break the screen: fall back to the built-in one.
        let html = themes::template(&c.data_dir, &s.theme, &screen).unwrap_or(None);
        Ok(json!({ "screen": screen, "html": html }))
    });
    // The editor's edits become a theme of their own; the user's layer starts clean on top of it.
    r.register("themes.save", P::Internal, false, |c, a| async move {
        #[derive(Deserialize)]
        struct A {
            name: String,
            #[serde(default)]
            tokens: std::collections::BTreeMap<String, String>,
        }
        let A { name, tokens } = args(a)?;
        let (base_theme, ui) = {
            let s = c.settings()?;
            (s.theme.clone(), s.ui.clone())
        };
        let baked = !tokens.is_empty();
        let dir = c.data_dir.clone();
        let id = tokio::task::spawn_blocking(move || {
            themes::save(&dir, &base_theme, &name, ui, tokens).map_err(CoreError::BadArgs)
        })
        .await
        .map_err(|e| CoreError::msg(e.to_string()))??;
        let _g = c.state_lock.lock().await;
        let mut s = c.settings()?.as_ref().clone();
        if baked {
            // The colours now live in the theme; keep only the other base's.
            if let Ok(m) = themes::load(&c.data_dir, &id) {
                let b = if m.base == themes::Base::Light {
                    "light"
                } else {
                    "dark"
                };
                s.colors.remove(b);
            }
        }
        s.theme = id;
        s.ui = Default::default();
        c.save_settings(&s)?;
        Ok(themes::current(&c.data_dir, &s.theme))
    });
    // A theme shared as one `.lanetheme` file: install it, or pack one for sharing.
    r.register("themes.install", P::Internal, false, |c, a| async move {
        #[derive(Deserialize)]
        struct A {
            path: String,
        }
        let A { path } = args(a)?;
        let dir = c.data_dir.clone();
        let (id, list) = tokio::task::spawn_blocking(move || -> Result<_, CoreError> {
            let id = themes::install_zip(&dir, std::path::Path::new(&path))
                .map_err(CoreError::BadArgs)?;
            let list = themes::list(&dir);
            Ok((id, list))
        })
        .await
        .map_err(|e| CoreError::msg(e.to_string()))??;
        Ok(json!({ "id": id, "list": list }))
    });
    r.register("themes.export", P::Internal, false, |c, a| async move {
        #[derive(Deserialize)]
        struct A {
            id: String,
            path: String,
        }
        let A { id, path } = args(a)?;
        let dir = c.data_dir.clone();
        let out_path = path.clone();
        tokio::task::spawn_blocking(move || {
            themes::export_zip(&dir, &id, std::path::Path::new(&out_path))
                .map_err(CoreError::BadArgs)
        })
        .await
        .map_err(|e| CoreError::msg(e.to_string()))??;
        Ok(json!({ "path": path }))
    });
    r.register(
        "themes.install_from",
        P::Internal,
        false,
        |c, a| async move {
            #[derive(Deserialize)]
            struct A {
                id: String,
                #[serde(default)]
                source: String,
            }
            let A { id, source } = args(a)?;
            let installed = crate::plugin_store::install_theme(&c, &id, &source).await?;
            let dir = c.data_dir.clone();
            let list = tokio::task::spawn_blocking(move || themes::list(&dir))
                .await
                .map_err(|e| CoreError::msg(e.to_string()))?;
            Ok(json!({ "id": installed, "list": list }))
        },
    );
    r.register("themes.folder", P::Internal, false, |c, _| async move {
        let d = themes::dir(&c.data_dir);
        std::fs::create_dir_all(&d)?;
        Ok(json!({ "path": d }))
    });
}
