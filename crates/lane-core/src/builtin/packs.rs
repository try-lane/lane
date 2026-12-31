//! Modpack install/update/import/export and foreign launcher import actions.

use serde::Deserialize;
use serde_json::{json, Value};

use super::{
    args, idle, instance_by_id,
    instances::{free_dir, linked_free},
    InstanceArg, INSTANCES,
};
use crate::{
    actions::ActionRegistry,
    catalog, curseforge,
    game::service,
    instances::{self, Instance, InstanceStore},
    modrinth, mods, mrpack, store, unix_now, Core, CoreError, Permission as P,
};

/// Downloads a Modrinth/CurseForge modpack version (the newest release by default)
/// and installs it like an imported `.mrpack`.
async fn install_modpack(
    c: &Core,
    project: &str,
    version: Option<&str>,
    loaders: &[String],
    token: &str,
) -> Result<Value, CoreError> {
    let versions = catalog::project_versions(c, project).await?;
    let v = match version {
        Some(id) => versions.iter().find(|v| v.id == id),
        None => {
            let s = c.settings()?;
            let order: Vec<&str> = crate::settings::loader_order(&s.loader_priority)
                .into_iter()
                .filter(|l| loaders.is_empty() || loaders.iter().any(|x| x == l))
                .collect();
            modrinth::pick_pack(&versions, &order)
        }
    }
    .ok_or_else(|| CoreError::msg("У сборки нет подходящей версии"))?;
    let icon_url = catalog::project(c, project)
        .await
        .ok()
        .and_then(|p| p.icon_url)
        .filter(|u| u.starts_with("https://") && u.len() <= 512);
    let path = fetch_pack(c, v).await?;
    let res = import_mrpack(c, token, &path, Some(pack_ref(v)), icon_url).await;
    let _ = std::fs::remove_file(&path);
    res
}

fn pack_ref(v: &modrinth::Version) -> instances::PackRef {
    instances::PackRef {
        project_id: v.project_id.clone(),
        version_id: v.id.clone(),
        version_number: v.version_number.clone(),
    }
}

/// Downloads a pack version's `.mrpack` (cdn.modrinth.com / CF only, SHA1-checked) into `imports/`.
async fn fetch_pack(c: &Core, v: &modrinth::Version) -> Result<std::path::PathBuf, CoreError> {
    let is_pack = |f: &&modrinth::VersionFile| {
        f.filename.ends_with(".mrpack")
            || (f.filename.ends_with(".zip") && curseforge::download_ok(&f.url))
    };
    let f = v
        .files
        .iter()
        .filter(is_pack)
        .find(|f| f.primary)
        .or_else(|| v.files.iter().find(is_pack))
        .ok_or_else(|| CoreError::msg("В этой версии нет файла сборки"))?;
    let host_ok = f.url.starts_with("https://cdn.modrinth.com/") || curseforge::download_ok(&f.url);
    if !host_ok || f.size > mrpack::MAX_PACK_FILE {
        return Err(CoreError::msg("Файл сборки не прошёл проверку"));
    }
    // Streamed to disk: big packs never sit in memory.
    use sha1::Digest;
    use std::io::Write;
    let mut resp = c
        .http_stream()
        .get(&f.url)
        .send()
        .await?
        .error_for_status()?;
    let (_, dest) = mrpack::new_staged(&c.data_dir)?;
    let mut tmp = dest.as_os_str().to_owned();
    tmp.push(format!(".{}.part", uuid::Uuid::new_v4()));
    let tmp = std::path::PathBuf::from(tmp);
    let mut out = std::io::BufWriter::new(std::fs::File::create(&tmp)?);
    let mut h = sha1::Sha1::new();
    let mut got: u64 = 0;
    while let Some(chunk) = resp.chunk().await? {
        got += chunk.len() as u64;
        if got > mrpack::MAX_PACK_FILE {
            drop(out);
            let _ = std::fs::remove_file(&tmp);
            return Err(CoreError::msg("Файл сборки не прошёл проверку"));
        }
        h.update(&chunk);
        out.write_all(&chunk)?;
    }
    out.flush()?;
    drop(out);
    let sum: String = h.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if !f.hashes.sha1.is_empty() && !sum.eq_ignore_ascii_case(&f.hashes.sha1) {
        let _ = std::fs::remove_file(&tmp);
        return Err(CoreError::msg("Файл сборки повреждён, попробуйте ещё раз"));
    }
    std::fs::rename(&tmp, &dest)?;
    Ok(dest)
}

