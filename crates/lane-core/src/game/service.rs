//! The game actions' logic: install an instance's version (with Java) and
//! launch it with the selected account.

use std::sync::Arc;

use serde_json::{json, Value};

use super::{
    download::Progress,
    install::{self, Layout},
    java,
    launch::{self, LaunchAuth, LaunchOptions},
    loader,
    version::Env,
};
use crate::{
    accounts::{AccountKind, AccountStore},
    instances::{Instance, InstanceStore},
    store, unix_now, Core, CoreError,
};

pub(crate) const ACCOUNTS: &str = "accounts.json";
pub(crate) const INSTANCES: &str = "instances.json";

/// Records the launch time («Играли 2 ч назад», order of «Продолжить»).
async fn mark_played(core: &Core, id: &str) -> Result<(), CoreError> {
    let _g = core.state_lock.lock().await;
    let mut s: InstanceStore = store::load(&core.path(INSTANCES))?;
    if let Some(i) = s.instances.iter_mut().find(|i| i.id == id) {
        i.last_played = crate::unix_now();
        store::save(&core.path(INSTANCES), &s, false)?;
    }
    Ok(())
}

/// Adds ended game sessions to each instance's playtime. Also called by the
/// supervisor thread (`game::running::supervise`) off the async world.
pub(crate) async fn record_playtime(core: &Core) -> Result<(), CoreError> {
    let done = core.game_running.take_finished();
    if done.is_empty() {
        return Ok(());
    }
    let _g = core.state_lock.lock().await;
    let mut s: InstanceStore = store::load(&core.path(INSTANCES))?;
    for (id, secs) in done {
        if let Some(i) = s.instances.iter_mut().find(|i| i.id == id) {
            i.playtime_secs += secs;
        }
    }
    store::save(&core.path(INSTANCES), &s, false)
}

/// Synchronously flushes finished AND active session playtime (called during app exit).
pub fn flush_playtime_sync(core: &Core) {
    let done = core.game_running.drain_all_playtime();
    if done.is_empty() {
        return;
    }
    let path = core.path(INSTANCES);
    if let Ok(mut s) = store::load::<InstanceStore>(&path) {
        for (id, secs) in done {
            if let Some(i) = s.instances.iter_mut().find(|i| i.id == id) {
                i.playtime_secs += secs;
            }
        }
        let _ = store::save(&path, &s, false);
    }
}

fn find_instance(core: &Core, id: &str) -> Result<Instance, CoreError> {
    let s: InstanceStore = store::load(&core.path(INSTANCES))?;
    s.instances
        .into_iter()
        .find(|i| i.id == id)
        .ok_or_else(|| CoreError::BadArgs(format!("no such instance: {id}")))
}

pub(crate) fn progress_for(core: &Core, instance: &str) -> Arc<Progress> {
    let mut map = core.game_progress.lock().unwrap_or_else(|e| e.into_inner());
    let p = Arc::new(Progress::default());
    map.insert(instance.to_owned(), Arc::clone(&p));
    // Every key the UI can poll also pushes its changes onto the event bus.
    p.attach(Arc::clone(&core.events), instance.to_owned());
    p
}

/// Signals cooperative cancellation on an active progress tracker (`game.cancel`).
pub fn cancel_progress(core: &Core, key: &str) -> bool {
    let map = core.game_progress.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(p) = map.get(key) {
        p.cancel();
        true
    } else {
        false
    }
}

/// Current install progress of an instance (`null` if none ran).
pub fn progress(core: &Core, instance: &str) -> Value {
    let map = core.game_progress.lock().unwrap_or_else(|e| e.into_inner());
    map.get(instance)
        .map(|p| p.snapshot())
        .unwrap_or(Value::Null)
}

/// Checks if a custom or already-installed Java runtime is ready locally (zero network).
fn resolve_java_local(
    core: &Core,
    inst: &Instance,
    v: &super::version::VersionJson,
) -> Option<std::path::PathBuf> {
    let global = core.settings().ok()?;
    let merged = inst.settings.over(&global.game);
    if let Some(p) = merged
        .java_path
        .as_deref()
        .map(str::trim)
        .filter(|p| !p.is_empty())
    {
        let pb = std::path::PathBuf::from(p);
        return pb.is_file().then_some(pb);
    }
    let major = java::component_for(v.java_version.as_ref()).1;
    if let Some(p) = global
        .javas
        .get(&major.to_string())
        .map(std::path::PathBuf::from)
    {
        if p.is_file() {
            return Some(p);
        }
    }
    java::installed(core, v.java_version.as_ref())
}

