//! Instance lifecycle actions: list, create, update, delete, duplicate, relocate and stats.

use serde::Deserialize;
use serde_json::{json, Value};

use super::{
    app::apply_options_template, args, busy, instance_by_id, worlds::count_worlds, InstanceArg,
    INSTANCES,
};
use crate::{
    actions::ActionRegistry,
    game::service,
    instances::{self, Instance, InstanceStore},
    store, unix_now, Core, CoreError, Permission as P,
};

pub(super) fn copy_dir(from: &std::path::Path, to: &std::path::Path) -> std::io::Result<()> {
    crate::fs_safe::copy_dir_no_symlinks(from, to, 64)
}

/// A readable folder name for `name` that no other instance or existing folder uses.
pub(super) fn free_dir(c: &Core, s: &InstanceStore, name: &str, own: Option<&str>) -> String {
    let root = c.instances_root();
    let mut taken: Vec<String> = s
        .instances
        .iter()
        .filter(|i| Some(i.id.as_str()) != own)
        .map(|i| i.dir_name().to_lowercase())
        .collect();
    if let Ok(rd) = std::fs::read_dir(&root) {
        let own_dir = own
            .and_then(|id| s.instances.iter().find(|i| i.id == id))
            .map(|i| i.dir_name().to_lowercase());
        taken.extend(
            rd.flatten()
                .map(|e| e.file_name().to_string_lossy().to_lowercase())
                .filter(|n| Some(n) != own_dir.as_ref()),
        );
    }
    // Windows folders are case-insensitive, so compare lowercased.
    instances::unique_folder(&instances::folder_base(name), |d| {
        taken.contains(&d.to_lowercase())
    })
}

/// A picked folder can back one instance only, and not the launcher's own folders.
pub(super) fn linked_free(
    c: &Core,
    s: &InstanceStore,
    dir: &std::path::Path,
) -> Result<(), CoreError> {
    if !dir.is_absolute() {
        return Err(CoreError::msg("Нужен полный путь к папке"));
    }
    let norm = |p: &std::path::Path| {
        p.to_string_lossy()
            .replace('\\', "/")
            .trim_end_matches('/')
            .to_lowercase()
    };
    let want = norm(dir);
    let root = c.instances_root();
    if s.instances.iter().any(|i| norm(&i.game_dir(&root)) == want) {
        return Err(CoreError::msg("Эта папка уже используется другой сборкой"));
    }
    let (r, d) = (norm(&root), norm(&c.data_dir));
    if want == r
        || want.starts_with(&format!("{r}/"))
        || want == d
        || want.starts_with(&format!("{d}/"))
    {
        return Err(CoreError::msg("Эта папка — внутри папок лаунчера"));
    }
    Ok(())
}

/// Gives a folder its new name; on failure (folder open elsewhere) keeps the old one.
fn move_dir(c: &Core, inst: &mut Instance, new_dir: String) {
    if inst.is_linked() || new_dir == inst.dir_name() {
        return;
    }
    let from = inst.game_dir(&c.instances_root());
    let to = c.instances_root().join(&new_dir);
    if !from.exists() || std::fs::rename(&from, &to).is_ok() {
        inst.dir = new_dir;
    }
}

/// `instances.update` / `instances.configure`; `full` also allows program-running fields.
async fn update_instance(
    c: std::sync::Arc<Core>,
    a: Value,
    full: bool,
) -> Result<Value, CoreError> {
    #[derive(Deserialize)]
    struct A {
        instance: String,
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        settings: Option<instances::InstanceSettings>,
        #[serde(default)]
        group: Option<String>,
    }
    let A {
        instance,
        name,
        settings,
        group,
    } = args(a)?;
    if let Some(g) = &group {
        if g.trim().chars().count() > 32 || g.chars().any(char::is_control) {
            return Err(CoreError::BadArgs(
                "Название группы — до 32 символов".into(),
            ));
        }
    }
    if let Some(s) = &settings {
        s.validate()?;
    }
    let _rg = c.relocate_lock.read().await;
    let _g = c.state_lock.lock().await;
    let mut s: InstanceStore = store::load(&c.path(INSTANCES))?;
    let i = s
        .instances
        .iter_mut()
        .find(|i| i.id == instance)
        .ok_or_else(|| CoreError::BadArgs(format!("no such instance: {instance}")))?;
    if let Some(n) = &name {
        instances::validate(n, &i.version)?;
        i.name = n.trim().to_owned();
    }
    if let Some(g) = group {
        i.group = g.trim().to_owned();
    }
    if let Some(mut set) = settings {
        if !full {
            set.keep_exec_from(&i.settings);
        }
        i.settings = set;
    }
    let k = s
        .instances
        .iter()
        .position(|i| i.id == instance)
        .expect("found above");
    // Renaming also renames the folder, unless the game is using it right now.
    if name.is_some() && !c.game_running.is_busy(&instance) {
        let dir = free_dir(&c, &s, &s.instances[k].name.clone(), Some(&instance));
        move_dir(&c, &mut s.instances[k], dir);
    }
    let out = serde_json::to_value(&s.instances[k])?;
    store::save(&c.path(INSTANCES), &s, false)?;
    Ok(out)
}