/// Pack versions an instance can move to: same loader (any for vanilla), newest first.
fn pack_versions<'a>(i: &Instance, vs: &'a [modrinth::Version]) -> Vec<&'a modrinth::Version> {
    vs.iter()
        .filter(|v| i.loader == "vanilla" || v.loaders.contains(&i.loader))
        .collect()
}

fn latest_pack<'a>(i: &Instance, vs: &'a [modrinth::Version]) -> Option<&'a modrinth::Version> {
    let ok = pack_versions(i, vs);
    ok.iter()
        .find(|v| v.version_type == "release")
        .or(ok.first())
        .copied()
}

/// A pack's plan: a Modrinth `.mrpack`, or a CurseForge export (`manifest.json`).
async fn read_plan(c: &Core, path: &std::path::Path) -> Result<mrpack::Plan, CoreError> {
    enum RawPlan {
        Mrpack(mrpack::Plan),
        CurseForge(curseforge::Manifest),
    }
    let p = path.to_path_buf();
    let raw = tokio::task::spawn_blocking(move || -> Result<RawPlan, CoreError> {
        let file = std::fs::File::open(&p)
            .map_err(|_| CoreError::BadArgs("Файл сборки не найден, выберите его снова".into()))?;
        let mut z = zip::ZipArchive::new(file)
            .map_err(|_| CoreError::BadArgs("Это не сборка Modrinth или CurseForge".into()))?;
        if curseforge::is_pack(&mut z) {
            Ok(RawPlan::CurseForge(curseforge::read_manifest(&mut z)?))
        } else {
            Ok(RawPlan::Mrpack(mrpack::plan(
                mrpack::read_index(&mut z)?,
                std::path::Path::new(""),
            )?))
        }
    })
    .await
    .map_err(|e| CoreError::msg(e.to_string()))??;
    match raw {
        RawPlan::Mrpack(plan) => Ok(plan),
        RawPlan::CurseForge(m) => curseforge::pack_plan(c, m).await,
    }
}

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
struct PackManifestV2 {
    #[serde(default)]
    files: Vec<String>,
    #[serde(default)]
    overrides: std::collections::BTreeMap<String, String>,
}

#[derive(serde::Deserialize)]
#[serde(untagged)]
enum StoredPackFiles {
    V2(PackManifestV2),
    V1(Vec<String>),
}

fn load_pack_manifest(game_dir: &std::path::Path) -> PackManifestV2 {
    let p = game_dir.join(instances::PACK_FILES);
    let Ok(bytes) = std::fs::read(&p) else {
        return PackManifestV2::default();
    };
    match serde_json::from_slice::<StoredPackFiles>(&bytes) {
        Ok(StoredPackFiles::V2(m)) => m,
        Ok(StoredPackFiles::V1(files)) => PackManifestV2 {
            files,
            overrides: Default::default(),
        },
        Err(_) => PackManifestV2::default(),
    }
}