/// Unified Java resolver used across `install_instance`, `forge::post_install`, and `start`.
/// Respects per-instance `java_path`, global `game.java_path`, per-major `javas`, and falls back
/// to Mojang / Temurin managed runtimes.
async fn resolve_java(
    core: &Core,
    inst: &Instance,
    v: &super::version::VersionJson,
    progress: Arc<Progress>,
    verify: bool,
) -> Result<std::path::PathBuf, CoreError> {
    let global = core.settings()?;
    let merged = inst.settings.over(&global.game);
    if let Some(p) = merged
        .java_path
        .as_deref()
        .map(str::trim)
        .filter(|p| !p.is_empty())
    {
        let pb = std::path::PathBuf::from(p);
        if pb.is_file() {
            return Ok(pb);
        }
        return Err(CoreError::msg(format!("Java not found: {p}")));
    }
    let major = java::component_for(v.java_version.as_ref()).1;
    if let Some(p) = global
        .javas
        .get(&major.to_string())
        .map(std::path::PathBuf::from)
    {
        if p.is_file() {
            return Ok(p);
        }
    }
    java::ensure_checked(core, v.java_version.as_ref(), progress, verify).await
}

/// Already installed (marker + local version JSON + Java)? Checked without
/// network or hashing, so pressing «Играть» again is instant.
fn ready(core: &Core, layout: &Layout, inst: &Instance) -> Option<(String, std::path::PathBuf)> {
    if !layout.installed_marker(&inst.version_id()).exists() {
        return None;
    }
    let v = loader::resolve_local(layout, inst)?;
    let exe = resolve_java_local(core, inst, &v)?;
    Some((v.id, exe))
}

/// Installs the game files and the matching Java runtime. With `verify`
/// every file is re-hashed (the «Проверить файлы» menu item); otherwise an
/// installed version returns at once.
pub async fn install_instance(
    core: &Core,
    instance: &str,
    verify: bool,
) -> Result<Value, CoreError> {
    let inst = find_instance(core, instance)?;
    let layout = Layout::new(core);
    let p = progress_for(core, instance);
    if !verify {
        if let Some((id, exe)) = ready(core, &layout, &inst) {
            p.set_stage("done");
            return Ok(
                json!({ "instance": instance, "version": id, "java": exe, "skipped": true }),
            );
        }
    }
    let marker = layout.installed_marker(&inst.version_id());
    let _ = std::fs::remove_file(&marker);

    p.set_stage("game");
    let v = loader::resolve(core, &layout, &inst).await?;
    let v = install::install(core, v, Arc::clone(&p)).await?;

    p.set_stage("java");
    let exe = resolve_java(core, &inst, &v, Arc::clone(&p), verify).await?;

    if matches!(inst.loader.as_str(), "forge" | "neoforge") {
        p.set_stage("loader");
        super::forge::post_install(core, &layout, &inst, &v, Arc::clone(&p), Some(exe.clone()))
            .await?;
    }

    // Write `.installed` ONLY once game files, Java, and loader processors all succeed.
    super::download::write_atomic(&marker, env!("LANE_VERSION").as_bytes())?;
    p.set_stage("done");
    Ok(json!({ "instance": instance, "version": v.id, "java": exe }))
}

