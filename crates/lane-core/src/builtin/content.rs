//! Mods, resource packs, data packs, shaders and Modrinth/CurseForge catalog actions.

use serde::Deserialize;
use serde_json::{json, Value};

use super::{args, idle, instance_by_id, valid_world};
use crate::{
    actions::ActionRegistry,
    catalog, curseforge,
    instances::Instance,
    modrinth::{self, Kind},
    mods, people, Core, CoreError, Permission as P,
};

#[derive(Deserialize)]
struct ModArg {
    instance: String,
    file: String,
    #[serde(default)]
    enabled: bool,
    #[serde(default)]
    kind: Kind,
    #[serde(default)]
    world: Option<String>,
}

#[derive(Deserialize)]
struct KindArg {
    instance: String,
    #[serde(default)]
    kind: Kind,
    /// World folder under `saves/`, for data packs.
    #[serde(default)]
    world: Option<String>,
}

/// Folder whose `<kind folder>/` holds the content: the instance folder, or
/// for data packs the chosen world inside it.
fn content_root(
    c: &Core,
    i: &Instance,
    kind: Kind,
    world: Option<&str>,
) -> Result<std::path::PathBuf, CoreError> {
    let gd = i.game_dir(&c.instances_root());
    if kind != Kind::Datapack {
        return Ok(gd);
    }
    let w = world
        .filter(|w| valid_world(w))
        .ok_or_else(|| CoreError::BadArgs("Выберите мир для датапака".into()))?;
    let dir = gd.join("saves").join(w);
    if !dir.is_dir() {
        return Err(CoreError::BadArgs("Мир не найден".into()));
    }
    Ok(dir)
}

/// Modrinth loaders the instance's content of `kind` must fit, or why it can't have any.
pub(super) fn content_loaders(i: &Instance, kind: Kind) -> Result<Vec<&'static str>, CoreError> {
    kind.supports(&i.loader, &i.version).ok_or_else(|| {
        CoreError::BadArgs(match kind {
            Kind::Shader => "шейдерам нужна сборка с загрузчиком".into(),
            Kind::Datapack => "датапаки есть только с Minecraft 1.13".into(),
            Kind::Modpack => "сборка устанавливается как новая сборка".into(),
            _ => "в Vanilla моды недоступны".into(),
        })
    })
}

/// Mods are loaded once at start and their jars stay open, so changing them waits for the
/// game to close. Resource packs, shaders and datapacks are picked up live.
fn idle_kind(c: &Core, i: &Instance, kind: Kind) -> Result<(), CoreError> {
    if kind == Kind::Mod {
        idle(c, i)?;
    }
    Ok(())
}

fn project_arg(a: Value) -> Result<String, CoreError> {
    #[derive(Deserialize)]
    struct A {
        id: String,
    }
    let A { id } = args(a)?;
    if !catalog::valid_id(&id) {
        return Err(CoreError::msg("Неверный проект"));
    }
    Ok(id)
}