async fn fill_from_pack(
    c: &Core,
    archive_path: &std::path::Path,
    plan: &mut mrpack::Plan,
    game_dir: &std::path::Path,
    prev_overrides: &std::collections::BTreeMap<String, String>,
    p: &std::sync::Arc<crate::game::download::Progress>,
) -> Result<PackManifestV2, CoreError> {
    let mut jars = Vec::new();
    // Hand-downloaded files belong to the pack too: a later update replaces them.
    let owned: Vec<String> = plan
        .tasks
        .iter()
        .map(|t| t.path.to_string_lossy().replace('\\', "/"))
        .chain(plan.blocked_files.iter().map(|b| b.rel.clone()))
        .collect();
    let tasks: Vec<_> = std::mem::take(&mut plan.tasks)
        .into_iter()
        .filter(|t| {
            !game_dir
                .join(format!("{}{}", t.path.display(), ".disabled"))
                .exists()
        })
        .map(|mut t| {
            let name = t.path.file_name().map(|n| n.to_string_lossy().into_owned());
            if let Some(name) = name.filter(|n| {
                t.path.parent() == Some(std::path::Path::new("mods")) && mods::check_name(n).is_ok()
            }) {
                jars.push((name, t.sha1.clone()));
            }
            t.path = game_dir.join(&t.path);
            t
        })
        .collect();
    p.set_stage("files");
    // Modpack files come from their own hosts, never from a game-file mirror.
    crate::game::download::fetch_all(
        c.http_stream(),
        tasks,
        std::sync::Arc::clone(p),
        &crate::mirror::Rule::Never,
    )
    .await?;
    p.set_stage("overrides");
    let ap = archive_path.to_path_buf();
    let gd = game_dir.to_path_buf();
    let ovs = plan.overrides.clone();
    let prev = prev_overrides.clone();
    let tracked_overrides = tokio::task::spawn_blocking(
        move || -> Result<std::collections::BTreeMap<String, String>, CoreError> {
            let file = std::fs::File::open(&ap)?;
            let mut z = zip::ZipArchive::new(file)
                .map_err(|_| CoreError::BadArgs("Это не сборка Modrinth или CurseForge".into()))?;
            let (_, tracked) = mrpack::extract_overrides_tracked(&mut z, &gd, &ovs, &prev)?;
            Ok(tracked)
        },
    )
    .await
    .map_err(|e| CoreError::msg(e.to_string()))??;
    let manifest = PackManifestV2 {
        files: owned,
        overrides: tracked_overrides,
    };
    store::save(&game_dir.join(instances::PACK_FILES), &manifest, false)?;
    crate::blocked::save(game_dir, &plan.blocked_files)?;
    if plan.index.is_empty() {
        // Best effort: without it the mods still work, just without icons/updates.
        let _ = mods::index_known(c, game_dir, &jars).await;
    } else {
        // A CurseForge pack names every file's origin itself.
        let _g = c.state_lock.lock().await;
        mods::index_sources(game_dir, &plan.index)?;
    }
    Ok(manifest)
}

async fn import_mrpack(
    c: &Core,
    token: &str,
    path: &std::path::Path,
    pack: Option<instances::PackRef>,
    icon_url: Option<String>,
) -> Result<Value, CoreError> {
    let p = service::progress_for(c, token);
    p.set_stage("prepare");
    // Paths stay relative until the folder is known.
    let mut plan = read_plan(c, path).await?;
    instances::validate(&plan.name, &plan.mc)?;
    let blocked = std::mem::take(&mut plan.blocked);
    if plan.loader != "vanilla" && plan.loader_version.is_empty() {
        plan.loader_version = crate::game::loader::latest(c, &plan.loader, &plan.mc).await?;
    }
    let dir = {
        let _g = c.state_lock.lock().await;
        let s: InstanceStore = store::load(&c.path(INSTANCES))?;
        let dir = free_dir(c, &s, &plan.name, None);
        std::fs::create_dir_all(c.instances_root().join(&dir))?;
        dir
    };
    let game_dir = c.instances_root().join(&dir);
    let empty_prev = std::collections::BTreeMap::new();
    if let Err(e) = fill_from_pack(c, path, &mut plan, &game_dir, &empty_prev, &p).await {
        p.set_stage("error");
        let gd = game_dir.clone();
        let _ = tokio::task::spawn_blocking(move || std::fs::remove_dir_all(&gd)).await;
        return Err(e);
    }
    let _g = c.state_lock.lock().await;
    let mut s: InstanceStore = store::load(&c.path(INSTANCES))?;
    let inst = Instance {
        id: uuid::Uuid::new_v4().to_string(),
        dir,
        path: String::new(),
        name: plan.name,
        version: plan.mc,
        loader: plan.loader,
        loader_version: plan.loader_version,
        created_at: unix_now(),
        last_played: 0,
        playtime_secs: 0,
        settings: Default::default(),
        pack,
        group: String::new(),
        icon_url: icon_url.unwrap_or_default(),
    };
    s.instances.push(inst.clone());
    store::save(&c.path(INSTANCES), &s, false)?;
    p.set_stage("done");
    let mut out = serde_json::to_value(inst)?;
    out["blocked"] = json!(blocked);
    out["blocked_files"] = json!(crate::blocked::pending(&game_dir).unwrap_or_default());
    Ok(out)
}