/// Refreshes an expired Microsoft session for a specific account id, serialised per account
/// so concurrent launches or skin requests never race on rotating refresh tokens.
async fn refresh_account(core: &Core, id: &str) -> Result<crate::accounts::Account, CoreError> {
    let lock = core.account_lock(id);
    let _ag = lock.lock().await;
    let path = core.path(ACCOUNTS);
    let (acc, refresh_token) = {
        let s: AccountStore = crate::accounts::load_store(&path)?;
        let acc = s
            .accounts
            .into_iter()
            .find(|a| a.id == id)
            .ok_or_else(|| CoreError::msg("choose an account first"))?;
        if !matches!(acc.kind, AccountKind::Microsoft) {
            return Ok(acc);
        }
        let sec = acc
            .secrets
            .as_ref()
            .ok_or_else(|| CoreError::msg("sign in to Microsoft again"))?;
        if sec.mc_expires_at > unix_now() + 60 {
            return Ok(acc);
        }
        let rt = sec.refresh_token.clone();
        (acc, rt)
    };
    let fresh = crate::msauth::refresh(core, &refresh_token).await?;
    let _g = core.state_lock.lock().await;
    let mut s: AccountStore = crate::accounts::load_store(&path)?;
    if let Some(slot) = s.accounts.iter_mut().find(|a| a.id == id) {
        slot.name = fresh.name;
        slot.owns_game = fresh.owns_game;
        if !fresh.xuid.is_empty() {
            slot.xuid = fresh.xuid;
        }
        slot.secrets = fresh.secrets;
        let out = slot.clone();
        crate::accounts::save_store(&path, &s)?;
        return Ok(out);
    }
    Ok(crate::accounts::Account {
        name: fresh.name,
        owns_game: fresh.owns_game,
        xuid: fresh.xuid,
        secrets: fresh.secrets,
        ..acc
    })
}

async fn launch_auth(core: &Core) -> Result<LaunchAuth, CoreError> {
    // Snapshot target account ID once so switching accounts mid-refresh never mixes A and B.
    let (target_id, offline_ok) = {
        let s: AccountStore = crate::accounts::load_store(&core.path(ACCOUNTS))?;
        let id = s
            .selected
            .clone()
            .ok_or_else(|| CoreError::msg("choose an account first"))?;
        (id, s.offline_available())
    };
    let acc = refresh_account(core, &target_id).await?;
    match &acc.kind {
        AccountKind::Microsoft => {
            let sec = acc
                .secrets
                .as_ref()
                .ok_or_else(|| CoreError::msg("sign in to Microsoft again"))?;
            if !acc.owns_game {
                return Err(CoreError::msg(
                    "this Microsoft account does not own Minecraft: Java Edition",
                ));
            }
            if sec.mc_expires_at <= unix_now() + 60 {
                return Err(CoreError::msg(
                    "session expired, sign in to Microsoft again",
                ));
            }
            Ok(LaunchAuth {
                name: acc.name.clone(),
                uuid: acc.uuid.replace('-', ""),
                access_token: sec.mc_access_token.clone(),
                xuid: acc.xuid.clone(),
                user_type: "msa".into(),
                yggdrasil: None,
            })
        }
        AccountKind::Offline => {
            if !offline_ok {
                return Err(CoreError::msg(
                    "local profiles need a Microsoft account with the game",
                ));
            }
            Ok(LaunchAuth {
                name: acc.name.clone(),
                uuid: acc.uuid.replace('-', ""),
                access_token: "0".into(),
                xuid: String::new(),
                user_type: "legacy".into(),
                yggdrasil: None,
            })
        }
        AccountKind::Provider { provider } => {
            if crate::providers::active(core, provider).is_none() {
                return Err(CoreError::msg(format!(
                    "the {provider} addon is off or can no longer provide accounts"
                )));
            }
            let access_token = crate::ygg::session(core, &crate::ygg::Http, provider, &acc).await?;
            Ok(LaunchAuth {
                name: acc.name.clone(),
                uuid: acc.uuid.replace('-', ""),
                access_token,
                xuid: String::new(),
                user_type: "mojang".into(),
                yggdrasil: crate::providers::yggdrasil(core, provider),
            })
        }
    }
}