pub(super) fn register(r: &mut ActionRegistry) {
    r.register(
        "instances.list",
        P::InstancesRead,
        true,
        |c, _| async move {
            let _g = c.state_lock.lock().await;
            let s: InstanceStore = store::load(&c.path(INSTANCES))?;
            Ok(serde_json::to_value(s.instances)?)
        },
    );
    r.register(
        "instances.create",
        P::InstancesManage,
        true,
        |c, a| async move {
            #[derive(Deserialize)]
            struct A {
                name: String,
                version: String,
                #[serde(default)]
                loader: Option<String>,
                #[serde(default)]
                loader_version: Option<String>,
            }
            let A {
                name,
                version,
                loader,
                loader_version,
            } = args(a)?;
            instances::validate(&name, &version)?;
            let loader = loader.unwrap_or_else(|| "vanilla".into());
            if !instances::LOADERS.contains(&loader.as_str()) {
                return Err(CoreError::BadArgs(format!("unknown loader: {loader}")));
            }
            let loader_version = match (loader.as_str(), loader_version) {
                ("vanilla", _) => String::new(),
                (_, Some(v)) if !v.trim().is_empty() => {
                    if !instances::valid_version(&v) {
                        return Err(CoreError::BadArgs("invalid loader_version".into()));
                    }
                    v.trim().to_owned()
                }
                _ => crate::game::loader::latest(&c, &loader, &version).await?,
            };
            let _rg = c.relocate_lock.read().await;
            let _g = c.state_lock.lock().await;
            let mut s: InstanceStore = store::load(&c.path(INSTANCES))?;
            let name = name.trim().to_owned();
            let inst = Instance {
                id: uuid::Uuid::new_v4().to_string(),
                dir: free_dir(&c, &s, &name, None),
                path: String::new(),
                name,
                version,
                loader,
                loader_version,
                created_at: unix_now(),
                last_played: 0,
                playtime_secs: 0,
                settings: Default::default(),
                pack: None,
                group: String::new(),
                icon_url: String::new(),
            };
            let gd = inst.game_dir(&c.instances_root());
            std::fs::create_dir_all(&gd)?;
            apply_options_template(&c, &gd);
            s.instances.push(inst.clone());
            store::save(&c.path(INSTANCES), &s, false)?;
            Ok(serde_json::to_value(inst)?)
        },
    );
    // Instance root directory management.
    r.register(
        "instances.root",
        P::InstancesRead,
        false,
        |c, _| async move {
            let root = c.instances_root();
            let default = c.default_instances_root();
            Ok(json!({ "path": root, "default": default, "custom": root != default }))
        },
    );
    // Moves every instance folder to `path` (`null` = back to the default) and remembers it.
    r.register(
        "instances.move_root",
        P::Internal,
        false,
        |c, a| async move {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct A {
                path: Option<String>,
            }
            let A { path } = args(a)?;
            let default = c.default_instances_root();
            let new = path
                .map(std::path::PathBuf::from)
                .unwrap_or_else(|| default.clone());
            let (run, start) = c.game_running.list();
            if !run.is_empty() || !start.is_empty() {
                return Err(CoreError::msg("Сначала закройте игру"));
            }
            // Hold exclusive `relocate_lock` (NOT global `state_lock`) across the multi-GB move
            // so accounts, themes, settings reads, and addons remain responsive.
            let _wg = c.relocate_lock.write().await;
            let (old, dirs) = {
                let _g = c.state_lock.lock().await;
                let old = c.instances_root();
                if new == old {
                    return Ok(json!({ "path": old, "moved": 0 }));
                }
                let s: InstanceStore = store::load(&c.path(INSTANCES))?;
                let dirs: Vec<String> = s
                    .instances
                    .iter()
                    .filter(|i| !i.is_linked())
                    .map(|i| i.dir_name().to_owned())
                    .collect();
                crate::relocate::check_target(&old, &new, &c.data_dir, &dirs)?;
                (old, dirs)
            };
            let p = service::progress_for(&c, crate::relocate::PROGRESS_KEY);
            let (o, n, pp) = (old.clone(), new.clone(), std::sync::Arc::clone(&p));
            let moved =
                tokio::task::spawn_blocking(move || crate::relocate::move_all(&dirs, &o, &n, &pp))
                    .await
                    .map_err(|e| CoreError::msg(e.to_string()))??;
            let _g = c.state_lock.lock().await;
            let mut st = c.settings()?.as_ref().clone();
            st.instances_dir = crate::relocate::to_setting(&new, &default);
            c.save_settings(&st)?;
            Ok(json!({ "path": new, "moved": moved }))
        },
    );
    // Rename and/or replace per-instance settings.
    r.register("instances.update", P::InstancesManage, false, |c, a| {
        update_instance(c, a, false)
    });
    // Same, but may also change Java, JVM arguments, variables and hooks.
    r.register("instances.configure", P::Internal, false, |c, a| {
        update_instance(c, a, true)
    });
    r.register(
        "instances.delete",
        P::InstancesManage,
        false,
        |c, a| async move {
            let InstanceArg { instance } = args(a)?;
            busy(&c, &instance)?;
            let _rg = c.relocate_lock.read().await;
            let trash = {
                let _g = c.state_lock.lock().await;
                let mut s: InstanceStore = store::load(&c.path(INSTANCES))?;
                let k = s
                    .instances
                    .iter()
                    .position(|i| i.id == instance)
                    .ok_or_else(|| CoreError::BadArgs(format!("no such instance: {instance}")))?;
                if s.instances[k].is_linked() {
                    // A folder the user picked stays exactly as it is; only the launcher forgets it.
                    s.instances.remove(k);
                    store::save(&c.path(INSTANCES), &s, false)?;
                    crate::art::forget(&c.data_dir, &instance);
                    return Ok(json!({ "instance": instance, "deleted": true, "files_removed": false, "kept_folder": true }));
                }
                let dir = s.instances[k].game_dir(&c.instances_root());
                // Move the folder aside first: if a file is locked, nothing is lost and the
                // instance stays. Only then forget it and remove the files outside the lock.
                let trash = c
                    .instances_root()
                    .join(format!(".deleting-{instance}-{}", uuid::Uuid::new_v4()));
                let moved = if dir.exists() {
                    std::fs::rename(&dir, &trash).map_err(|e| {
                        CoreError::msg(format!(
                            "can't delete the folder (is it open in another program?): {e}"
                        ))
                    })?;
                    true
                } else {
                    false
                };
                s.instances.remove(k);
                store::save(&c.path(INSTANCES), &s, false)?;
                crate::art::forget(&c.data_dir, &instance);
                moved.then_some(trash)
            };
            let cleaned = match trash {
                Some(t) => tokio::task::spawn_blocking(move || std::fs::remove_dir_all(&t).is_ok())
                    .await
                    .unwrap_or(false),
                None => true,
            };
            Ok(json!({ "instance": instance, "deleted": true, "files_removed": cleaned }))
        },
    );
    // Copies settings and the game folder (worlds, mods, configs) outside `state_lock`.
    r.register(
        "instances.duplicate",
        P::InstancesManage,
        false,
        |c, a| async move {
            #[derive(Deserialize)]
            struct A {
                instance: String,
                #[serde(default)]
                name: Option<String>,
            }
            let A { instance, name } = args(a)?;
            busy(&c, &instance)?;
            let _rg = c.relocate_lock.read().await;
            let (copy, from, to) = {
                let _g = c.state_lock.lock().await;
                let s: InstanceStore = store::load(&c.path(INSTANCES))?;
                let src = s
                    .instances
                    .iter()
                    .find(|i| i.id == instance)
                    .cloned()
                    .ok_or_else(|| CoreError::BadArgs(format!("no such instance: {instance}")))?;
                let from = src.game_dir(&c.instances_root());
                let name = name.unwrap_or_else(|| format!("{} (2)", src.name));
                instances::validate(&name, &src.version)?;
                let name = name.trim().to_owned();
                let dir = free_dir(&c, &s, &name, None);
                let to = c.instances_root().join(&dir);
                // Reserve the folder name immediately so concurrent creates don't collide.
                std::fs::create_dir_all(&to)?;
                let copy = Instance {
                    id: uuid::Uuid::new_v4().to_string(),
                    dir,
                    path: String::new(),
                    name,
                    created_at: unix_now(),
                    last_played: 0,
                    playtime_secs: 0,
                    ..src
                };
                (copy, from, to)
            };
            let to_clone = to.clone();
            let copy_res = tokio::task::spawn_blocking(move || -> std::io::Result<()> {
                if from.is_dir() {
                    copy_dir(&from, &to_clone)?;
                }
                Ok(())
            })
            .await
            .map_err(|e| CoreError::msg(e.to_string()))?;
            if let Err(e) = copy_res {
                let _ = tokio::task::spawn_blocking(move || std::fs::remove_dir_all(&to)).await;
                return Err(e.into());
            }
            {
                let _g = c.state_lock.lock().await;
                let mut s: InstanceStore = store::load(&c.path(INSTANCES))?;
                s.instances.push(copy.clone());
                store::save(&c.path(INSTANCES), &s, false)?;
            }
            crate::art::copy(&c.data_dir, &instance, &copy.id);
            Ok(serde_json::to_value(copy)?)
        },
    );
    // The UI opens it with the shell (Tauri opener).
    r.register(
        "instances.folder",
        P::InstancesRead,
        true,
        |c, a| async move {
            let InstanceArg { instance } = args(a)?;
            let i = instance_by_id(&c, &instance)?;
            let dir = i.game_dir(&c.instances_root());
            std::fs::create_dir_all(&dir)?;
            Ok(json!({ "instance": instance, "path": dir }))
        },
    );
    // Installation tab: preview mod compatibility before changing MC version / loader.
    r.register(
        "instances.migrate_plan",
        P::InstancesRead,
        false,
        |c, a| async move {
            #[derive(Deserialize)]
            struct A {
                instance: String,
                version: String,
                loader: String,
            }
            let A {
                instance,
                version,
                loader,
            } = args(a)?;
            let i = instance_by_id(&c, &instance)?;
            instances::validate(&i.name, &version)?;
            if !instances::LOADERS.contains(&loader.as_str()) {
                return Err(CoreError::BadArgs(format!("unknown loader: {loader}")));
            }
            let gd = i.game_dir(&c.instances_root());
            let entries = crate::mods::list(&gd, crate::modrinth::Kind::Mod)?;
            let target_loaders = crate::modrinth::Kind::Mod.supports(&loader, &version);
            let mut compatible = Vec::new();
            let mut incompatible = Vec::new();
            let mut manual = Vec::new();
            let Some(t_loaders) = target_loaders else {
                // Switching to vanilla: every enabled mod is incompatible.
                for m in entries {
                    incompatible.push(json!({ "file": m.file, "title": m.title, "reason": "vanilla" }));
                }
                return Ok(json!({ "compatible": compatible, "incompatible": incompatible, "manual": manual }));
            };
            let mut checks = Vec::new();
            for m in entries {
                if let Some(src) = &m.source {
                    checks.push((m.file, m.title, src.project_id.clone()));
                } else {
                    manual.push(json!({ "file": m.file, "title": m.title }));
                }
            }
            for chunk in checks.chunks(8) {
                let res = futures_util::future::join_all(chunk.iter().map(|(_, _, pid)| {
                    crate::catalog::versions(&c, pid, &version, &t_loaders)
                }))
                .await;
                for ((file, title, pid), got) in chunk.iter().zip(res) {
                    let pick = got
                        .ok()
                        .and_then(|vs| crate::modrinth::pick(&vs, &version, &t_loaders).cloned());
                    if let Some(v) = pick {
                        compatible.push(json!({
                            "file": file, "title": title, "project_id": pid,
                            "version_id": v.id, "version_number": v.version_number,
                        }));
                    } else {
                        incompatible.push(json!({ "file": file, "title": title, "project_id": pid }));
                    }
                }
            }
            Ok(json!({ "compatible": compatible, "incompatible": incompatible, "manual": manual }))
        },
    );
    // Installation tab: another game version or loader for an existing instance.
    r.register(
        "instances.set_game",
        P::InstancesManage,
        false,
        |c, a| async move {
            #[derive(Deserialize)]
            struct A {
                instance: String,
                version: String,
                loader: String,
                #[serde(default)]
                loader_version: Option<String>,
            }
            let A {
                instance,
                version,
                loader,
                loader_version,
            } = args(a)?;
            if c.game_running.is_busy(&instance) {
                return Err(CoreError::msg("Сначала закройте игру"));
            }
            let cur = instance_by_id(&c, &instance)?;
            instances::validate(&cur.name, &version)?;
            if !instances::LOADERS.contains(&loader.as_str()) {
                return Err(CoreError::BadArgs(format!("unknown loader: {loader}")));
            }
            let loader_version = match (loader.as_str(), loader_version) {
                ("vanilla", _) => String::new(),
                (_, Some(v)) if !v.trim().is_empty() => {
                    if !instances::valid_version(&v) {
                        return Err(CoreError::BadArgs("invalid loader_version".into()));
                    }
                    v.trim().to_owned()
                }
                _ => crate::game::loader::latest(&c, &loader, &version).await?,
            };
            let _g = c.state_lock.lock().await;
            let mut s: InstanceStore = store::load(&c.path(INSTANCES))?;
            let i = s
                .instances
                .iter_mut()
                .find(|i| i.id == instance)
                .ok_or_else(|| CoreError::BadArgs(format!("no such instance: {instance}")))?;
            i.version = version;
            i.loader = loader;
            i.loader_version = loader_version;
            let out = serde_json::to_value(&*i)?;
            store::save(&c.path(INSTANCES), &s, false)?;
            Ok(out)
        },
    );
    r.register(
        "instances.unlink",
        P::InstancesManage,
        false,
        |c, a| async move {
            let InstanceArg { instance } = args(a)?;
            let _g = c.state_lock.lock().await;
            let mut s: InstanceStore = store::load(&c.path(INSTANCES))?;
            let i = s
                .instances
                .iter_mut()
                .find(|i| i.id == instance)
                .ok_or_else(|| CoreError::BadArgs(format!("no such instance: {instance}")))?;
            i.pack = None;
            let out = serde_json::to_value(&*i)?;
            store::save(&c.path(INSTANCES), &s, false)?;
            Ok(out)
        },
    );
    // Cheap counts for the home hover card: folder listings only, nothing is parsed.
    r.register(
        "instances.stats",
        P::InstancesRead,
        false,
        |c, a| async move {
            let InstanceArg { instance } = args(a)?;
            let i = instance_by_id(&c, &instance)?;
            let gd = i.game_dir(&c.instances_root());
            tokio::task::spawn_blocking(move || {
                let names = |d: &str| -> Vec<String> {
                    std::fs::read_dir(gd.join(d))
                        .map(|rd| {
                            rd.flatten()
                                .filter_map(|e| e.file_name().into_string().ok())
                                .filter(|n| !n.starts_with('.'))
                                .collect()
                        })
                        .unwrap_or_default()
                };
                let mods = names("mods");
                let packs = |d: &str| {
                    names(d)
                        .iter()
                        .filter(|n| !n.ends_with(".txt") && !n.ends_with(".disabled"))
                        .count()
                };
                json!({
                    "mods": mods.iter().filter(|n| n.ends_with(".jar")).count(),
                    "mods_off": mods.iter().filter(|n| n.ends_with(".jar.disabled")).count(),
                    "resourcepacks": packs("resourcepacks"),
                    "shaderpacks": packs("shaderpacks"),
                    "worlds": count_worlds(&gd.join("saves")),
                    "screenshots": crate::media::list_shots(&gd).len(),
                })
            })
            .await
            .map_err(|e| CoreError::msg(e.to_string()))
        },
    );
}