async fn update_pack(
    c: &Core,
    id: &str,
    version: Option<&str>,
    p: &std::sync::Arc<crate::game::download::Progress>,
) -> Result<Value, CoreError> {
    let i = instance_by_id(c, id)?;
    idle(c, &i)?;
    let pack = i
        .pack
        .clone()
        .ok_or_else(|| CoreError::msg("Эта сборка установлена не из каталога"))?;
    let vs = catalog::project_versions(c, &pack.project_id).await?;
    let v = match version {
        Some(id) => vs.iter().find(|v| v.id == id),
        None => latest_pack(&i, &vs),
    }
    .ok_or_else(|| CoreError::msg("У сборки нет подходящей версии"))?;
    let path = fetch_pack(c, v).await?;
    let res = apply_pack(c, &i, &path, pack_ref(v), p).await;
    let _ = std::fs::remove_file(&path);
    res
}

async fn apply_pack(
    c: &Core,
    i: &Instance,
    path: &std::path::Path,
    pack: instances::PackRef,
    p: &std::sync::Arc<crate::game::download::Progress>,
) -> Result<Value, CoreError> {
    let _rel = c.relocate_lock.read().await;
    let lock = c.instance_lock(&i.id);
    let _op = lock.lock().await;

    let mut plan = read_plan(c, path).await?;
    instances::validate(&i.name, &plan.mc)?;
    let blocked = std::mem::take(&mut plan.blocked);
    if plan.loader != "vanilla" && plan.loader_version.is_empty() {
        plan.loader_version = crate::game::loader::latest(c, &plan.loader, &plan.mc).await?;
    }
    let game_dir = i.game_dir(&c.instances_root());
    let old_manifest = load_pack_manifest(&game_dir);

    // Transactional update: download all new pack files into a staging directory FIRST so a
    // network error or hash failure never leaves the user's instance missing its old mods.
    let stage_dir = game_dir.join(format!(".pack-stage-{}", uuid::Uuid::new_v4()));
    let new_files: std::collections::HashSet<String> = plan
        .tasks
        .iter()
        .map(|t| t.path.to_string_lossy().replace('\\', "/"))
        .chain(plan.blocked_files.iter().map(|b| b.rel.clone()))
        .collect();

    // Pre-download tasks that aren't already valid in `game_dir` into `stage_dir`.
    let mut staged_tasks = Vec::new();
    let mut commit_moves = Vec::new();
    let mut jars = Vec::new();
    for t in std::mem::take(&mut plan.tasks) {
        let rel = t.path.clone();
        let target = game_dir.join(&rel);
        if game_dir
            .join(format!("{}.disabled", rel.display()))
            .exists()
        {
            continue;
        }
        if let Some(name) = rel.file_name().map(|n| n.to_string_lossy().into_owned()) {
            if rel.parent() == Some(std::path::Path::new("mods")) && mods::check_name(&name).is_ok()
            {
                jars.push((name, t.sha1.clone()));
            }
        }
        if crate::game::download::is_valid(&target, &t.sha1, t.size) {
            continue;
        }
        let staged = stage_dir.join(&rel);
        commit_moves.push((staged.clone(), target));
        staged_tasks.push(crate::game::download::Task { path: staged, ..t });
    }
    p.set_stage("files");
    if let Err(e) = crate::game::download::fetch_all(
        c.http_stream(),
        staged_tasks,
        std::sync::Arc::clone(p),
        &crate::mirror::Rule::Never,
    )
    .await
    {
        let _ = std::fs::remove_dir_all(&stage_dir);
        return Err(e);
    }

    // All new files downloaded and SHA-1 verified! Now commit them and remove dropped files.
    for (staged, target) in commit_moves {
        if let Some(par) = target.parent() {
            std::fs::create_dir_all(par)?;
        }
        if let Err(e) = crate::fs_safe::replace_atomic(&staged, &target) {
            let _ = std::fs::remove_dir_all(&stage_dir);
            return Err(e.into());
        }
    }
    let _ = std::fs::remove_dir_all(&stage_dir);

    for f in old_manifest
        .files
        .iter()
        .filter(|f| !new_files.contains(*f))
    {
        if let Some(rel) = mrpack::safe_rel(f) {
            let at = game_dir.join(rel);
            let _ = std::fs::remove_file(&at);
            let _ = std::fs::remove_file(format!("{}.disabled", at.display()));
        }
    }

    p.set_stage("overrides");
    let ap = path.to_path_buf();
    let gd = game_dir.clone();
    let ovs = plan.overrides.clone();
    let prev_ov = old_manifest.overrides.clone();
    let tracked_overrides = tokio::task::spawn_blocking(
        move || -> Result<std::collections::BTreeMap<String, String>, CoreError> {
            let file = std::fs::File::open(&ap)?;
            let mut z = zip::ZipArchive::new(file)
                .map_err(|_| CoreError::BadArgs("Это не сборка Modrinth или CurseForge".into()))?;
            let (_, tracked) = mrpack::extract_overrides_tracked(&mut z, &gd, &ovs, &prev_ov)?;
            Ok(tracked)
        },
    )
    .await
    .map_err(|e| CoreError::msg(e.to_string()))??;

    // Remove overrides that disappeared in the new pack ONLY if the user did not modify them.
    for (rel_key, orig_sha) in &old_manifest.overrides {
        if tracked_overrides.contains_key(rel_key) {
            continue;
        }
        if let Some(rel) = mrpack::safe_rel(rel_key) {
            let at = game_dir.join(rel);
            if at.is_file()
                && crate::game::download::sha1_file(&at)
                    .is_ok_and(|cur| cur.eq_ignore_ascii_case(orig_sha))
            {
                let _ = std::fs::remove_file(&at);
            }
        }
    }

    let manifest = PackManifestV2 {
        files: new_files.into_iter().collect(),
        overrides: tracked_overrides,
    };
    store::save(&game_dir.join(instances::PACK_FILES), &manifest, false)?;
    crate::blocked::save(&game_dir, &plan.blocked_files)?;
    if plan.index.is_empty() {
        let _ = mods::index_known(c, &game_dir, &jars).await;
    } else {
        let _g = c.state_lock.lock().await;
        mods::index_sources(&game_dir, &plan.index)?;
    }
    // Prune stale entries from content sidecars (`lane-mods.json`, etc.) for removed pack files.
    {
        let _g = c.state_lock.lock().await;
        for kind in [
            modrinth::Kind::Mod,
            modrinth::Kind::ResourcePack,
            modrinth::Kind::Shader,
        ] {
            if let Ok(mut idx) = mods::load_index(&game_dir, kind) {
                if mods::reconcile_index(&game_dir, kind, &mut idx) {
                    let _ = store::save(
                        &game_dir.join(format!("lane-{}.json", kind.folder())),
                        &idx,
                        false,
                    );
                }
            }
        }
    }

    let _g = c.state_lock.lock().await;
    let mut s: InstanceStore = store::load(&c.path(INSTANCES))?;
    let it = s
        .instances
        .iter_mut()
        .find(|x| x.id == i.id)
        .ok_or_else(|| CoreError::BadArgs(format!("no such instance: {}", i.id)))?;
    it.version = plan.mc;
    it.loader = plan.loader;
    it.loader_version = plan.loader_version;
    it.pack = Some(pack);
    let mut out = serde_json::to_value(&*it)?;
    out["blocked"] = json!(blocked);
    out["blocked_files"] = json!(crate::blocked::pending(&game_dir).unwrap_or_default());
    store::save(&c.path(INSTANCES), &s, false)?;
    p.set_stage("done");
    Ok(out)
}