/// Makes sure everything is installed, then starts the game.
/// `world` opens that world right away; `last` opens the one played most recently.
pub async fn launch_instance(
    core: &Core,
    instance: &str,
    world: Option<String>,
    last: bool,
    server: Option<String>,
) -> Result<Value, CoreError> {
    let server = server
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    if let Some(s) = &server {
        if !crate::servers::valid_address(s) {
            return Err(CoreError::msg("Неверный адрес сервера"));
        }
        if world.is_some() {
            return Err(CoreError::msg("Выберите что-то одно: мир или сервер"));
        }
    }
    let last = last && server.is_none();
    let auth = launch_auth(core).await?;
    let inst = find_instance(core, instance)?;
    let gd = inst.game_dir(&core.instances_root());
    let world = match world {
        Some(w) => {
            let ok = !w.trim().is_empty()
                && w.len() <= 128
                && !w.starts_with('.')
                && !w.contains(['/', '\\', ':', '\0']);
            if !ok || !gd.join("saves").join(&w).join("level.dat").is_file() {
                return Err(CoreError::msg("Такого мира нет"));
            }
            if !launch::quick_play_supported(&inst.version) {
                return Err(CoreError::msg(
                    "Сразу в мир можно зайти начиная с Minecraft 1.20",
                ));
            }
            Some(w)
        }
        None if last && launch::quick_play_supported(&inst.version) => {
            crate::backups::latest_world(&gd)
        }
        None => None,
    };
    if !core.game_running.begin(instance) {
        return Ok(json!({ "instance": instance, "already_running": true }));
    }
    let res = start(core, &inst, auth, world, server).await;
    if res.is_err() {
        core.game_running.cancel(instance);
    }
    res
}

async fn start(
    core: &Core,
    inst: &Instance,
    auth: LaunchAuth,
    world: Option<String>,
    server: Option<String>,
) -> Result<Value, CoreError> {
    let layout = Layout::new(core);
    // Full verification is `game.install`; a launch only installs when needed.
    if !layout.installed_marker(&inst.version_id()).exists() {
        install_instance(core, &inst.id, false).await?;
    }
    // Prefer local version JSON when installed so normal launches require zero network round-trips.
    let v = match loader::resolve_local(&layout, inst) {
        Some(local) => local,
        None => loader::resolve(core, &layout, inst).await?,
    };
    let global = core.settings()?;
    let merged = inst.settings.over(&global.game);
    let set = &merged;
    let java = resolve_java(core, inst, &v, Arc::new(Progress::default()), false).await?;
    let game_dir = inst.game_dir(&core.instances_root());
    // Pre-1.6 versions (`map_to_resources`) expect sounds/resources copied inside `<game_dir>/resources`.
    {
        let (l2, v2, gd2) = (layout.clone(), v.clone(), game_dir.clone());
        tokio::task::spawn_blocking(move || install::ensure_resources_mapped(&l2, &v2, &gd2))
            .await
            .map_err(|e| CoreError::msg(e.to_string()))??;
    }
    let mut opts = LaunchOptions {
        java: java.clone(),
        game_dir,
        memory_mb: set
            .memory_mb
            .unwrap_or_else(|| launch::default_memory_mb(launch::total_ram_mb())),
        extra_jvm_args: set
            .jvm_args
            .as_deref()
            .map(launch::split_args)
            .unwrap_or_default(),
        client_id: crate::msauth::client_id().unwrap_or_default(),
        resolution: set.resolution(),
    };
    if let Some(root) = auth.yggdrasil.as_deref() {
        let jar = crate::agent::ensure(core).await?;
        opts.extra_jvm_args
            .splice(0..0, crate::agent::args(&jar, root));
    }
    let mut env = Env::current();
    if opts.resolution.is_some() {
        env.features.insert("has_custom_resolution".into(), true);
    }
    let mut args = launch::build_args(&v, &env, &layout, &auth, &opts);
    if set.fullscreen == Some(true) {
        args.push("--fullscreen".into());
    }
    if let Some(w) = &world {
        args.push("--quickPlaySingleplayer".into());
        args.push(w.clone());
    }
    // Straight onto a server: Quick Play on 1.20+, the old --server/--port before that.
    if let Some(s) = &server {
        if launch::quick_play_supported(&inst.version) {
            args.push("--quickPlayMultiplayer".into());
            // Bare IPv6 literals (multiple colons without brackets) must be bracketed for Quick Play.
            let target = if !s.starts_with('[') && s.matches(':').count() > 1 {
                format!("[{s}]")
            } else {
                s.clone()
            };
            args.push(target);
        } else if let Some((host, port)) = crate::servers::split(s) {
            args.push("--server".into());
            args.push(host);
            args.push("--port".into());
            args.push(port.unwrap_or(25565).to_string());
        }
    }
    // Variables like Prism/Modrinth give hooks, plus the user's own.
    let mut vars: std::collections::BTreeMap<String, String> = [
        ("INST_ID", inst.id.clone()),
        ("INST_NAME", inst.name.clone()),
        ("INST_MC_VER", inst.version.clone()),
        ("INST_DIR", opts.game_dir.to_string_lossy().into_owned()),
        ("INST_JAVA", java.to_string_lossy().into_owned()),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_owned(), v))
    .collect();
    vars.extend(set.env.clone().unwrap_or_default());
    let line = |o: &Option<String>| {
        o.as_deref()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(str::to_owned)
    };
    if let Some(pre) = line(&set.hooks.pre_launch) {
        let (dir, vars2) = (opts.game_dir.clone(), vars.clone());
        std::fs::create_dir_all(&dir)?;
        let ok = tokio::task::spawn_blocking(move || {
            launch::shell(&pre).envs(&vars2).current_dir(&dir).status()
        })
        .await
        .map_err(|e| CoreError::msg(e.to_string()))?
        .map_err(|e| CoreError::msg(format!("Команда перед запуском не запустилась: {e}")))?;
        if !ok.success() {
            return Err(CoreError::msg(format!(
                "Команда перед запуском завершилась с кодом {}",
                ok.code().unwrap_or(-1)
            )));
        }
    }
    // A copy of the world about to be played; a failed copy never blocks the game.
    let mut backup_error = None;
    let mut backup = None;
    if set.auto_backup == Some(true) && server.is_none() {
        let target = world
            .clone()
            .or_else(|| crate::backups::latest_world(&opts.game_dir));
        if let Some(w) = target {
            let pr = progress_for(core, &inst.id);
            pr.set_stage("backup");
            let gd = opts.game_dir.clone();
            let keep = set.backup_keep.unwrap_or(5) as usize;
            let now = unix_now();
            match tokio::task::spawn_blocking(move || crate::backups::auto(&gd, &w, now, keep))
                .await
            {
                Ok(Ok(made)) => backup = made,
                Ok(Err(e)) => backup_error = Some(e.to_string()),
                Err(e) => backup_error = Some(e.to_string()),
            }
            pr.set_stage("launch");
        }
    }
    let wrapper = line(&set.hooks.wrapper);
    let child = launch::spawn(&java, &args, &opts.game_dir, wrapper.as_deref(), &vars)?;
    if let Some(post) = line(&set.hooks.post_exit) {
        let mut c = launch::shell(&post);
        c.envs(&vars).current_dir(&opts.game_dir);
        core.game_running.on_exit(&inst.id, c);
    }
    let pid = child.id();
    core.game_running.set_meta(
        &inst.id,
        super::running::SessionMeta {
            world: world.clone(),
            server: server.clone(),
        },
    );
    core.game_running.started(&inst.id, child);
    mark_played(core, &inst.id).await?;
    Ok(json!({
        "instance": inst.id,
        "pid": pid,
        "memory_mb": opts.memory_mb,
        "after_launch": set.after_launch.as_deref().unwrap_or("keep"),
        "world": world,
        "server": server,
        "backup": backup,
        "backup_error": backup_error,
    }))
}