pub(super) fn register(r: &mut ActionRegistry) {
    // Modrinth/CurseForge search for one content kind, already filtered to the
    // instance's game version and loader.
    r.register("mods.search", P::Network, false, |c, a| async move {
        #[derive(Deserialize)]
        struct A {
            #[serde(default)]
            instance: Option<String>,
            /// Filters when browsing without an instance.
            #[serde(default)]
            loader: Option<String>,
            #[serde(default)]
            mc: Option<String>,
            #[serde(default)]
            kind: Kind,
            #[serde(default)]
            query: String,
            #[serde(default)]
            offset: u32,
            #[serde(default)]
            limit: Option<u32>,
            #[serde(default)]
            categories: Vec<String>,
            #[serde(default)]
            sort: String,
            #[serde(default)]
            loaders: Vec<String>,
            #[serde(default)]
            versions: Vec<String>,
            #[serde(default)]
            environment: Option<String>,
            #[serde(default)]
            open_source: bool,
            #[serde(default)]
            exclude: Vec<String>,
            /// `modrinth` (default) or `curseforge`.
            #[serde(default)]
            source: String,
        }
        let a: A = args(a)?;
        let (mc, loaders) = match a.instance.as_deref().filter(|s| !s.is_empty()) {
            Some(id) => {
                let i = instance_by_id(&c, id)?;
                let Some(l) = a.kind.supports(&i.loader, &i.version) else {
                    return Ok(json!({ "supported": false, "hits": [], "total_hits": 0 }));
                };
                (i.version, l)
            }
            None => {
                let mc =
                    a.mc.filter(|m| modrinth::valid_version(m))
                        .unwrap_or_default();
                let loaders: Vec<&'static str> = match a.kind {
                    Kind::Mod | Kind::Modpack => {
                        let mut v: Vec<&'static str> = Vec::new();
                        for l in a.loader.iter().chain(a.loaders.iter()) {
                            if let Some(n) = modrinth::loader_name(l) {
                                if !v.contains(&n) {
                                    v.push(n);
                                }
                            }
                        }
                        v
                    }
                    _ => Vec::new(),
                };
                (mc, loaders)
            }
        };
        let q = modrinth::Query {
            text: &a.query,
            kind: a.kind,
            mc: &mc,
            loaders: &loaders,
            categories: &a.categories,
            versions: &a.versions,
            env: a
                .environment
                .as_deref()
                .filter(|e| matches!(*e, "client" | "server" | "both"))
                .unwrap_or(""),
            open_source: a.open_source,
            exclude: &a.exclude,
            sort: &a.sort,
            offset: a.offset.min(10_000),
            limit: a.limit.unwrap_or(20).clamp(5, 50),
        };
        let page = if a.source == "curseforge" {
            curseforge::search(&c, &q).await?
        } else {
            modrinth::search(&c, &q).await?
        };
        Ok(json!({ "supported": true, "hits": page.hits, "total_hits": page.total_hits }))
    });
    // The project page: Modrinth's project and every version, newest first.
    r.register("modrinth.project", P::Network, false, |c, a| async move {
        let id = project_arg(a)?;
        Ok(serde_json::to_value(catalog::project_page(&c, &id).await?)?)
    });
    r.register("modrinth.versions", P::Network, false, |c, a| async move {
        let id = project_arg(a)?;
        Ok(serde_json::to_value(
            catalog::project_versions(&c, &id).await?,
        )?)
    });
    // Who made a project, and a creator's page with every project of theirs.
    r.register("catalog.credits", P::Network, false, |c, a| async move {
        let id = project_arg(a)?;
        people::credits(&c, &id).await
    });
    r.register("catalog.person", P::Network, false, |c, a| async move {
        #[derive(Deserialize)]
        struct A {
            kind: String,
            id: String,
        }
        let A { kind, id } = args(a)?;
        people::profile(&c, &kind, &id).await
    });
    r.register("mods.categories", P::Network, false, |c, a| async move {
        #[derive(Deserialize)]
        struct A {
            #[serde(default)]
            kind: Kind,
            #[serde(default)]
            source: String,
        }
        let A { kind, source } = args(a)?;
        if source == "curseforge" {
            let cats = curseforge::categories(&c, kind).await?;
            return Ok(json!(curseforge::category_rows(kind, &cats)));
        }
        let tags: Vec<Value> = c
            .http()
            .get(format!("{}/tag/category", modrinth::API))
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        let out: Vec<Value> = tags
            .iter()
            .filter(|t| t["project_type"] == kind.category_type())
            .filter_map(|t| {
                let name = t["name"].as_str()?;
                modrinth::valid_category(name)
                    .then(|| json!({ "name": name, "header": t["header"].as_str().unwrap_or("") }))
            })
            .collect();
        Ok(json!(out))
    });
    r.register("mods.list", P::InstancesRead, false, |c, a| async move {
        let KindArg {
            instance,
            kind,
            world,
        } = args(a)?;
        let i = instance_by_id(&c, &instance)?;
        let root = content_root(&c, &i, kind, world.as_deref())?;
        Ok(serde_json::to_value(mods::list(&root, kind)?)?)
    });
    // Installs a project (a given version or the best fit; mods also bring
    // their required dependencies); resolves when done.
    r.register(
        "mods.install",
        P::InstancesManage,
        false,
        |c, a| async move {
            #[derive(Deserialize)]
            struct A {
                instance: String,
                project: String,
                #[serde(default)]
                kind: Kind,
                #[serde(default)]
                version: Option<String>,
                #[serde(default)]
                world: Option<String>,
            }
            let a: A = args(a)?;
            let i = instance_by_id(&c, &a.instance)?;
            let loaders = content_loaders(&i, a.kind)?;
            idle_kind(&c, &i, a.kind)?;
            let gd = content_root(&c, &i, a.kind, a.world.as_deref())?;
            let t = mods::Target {
                game_dir: &gd,
                kind: a.kind,
                mc: &i.version,
                loaders: &loaders,
            };
            let added = mods::install(&c, t, &a.project, a.version.as_deref()).await?;
            Ok(json!({ "added": added }))
        },
    );
    r.register(
        "mods.toggle",
        P::InstancesManage,
        false,
        |c, a| async move {
            let ModArg {
                instance,
                file,
                enabled,
                kind,
                world,
            } = args(a)?;
            let i = instance_by_id(&c, &instance)?;
            idle_kind(&c, &i, kind)?;
            let root = content_root(&c, &i, kind, world.as_deref())?;
            let _g = c.state_lock.lock().await;
            mods::set_enabled(&root, kind, &file, enabled)?;
            Ok(json!({ "file": file, "enabled": enabled }))
        },
    );
    r.register(
        "mods.remove",
        P::InstancesManage,
        false,
        |c, a| async move {
            let ModArg {
                instance,
                file,
                kind,
                world,
                ..
            } = args(a)?;
            let i = instance_by_id(&c, &instance)?;
            idle_kind(&c, &i, kind)?;
            let root = content_root(&c, &i, kind, world.as_deref())?;
            let _g = c.state_lock.lock().await;
            mods::remove(&root, kind, &file)?;
            Ok(json!({ "file": file }))
        },
    );
    // The list with Modrinth metadata filled in (author, license, sides,
    // required projects); unindexed files are identified by hash.
    r.register("mods.meta", P::InstancesManage, false, |c, a| async move {
        let KindArg {
            instance,
            kind,
            world,
        } = args(a)?;
        let i = instance_by_id(&c, &instance)?;
        let root = content_root(&c, &i, kind, world.as_deref())?;
        Ok(serde_json::to_value(
            mods::refresh_meta(&c, &root, kind).await?,
        )?)
    });
    // Every version of the project behind a file, with `compatible`.
    r.register("mods.versions", P::Network, false, |c, a| async move {
        let ModArg {
            instance,
            file,
            kind,
            world,
            ..
        } = args(a)?;
        let i = instance_by_id(&c, &instance)?;
        let loaders = content_loaders(&i, kind)?;
        let gd = content_root(&c, &i, kind, world.as_deref())?;
        let t = mods::Target {
            game_dir: &gd,
            kind,
            mc: &i.version,
            loaders: &loaders,
        };
        Ok(serde_json::to_value(
            mods::versions_for(&c, t, &file).await?,
        )?)
    });
    // Switches a file to another version of its project (update or downgrade).
    r.register(
        "mods.switch",
        P::InstancesManage,
        false,
        |c, a| async move {
            #[derive(Deserialize)]
            struct A {
                instance: String,
                file: String,
                version: String,
                #[serde(default)]
                kind: Kind,
                #[serde(default)]
                world: Option<String>,
            }
            let a: A = args(a)?;
            let i = instance_by_id(&c, &a.instance)?;
            let loaders = content_loaders(&i, a.kind)?;
            idle_kind(&c, &i, a.kind)?;
            let gd = content_root(&c, &i, a.kind, a.world.as_deref())?;
            let t = mods::Target {
                game_dir: &gd,
                kind: a.kind,
                mc: &i.version,
                loaders: &loaders,
            };
            let title = mods::switch(&c, t, &a.file, &a.version).await?;
            Ok(json!({ "title": title }))
        },
    );
    // «Заморозить версию»: updates skip a frozen file.
    r.register("mods.lock", P::InstancesManage, false, |c, a| async move {
        #[derive(Deserialize)]
        struct A {
            instance: String,
            file: String,
            locked: bool,
            #[serde(default)]
            kind: Kind,
            #[serde(default)]
            world: Option<String>,
        }
        let a: A = args(a)?;
        let i = instance_by_id(&c, &a.instance)?;
        idle_kind(&c, &i, a.kind)?;
        let root = content_root(&c, &i, a.kind, a.world.as_deref())?;
        let _g = c.state_lock.lock().await;
        mods::set_locked(&root, a.kind, &a.file, a.locked)?;
        Ok(json!({ "file": a.file, "locked": a.locked }))
    });
    // Where a content file is on disk («Показать файл»).
    r.register("mods.path", P::Internal, false, |c, a| async move {
        let ModArg {
            instance,
            file,
            kind,
            world,
            ..
        } = args(a)?;
        let i = instance_by_id(&c, &instance)?;
        let root = content_root(&c, &i, kind, world.as_deref())?;
        let path = mods::path_of(&root, kind, &file)?;
        Ok(json!({ "path": path.to_string_lossy() }))
    });
    // Copies files the user picked (native dialog or drop) into the instance.
    r.register("mods.add_files", P::Internal, false, |c, a| async move {
        #[derive(Deserialize)]
        struct A {
            instance: String,
            paths: Vec<String>,
            #[serde(default)]
            kind: Kind,
            #[serde(default)]
            world: Option<String>,
        }
        let a: A = args(a)?;
        let i = instance_by_id(&c, &a.instance)?;
        idle_kind(&c, &i, a.kind)?;
        let root = content_root(&c, &i, a.kind, a.world.as_deref())?;
        let paths: Vec<std::path::PathBuf> = a.paths.iter().map(std::path::PathBuf::from).collect();
        let added = tokio::task::spawn_blocking(move || mods::add_files(&root, a.kind, &paths))
            .await
            .map_err(|e| CoreError::msg(e.to_string()))??;
        Ok(json!({ "added": added }))
    });
    // Newer fitting versions of installed Modrinth content of one kind.
    r.register("mods.updates", P::Network, false, |c, a| async move {
        let KindArg {
            instance,
            kind,
            world,
        } = args(a)?;
        let i = instance_by_id(&c, &instance)?;
        let Some(loaders) = kind.supports(&i.loader, &i.version) else {
            return Ok(json!([]));
        };
        let gd = content_root(&c, &i, kind, world.as_deref())?;
        let t = mods::Target {
            game_dir: &gd,
            kind,
            mc: &i.version,
            loaders: &loaders,
        };
        Ok(serde_json::to_value(mods::updates(&c, t).await?)?)
    });
    // Updates one file or, without it, everything of that kind with an update.
    r.register(
        "mods.update",
        P::InstancesManage,
        false,
        |c, a| async move {
            #[derive(Deserialize)]
            struct A {
                instance: String,
                #[serde(default)]
                kind: Kind,
                #[serde(default)]
                file: Option<String>,
                #[serde(default)]
                files: Option<Vec<String>>,
                #[serde(default)]
                world: Option<String>,
            }
            let A {
                instance,
                kind,
                file,
                files,
                world,
            } = args(a)?;
            let i = instance_by_id(&c, &instance)?;
            let loaders = content_loaders(&i, kind)?;
            idle_kind(&c, &i, kind)?;
            let gd = content_root(&c, &i, kind, world.as_deref())?;
            let t = mods::Target {
                game_dir: &gd,
                kind,
                mc: &i.version,
                loaders: &loaders,
            };
            let batch: Option<Vec<String>> = match (files, file) {
                (Some(mut list), Some(f)) => {
                    list.push(f);
                    Some(list)
                }
                (Some(list), None) => Some(list),
                (None, Some(f)) => Some(vec![f]),
                (None, None) => None,
            };
            let done = mods::apply_updates_batch(&c, t, batch.as_deref()).await?;
            Ok(json!({ "updated": done }))
        },
    );
}