pub(super) fn register_packs(r: &mut ActionRegistry) {
    // Installs a modpack from Modrinth as a new instance. `token` is a fresh
    // uuid from the UI; progress is polled with `game.progress { instance: token }`.
    r.register(
        "modpacks.install",
        P::InstancesManage,
        false,
        |c, a| async move {
            #[derive(Deserialize)]
            struct A {
                project: String,
                token: String,
                #[serde(default)]
                version: Option<String>,
                #[serde(default)]
                loaders: Vec<String>,
            }
            let a: A = args(a)?;
            uuid::Uuid::parse_str(&a.token).map_err(|_| CoreError::BadArgs("bad token".into()))?;
            service::progress_for(&c, &a.token).set_stage("prepare");
            install_modpack(&c, &a.project, a.version.as_deref(), &a.loaders, &a.token).await
        },
    );
    // Creates an instance from a pack staged by the app (`stage_mrpack`).
    // Progress is polled with `game.progress { instance: <token> }`.
    r.register(
        "instances.import_mrpack",
        P::InstancesManage,
        false,
        |c, a| async move {
            #[derive(Deserialize)]
            struct A {
                token: String,
            }
            let A { token } = args(a)?;
            let path = mrpack::staged(&c.data_dir, &token)?;
            let res = import_mrpack(&c, &token, &path, None, None).await;
            mrpack::release(&c.data_dir, &token);
            res
        },
    );
    // Is there a newer version of the pack this instance came from?
    r.register("modpacks.check", P::InstancesRead, false, |c, a| async move {
        let InstanceArg { instance } = args(a)?;
        let i = instance_by_id(&c, &instance)?;
        let Some(pack) = i.pack.clone() else {
            return Ok(json!({ "pack": null }));
        };
        let vs = catalog::project_versions(&c, &pack.project_id).await?;
        let latest = latest_pack(&i, &vs);
        let at = |id: &str| vs.iter().position(|v| v.id == id).unwrap_or(usize::MAX);
        let row = |v: &modrinth::Version| json!({ "id": v.id, "version_number": v.version_number, "version_type": v.version_type,
            "game_versions": v.game_versions, "loaders": v.loaders, "date_published": v.date_published });
        Ok(json!({
            "pack": pack,
            "update": latest.is_some_and(|v| at(&v.id) < at(&pack.version_id)),
            "latest": latest.map(row),
            "versions": pack_versions(&i, &vs).into_iter().take(60).map(row).collect::<Vec<_>>(),
        }))
    });
    // Moves the instance to another pack version; files the user added stay.
    // Progress is polled with `game.progress { instance: <token> }`.
    r.register(
        "modpacks.update",
        P::InstancesManage,
        false,
        |c, a| async move {
            #[derive(Deserialize)]
            struct A {
                instance: String,
                token: String,
                #[serde(default)]
                version: Option<String>,
            }
            let a: A = args(a)?;
            uuid::Uuid::parse_str(&a.token).map_err(|_| CoreError::BadArgs("bad token".into()))?;
            let p = service::progress_for(&c, &a.token);
            p.set_stage("prepare");
            let res = update_pack(&c, &a.instance, a.version.as_deref(), &p).await;
            if res.is_err() {
                p.set_stage("error");
            }
            res
        },
    );
    r.register(
        "instances.export_candidates",
        P::InstancesRead,
        false,
        |c, a| async move {
            let InstanceArg { instance } = args(a)?;
            let i = instance_by_id(&c, &instance)?;
            let version = i
                .pack
                .as_ref()
                .map(|p| p.version_number.clone())
                .filter(|v| !v.is_empty());
            let gd = i.game_dir(&c.instances_root());
            let candidates = tokio::task::spawn_blocking(move || crate::export::candidates(&gd))
                .await
                .map_err(|e| CoreError::msg(e.to_string()))?;
            Ok(json!({
                "name": i.name,
                "version": version.unwrap_or_else(|| "1.0.0".into()),
                "candidates": candidates,
            }))
        },
    );
    r.register(
        "instances.export",
        P::InstancesManage,
        false,
        |c, a| async move {
            #[derive(Deserialize)]
            struct A {
                instance: String,
                paths: Vec<String>,
                name: String,
                #[serde(default)]
                version: String,
            }
            let a: A = args(a)?;
            if a.paths.len() > 256 {
                return Err(CoreError::BadArgs("paths: слишком много".into()));
            }
            let i = instance_by_id(&c, &a.instance)?;
            idle(&c, &i)?;
            Ok(serde_json::to_value(
                crate::export::export(&c, &i, &a.paths, &a.name, &a.version).await?,
            )?)
        },
    );
    r.register(
        "exports.folder",
        P::InstancesRead,
        false,
        |c, _| async move {
            let dir = c.data_dir.join("exports");
            std::fs::create_dir_all(&dir)?;
            Ok(json!({ "path": dir }))
        },
    );
}