/// Instances whose game is running, and those still being prepared.
pub async fn running(core: &Core) -> Value {
    let (running, starting) = core.game_running.list();
    let exits = core.game_running.exits();
    let _ = record_playtime(core).await;
    json!({ "running": running, "starting": starting, "exits": exits })
}

/// Closes the instance's game.
pub async fn stop(core: &Arc<Core>, instance: &str) -> Value {
    let c2 = Arc::clone(core);
    let id = instance.to_owned();
    let stopped = tokio::task::spawn_blocking(move || c2.game_running.stop(&id))
        .await
        .unwrap_or(false);
    let _ = record_playtime(core).await;
    json!({ "instance": instance, "stopped": stopped })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        accounts::{Account, Secrets},
        signing, unix_now, Trust,
    };
    use serde_json::json;
    use std::{fs, time::Instant};

    fn store_with(acc: Account) -> AccountStore {
        let mut s = AccountStore::default();
        let id = acc.id.clone();
        s.upsert(acc);
        s.selected = Some(id);
        s
    }

    /// A signed provider plugin on disk and enabled, in a fresh data dir.
    fn core_with_provider() -> Arc<Core> {
        let dir = std::env::temp_dir().join(format!("fl-auth-{}", uuid::Uuid::new_v4()));
        let c = Core::new(dir, Instant::now(), false).unwrap();
        let d = c.data_dir.join("addons").join("auth");
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join("index.html"), "<p>x</p>").unwrap();
        let m = json!({"id": "auth", "name": "Auth", "permissions": ["accounts_provide"],
            "account_provider": {"label": "X"}});
        fs::write(d.join("addon.json"), m.to_string()).unwrap();
        let st = json!({"addons": {"auth": {"enabled": true, "granted": ["accounts_provide"]}}});
        fs::write(c.path(crate::addons::STATE), st.to_string()).unwrap();
        let sig = signing::sign(&d, "auth", Trust::Verified, "test", &signing::TEST_SEED).unwrap();
        fs::write(d.join("signature.json"), serde_json::to_vec(&sig).unwrap()).unwrap();
        c
    }

    fn provider_account(expires_in: i64) -> Account {
        Account {
            id: "p1".into(),
            kind: AccountKind::Provider {
                provider: "auth".into(),
            },
            name: "Steve_2".into(),
            uuid: "0f1e2d3c-4b5a-4978-8a69-5a4b3c2d1e0f".into(),
            owns_game: false,
            xuid: String::new(),
            secrets: Some(Secrets {
                refresh_token: String::new(),
                mc_access_token: "tok".into(),
                mc_expires_at: (unix_now() as i64 + expires_in) as _,
            }),
        }
    }

    /// Microsoft is the default, not a precondition: a provider account launches
    /// with no Microsoft account in the store at all.
    #[tokio::test]
    async fn provider_account_launches_without_microsoft() {
        let c = core_with_provider();
        crate::accounts::save_store(&c.path(ACCOUNTS), &store_with(provider_account(3600)))
            .unwrap();
        let a = launch_auth(&c).await.unwrap();
        assert_eq!(a.name, "Steve_2");
        assert_eq!(a.user_type, "mojang");
        assert_eq!(a.access_token, "tok");
        let _ = fs::remove_dir_all(&c.data_dir);
    }

    #[tokio::test]
    async fn expired_provider_session_asks_to_sign_in_again() {
        let c = core_with_provider();
        crate::accounts::save_store(&c.path(ACCOUNTS), &store_with(provider_account(-10))).unwrap();
        let e = launch_auth(&c).await.unwrap_err().to_string();
        assert!(e.contains("sign in through the addon again"), "{e}");
        let _ = fs::remove_dir_all(&c.data_dir);
    }

    /// Local profiles keep their rule: they still need a Microsoft account with the game.
    #[tokio::test]
    async fn local_profile_still_needs_microsoft() {
        let c = core_with_provider();
        let offline = Account {
            id: "o1".into(),
            kind: AccountKind::Offline,
            name: "Local".into(),
            uuid: "11111111-2222-4333-8444-555555555555".into(),
            owns_game: false,
            xuid: String::new(),
            secrets: None,
        };
        crate::accounts::save_store(&c.path(ACCOUNTS), &store_with(offline)).unwrap();
        let e = launch_auth(&c).await.unwrap_err().to_string();
        assert!(e.contains("local profiles need a Microsoft account"), "{e}");
        let _ = fs::remove_dir_all(&c.data_dir);
    }

    /// `progress_for` keys also push onto the event bus, so the UI can watch
    /// instead of polling `game.progress`.
    #[test]
    fn progress_for_subscribes_the_key_to_events() {
        let dir = std::env::temp_dir().join(format!("fl-prog-{}", uuid::Uuid::new_v4()));
        let c = Core::new(dir.clone(), Instant::now(), false).unwrap();
        let mut rx = c.subscribe();
        let p = progress_for(&c, "inst-7");
        p.set_stage("game");
        match rx.blocking_recv().unwrap() {
            crate::events::Event::GameProgress { key, progress } => {
                assert_eq!(key, "inst-7");
                assert_eq!(progress["stage"].as_str(), Some("game"));
            }
            ev => panic!("unexpected event: {ev:?}"),
        }
        let _ = fs::remove_dir_all(&dir);
    }
}
