//! Plugin actions: list, approve, install, catalog, sources, and developer mode.

use serde::Deserialize;
use serde_json::{json, Value};

use super::{args, IdArg};
use crate::{actions::ActionRegistry, addons, Core, CoreError, Permission as P};

async fn update_addons(c: &Core, f: impl FnOnce(&mut addons::State)) -> Result<Value, CoreError> {
    let _g = c.state_lock.lock().await;
    let mut st = c.addons_state()?.as_ref().clone();
    f(&mut st);
    c.save_addons_state(&st)?;
    Ok(json!(addons::list(&c.data_dir, &st)))
}

pub(super) fn register(r: &mut ActionRegistry) {
    // Plugin management actions; manifest validation lives in `addons.rs`.
    r.register("addons.list", P::Internal, false, |c, _| async move {
        let st = c.addons_state()?;
        let dir = c.data_dir.clone();
        let list = tokio::task::spawn_blocking(move || addons::list(&dir, &st))
            .await
            .map_err(|e| CoreError::msg(e.to_string()))?;
        Ok(json!(list))
    });
    // `permissions` = the ones the user ticked; omitted = all requested.
    // Unticked ones are remembered as declined and not asked about again.
    r.register("addons.approve", P::Internal, false, |c, a| async move {
        #[derive(Deserialize)]
        struct A {
            id: String,
            #[serde(default)]
            permissions: Option<std::collections::BTreeSet<P>>,
        }
        let A { id, permissions } = args(a)?;
        let m = addons::load(&c.data_dir, &id).map_err(CoreError::BadArgs)?;
        let asked: std::collections::BTreeSet<P> = m
            .permissions
            .iter()
            .copied()
            .filter(|p| *p != P::Public)
            .collect();
        let chosen = permissions.unwrap_or_else(|| asked.clone());
        let live_trust = addons::trust(&c.data_dir, &id);
        update_addons(&c, |st| {
            let e = st.addons.entry(id.clone()).or_default();
            e.granted = asked.intersection(&chosen).copied().collect();
            e.declined = asked.difference(&chosen).copied().collect();
            e.approved_trust = Some(live_trust);
            e.enabled = true;
            if st.active_shell == id && !e.granted.contains(&P::UiShell) {
                st.active_shell.clear();
            }
        })
        .await
    });
    r.register(
        "addons.set_enabled",
        P::Internal,
        false,
        |c, a| async move {
            #[derive(Deserialize)]
            struct A {
                id: String,
                enabled: bool,
            }
            let A { id, enabled } = args(a)?;
            update_addons(&c, |st| {
                if let Some(e) = st.addons.get_mut(&id) {
                    e.enabled = enabled;
                }
                if !enabled && st.active_shell == id {
                    st.active_shell.clear();
                }
            })
            .await
        },
    );
    r.register("addons.revoke", P::Internal, false, |c, a| async move {
        let IdArg { id } = args(a)?;
        update_addons(&c, |st| {
            st.addons.remove(&id);
            if st.active_shell == id {
                st.active_shell.clear();
            }
        })
        .await
    });
    r.register("addons.uninstall", P::Internal, false, |c, a| async move {
        #[derive(Deserialize)]
        struct A {
            id: String,
            #[serde(default)]
            delete_data: bool,
        }
        let A { id, delete_data } = args(a)?;
        let _g = c.state_lock.lock().await;
        let dir = c.data_dir.clone();
        let id2 = id.clone();
        tokio::task::spawn_blocking(move || addons::uninstall(&dir, &id2, delete_data))
            .await
            .map_err(|e| CoreError::msg(e.to_string()))??;
        let mut st = c.addons_state()?.as_ref().clone();
        st.addons.remove(&id);
        if st.active_shell == id {
            st.active_shell.clear();
        }
        c.save_addons_state(&st)?;
        let dir2 = c.data_dir.clone();
        let list = tokio::task::spawn_blocking(move || addons::list(&dir2, &st))
            .await
            .map_err(|e| CoreError::msg(e.to_string()))?;
        Ok(json!(list))
    });
    // A plugin `.zip` from anywhere (a release in its author's repository).
    r.register("addons.install", P::Internal, false, |c, a| async move {
        #[derive(Deserialize)]
        struct A {
            path: String,
        }
        let A { path } = args(a)?;
        let _g = c.state_lock.lock().await;
        let dir = c.data_dir.clone();
        let installed_id = tokio::task::spawn_blocking(move || -> Result<String, CoreError> {
            addons::install_zip(&dir, std::path::Path::new(&path)).map_err(CoreError::BadArgs)
        })
        .await
        .map_err(|e| CoreError::msg(e.to_string()))??;
        // Manual zip install resets catalog source and revokes permissions if trust dropped.
        let mut st = c.addons_state()?.as_ref().clone();
        if let Some(e) = st.addons.get_mut(&installed_id) {
            e.source.clear();
            if addons::trust_downgraded(&c.data_dir, &installed_id, e) {
                e.enabled = false;
                e.granted.clear();
                e.declined.clear();
                e.approved_trust = None;
            }
            c.save_addons_state(&st)?;
        }
        let dir2 = c.data_dir.clone();
        let list = tokio::task::spawn_blocking(move || addons::list(&dir2, &st))
            .await
            .map_err(|e| CoreError::msg(e.to_string()))?;
        Ok(json!(list))
    });
    // Full-window custom shell selection (empty = built-in Lane UI).
    r.register("addons.shell.get", P::Internal, false, |c, _| async move {
        if c.safe_mode {
            return Ok(json!({ "active": "" }));
        }
        let st = c.addons_state()?;
        let active = if st.active_shell.is_empty() {
            String::new()
        } else {
            let ok = addons::load(&c.data_dir, &st.active_shell)
                .ok()
                .filter(|m| m.shell.is_some())
                .and_then(|_| st.addons.get(&st.active_shell))
                .is_some_and(|e| {
                    e.enabled
                        && e.granted.contains(&P::UiShell)
                        && !addons::trust_downgraded(&c.data_dir, &st.active_shell, e)
                });
            if ok {
                st.active_shell.clone()
            } else {
                String::new()
            }
        };
        Ok(json!({ "active": active }))
    });
    r.register("addons.shell.set", P::Internal, false, |c, a| async move {
        #[derive(Deserialize)]
        struct A {
            #[serde(default)]
            id: String,
        }
        let A { id } = if a.is_null() {
            A { id: String::new() }
        } else {
            args(a)?
        };
        let id = id.trim().to_owned();
        if !id.is_empty() {
            if c.safe_mode {
                return Err(CoreError::msg("В безопасном режиме оболочки отключены"));
            }
            let m = addons::load(&c.data_dir, &id).map_err(CoreError::BadArgs)?;
            if m.shell.is_none() {
                return Err(CoreError::BadArgs(
                    "Этот плагин не содержит оболочку интерфейса (поле shell)".into(),
                ));
            }
            let st = c.addons_state()?;
            let e = st
                .addons
                .get(&id)
                .ok_or_else(|| CoreError::BadArgs("Сначала разрешите права оболочки".into()))?;
            if !e.enabled || !e.granted.contains(&P::UiShell) {
                return Err(CoreError::BadArgs(
                    "Оболочка должна быть включена с правом ui_shell".into(),
                ));
            }
            if addons::trust_downgraded(&c.data_dir, &id, e) {
                return Err(CoreError::BadArgs(
                    "Подпись пакета изменилась — подтвердите права заново".into(),
                ));
            }
        }
        update_addons(&c, |st| {
            st.active_shell = id;
        })
        .await
    });
    // The official catalog (catalog.json in try-lane/catalog) with live
    // downloads and likes; `install_from` fetches a listed .zip and checks its SHA-256.
    r.register("addons.catalog", P::Internal, false, |c, a| async move {
        #[derive(Deserialize, Default)]
        struct A {
            #[serde(default)]
            refresh: bool,
        }
        let A { refresh } = if a.is_null() { A::default() } else { args(a)? };
        let cat = crate::plugin_store::catalog(&c, refresh).await?;
        Ok(json!({ "plugins": cat.plugins, "themes": cat.themes, "offline": cat.offline, "sources": cat.sources }))
    });
    // `source` is the catalog URL of the source that lists it; empty means the official catalog.
    r.register(
        "addons.install_from",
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
            crate::plugin_store::install(&c, &id, &source).await?;
            let st = c.addons_state()?;
            let dir = c.data_dir.clone();
            let list = tokio::task::spawn_blocking(move || addons::list(&dir, &st))
                .await
                .map_err(|e| CoreError::msg(e.to_string()))?;
            Ok(json!(list))
        },
    );
    // Developer mode: link a plugin folder and the installed copy follows it (`dev_plugins`).
    // All of these refuse unless `developer_mode` is on.
    r.register("addons.dev_state", P::Internal, false, |c, _| async move {
        Ok(json!(crate::dev_plugins::state(&c).await?))
    });
    r.register("addons.dev_link", P::Internal, false, |c, a| async move {
        #[derive(Deserialize)]
        struct A {
            path: String,
        }
        let A { path } = args(a)?;
        Ok(json!(crate::dev_plugins::link(&c, &path).await?))
    });
    r.register("addons.dev_unlink", P::Internal, false, |c, a| async move {
        #[derive(Deserialize)]
        struct A {
            path: String,
        }
        let A { path } = args(a)?;
        Ok(json!(crate::dev_plugins::unlink(&c, &path).await?))
    });
    r.register("addons.dev_new", P::Internal, false, |c, a| async move {
        #[derive(Deserialize)]
        struct A {
            parent: String,
            id: String,
            name: String,
        }
        let A { parent, id, name } = args(a)?;
        Ok(json!(
            crate::dev_plugins::new_plugin(&c, &parent, &id, &name).await?
        ))
    });
    r.register("addons.dev_folder", P::Internal, false, |c, a| async move {
        #[derive(Deserialize)]
        struct A {
            path: String,
        }
        let A { path } = args(a)?;
        Ok(json!({ "path": crate::dev_plugins::folder(&c, &path)? }))
    });
    // Installed plugins that have a newer version in the source they came from.
    r.register("addons.updates", P::Internal, false, |c, a| async move {
        #[derive(Deserialize, Default)]
        struct A {
            #[serde(default)]
            refresh: bool,
        }
        let A { refresh } = if a.is_null() { A::default() } else { args(a)? };
        Ok(json!(crate::plugin_store::updates(&c, refresh).await?))
    });
    // Plugin sources: catalogs besides the official one. Adding one is the user's act.
    r.register("addons.sources", P::Internal, false, |c, _| async move {
        let s = c.settings()?;
        Ok(json!(s.plugin_sources))
    });
    r.register("addons.source_add", P::Internal, false, |c, a| async move {
        #[derive(Deserialize)]
        struct A {
            input: String,
        }
        let A { input } = args(a)?;
        Ok(json!(crate::plugin_store::add_source(&c, &input).await?))
    });
    r.register(
        "addons.source_remove",
        P::Internal,
        false,
        |c, a| async move {
            #[derive(Deserialize)]
            struct A {
                url: String,
            }
            let A { url } = args(a)?;
            Ok(json!(crate::plugin_store::remove_source(&c, &url).await?))
        },
    );
    r.register("addons.folder", P::Internal, false, |c, _| async move {
        let d = addons::dir(&c.data_dir);
        std::fs::create_dir_all(&d)?;
        Ok(json!({ "path": d }))
    });
    // Plugin declarative settings: addons read their own values (`P::Public`, caller stamped
    // by `net::stamp_caller`); only the built-in UI may write them (`P::Internal`).
    r.register("addons.settings.get", P::Public, false, |c, a| async move {
        let caller_id = a
            .get(crate::net::CALLER_KEY)
            .and_then(Value::as_str)
            .map(str::to_owned);
        let id = match caller_id {
            Some(id) => id,
            None => a
                .get("id")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .ok_or_else(|| CoreError::BadArgs("id обязателен".into()))?,
        };
        let m = addons::load(&c.data_dir, &id).map_err(CoreError::BadArgs)?;
        let saved: std::collections::BTreeMap<String, Value> =
            crate::store::load(&addons::settings_path(&c.data_dir, &id))?;
        Ok(json!(addons::resolve_settings(&m, &saved)))
    });
    r.register(
        "addons.settings.set",
        P::Internal,
        false,
        |c, a| async move {
            #[derive(Deserialize)]
            struct A {
                id: String,
                values: std::collections::BTreeMap<String, Value>,
            }
            let A { id, values } = args(a)?;
            let m = addons::load(&c.data_dir, &id).map_err(CoreError::BadArgs)?;
            let clean = addons::validate_settings_patch(&m, &values).map_err(CoreError::BadArgs)?;
            let _g = c.state_lock.lock().await;
            let p = addons::settings_path(&c.data_dir, &id);
            let mut saved: std::collections::BTreeMap<String, Value> = crate::store::load(&p)?;
            for (k, v) in clean {
                saved.insert(k, v);
            }
            if serde_json::to_vec(&saved)?.len() > addons::SETTINGS_MAX_BYTES {
                return Err(CoreError::BadArgs(
                    "настройки плагина слишком велики".into(),
                ));
            }
            let has_secret = m
                .settings
                .iter()
                .any(|s| matches!(s, addons::AddonSetting::Text { secret: true, .. }));
            crate::store::save(&p, &saved, has_secret)?;
            Ok(json!(addons::resolve_settings(&m, &saved)))
        },
    );
}