/// Foreign launcher import and blocked CurseForge file recovery.
pub(super) fn register_foreign(r: &mut ActionRegistry) {
    // Pack files the user has to download from curseforge.com by hand.
    r.register(
        "modpacks.blocked",
        P::InstancesRead,
        false,
        |c, a| async move {
            let InstanceArg { instance } = args(a)?;
            let i = instance_by_id(&c, &instance)?;
            Ok(json!(crate::blocked::pending(
                &i.game_dir(&c.instances_root())
            )?))
        },
    );
    // Picks the hand-downloaded files up from Downloads (or `folder`).
    // Internal: reads folders outside the launcher.
    r.register(
        "modpacks.resolve_blocked",
        P::Internal,
        false,
        |c, a| async move {
            #[derive(Deserialize)]
            struct A {
                instance: String,
                #[serde(default)]
                folder: Option<String>,
            }
            let A { instance, folder } = args(a)?;
            let i = instance_by_id(&c, &instance)?;
            let gd = i.game_dir(&c.instances_root());
            let extra: Vec<std::path::PathBuf> =
                folder.into_iter().map(std::path::PathBuf::from).collect();
            let (added, left) =
                tokio::task::spawn_blocking(move || crate::blocked::resolve(&gd, &extra))
                    .await
                    .map_err(|e| CoreError::msg(e.to_string()))??;
            Ok(json!({ "added": added, "left": left }))
        },
    );
    r.register("foreign.scan", P::Internal, false, |_c, a| async move {
        #[derive(Deserialize)]
        struct A {
            #[serde(default)]
            path: Option<String>,
        }
        let A { path } = args(if a.is_null() { json!({}) } else { a })?;
        let found = tokio::task::spawn_blocking(move || match path {
            Some(p) => crate::foreign::scan_folder(std::path::Path::new(&p)),
            None => crate::foreign::scan(),
        })
        .await
        .map_err(|e| CoreError::msg(e.to_string()))?;
        Ok(serde_json::to_value(found)?)
    });
    // Progress is polled with `game.progress { instance: <token> }`.
    r.register("foreign.import", P::Internal, false, |c, a| async move {
        #[derive(Deserialize)]
        struct A {
            path: String,
            token: String,
            #[serde(default)]
            name: Option<String>,
            #[serde(default)]
            version: Option<String>,
            /// Use the folder in place instead of copying it (no duplicate on disk).
            #[serde(default)]
            link: bool,
        }
        let a: A = args(a)?;
        uuid::Uuid::parse_str(&a.token).map_err(|_| CoreError::BadArgs("bad token".into()))?;
        let p = service::progress_for(&c, &a.token);
        p.set_stage("prepare");
        let src = std::path::PathBuf::from(&a.path);
        let f = tokio::task::spawn_blocking(move || crate::foreign::inspect(&src))
            .await
            .map_err(|e| CoreError::msg(e.to_string()))?
            .ok_or_else(|| CoreError::BadArgs("В этой папке нет сборки".into()))?;
        let name = a
            .name
            .map(|n| n.trim().to_owned())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| f.name.clone());
        let mc = if f.mc.is_empty() {
            a.version.unwrap_or_default()
        } else {
            f.mc.clone()
        };
        if mc.trim().is_empty() {
            return Err(CoreError::BadArgs("Выберите версию Minecraft".into()));
        }
        instances::validate(&name, &mc)?;
        let loader = f.loader.clone();
        let loader_version = match loader.as_str() {
            "vanilla" => String::new(),
            _ if !f.loader_version.is_empty() => f.loader_version.clone(),
            _ => crate::game::loader::latest(&c, &loader, &mc).await?,
        };
        if a.link {
            let gd = std::path::PathBuf::from(&f.game_dir);
            let _g = c.state_lock.lock().await;
            let mut s: InstanceStore = store::load(&c.path(INSTANCES))?;
            linked_free(&c, &s, &gd)?;
            let inst = Instance {
                id: uuid::Uuid::new_v4().to_string(),
                dir: String::new(),
                path: gd.to_string_lossy().into_owned(),
                name,
                version: mc,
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
            s.instances.push(inst.clone());
            store::save(&c.path(INSTANCES), &s, false)?;
            p.set_stage("done");
            return Ok(serde_json::to_value(inst)?);
        }
        let dir = {
            let _g = c.state_lock.lock().await;
            let s: InstanceStore = store::load(&c.path(INSTANCES))?;
            let dir = free_dir(&c, &s, &name, None);
            std::fs::create_dir_all(c.instances_root().join(&dir))?;
            dir
        };
        let game_dir = c.instances_root().join(&dir);
        p.set_stage("copy");
        let (from, to, pp) = (
            std::path::PathBuf::from(&f.game_dir),
            game_dir.clone(),
            p.clone(),
        );
        let res =
            tokio::task::spawn_blocking(move || crate::foreign::copy_content(&from, &to, &pp))
                .await
                .map_err(|e| CoreError::msg(e.to_string()))?;
        if let Err(e) = res {
            p.set_stage("error");
            let gd = game_dir.clone();
            let _ = tokio::task::spawn_blocking(move || std::fs::remove_dir_all(&gd)).await;
            return Err(CoreError::msg(format!("Не удалось скопировать файлы: {e}")));
        }
        let _g = c.state_lock.lock().await;
        let mut s: InstanceStore = store::load(&c.path(INSTANCES))?;
        let inst = Instance {
            id: uuid::Uuid::new_v4().to_string(),
            dir,
            path: String::new(),
            name,
            version: mc,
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
        s.instances.push(inst.clone());
        store::save(&c.path(INSTANCES), &s, false)?;
        p.set_stage("done");
        Ok(serde_json::to_value(inst)?)
    });
}
