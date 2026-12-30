//! Java detection/install, loader versions, game launch/install/stop and perf analyzer.

use serde::Deserialize;
use serde_json::json;

use super::{args, instance_by_id, InstanceArg};
use crate::{actions::ActionRegistry, game::service, instances, CoreError, Permission as P};

#[derive(Deserialize)]
struct InstallArg {
    instance: String,
    #[serde(default)]
    verify: bool,
}

pub(super) fn register(r: &mut ActionRegistry) {
    // ---------- Java & memory ----------
    r.register("system.memory", P::Public, false, |_c, _| async move {
        let total = crate::game::launch::total_ram_mb();
        Ok(json!({
            "total_mb": total,
            "recommended_mb": crate::game::launch::default_memory_mb(total),
        }))
    });
    r.register("java.list", P::Internal, false, |c, a| async move {
        #[derive(Deserialize, Default)]
        #[serde(default)]
        struct A {
            version: Option<String>,
        }
        let A { version } = args(a)?;
        let core = c.clone();
        let installs = tokio::task::spawn_blocking(move || crate::game::javas::list(&core))
            .await
            .map_err(|e| CoreError::msg(e.to_string()))?;
        Ok(json!({
            "installs": installs,
            "required": version.as_deref().map(crate::game::javas::required_major),
        }))
    });
    r.register("java.test", P::Internal, false, |c, a| async move {
        #[derive(Deserialize)]
        struct A {
            path: String,
        }
        let A { path } = args(a)?;
        let root = c.data_dir.join("java");
        let found = tokio::task::spawn_blocking(move || {
            let p = std::path::PathBuf::from(path.trim());
            let exe = if cfg!(windows) { "javaw.exe" } else { "java" };
            [
                p.clone(),
                p.join("bin").join(exe),
                p.join(exe),
                p.join("Contents/Home/bin").join(exe),
                p.join("jre.bundle/Contents/Home/bin").join(exe),
            ]
            .into_iter()
            .find_map(|e| crate::game::javas::probe(&e, &root))
        })
        .await
        .map_err(|e| CoreError::msg(e.to_string()))?;
        found
            .map(|j| serde_json::to_value(j).map_err(CoreError::from))
            .unwrap_or_else(|| Err(CoreError::BadArgs("Здесь нет рабочей Java".into())))
    });
    r.register("java.install", P::Internal, false, |c, a| async move {
        #[derive(Deserialize)]
        struct A {
            major: u32,
        }
        let A { major } = args(a)?;
        if !(8..=99).contains(&major) {
            return Err(CoreError::BadArgs("major: 8-99".into()));
        }
        let jv = crate::game::version::JavaVersion {
            component: crate::game::javas::component_for_major(major).into(),
            major_version: major,
        };
        let progress = service::progress_for(&c, &format!("java:{major}"));
        let exe = crate::game::java::ensure(&c, Some(&jv), progress).await?;
        let root = c.data_dir.join("java");
        let j = tokio::task::spawn_blocking(move || crate::game::javas::probe(&exe, &root))
            .await
            .map_err(|e| CoreError::msg(e.to_string()))?
            .ok_or_else(|| CoreError::msg("Java установлена, но не запускается"))?;
        Ok(serde_json::to_value(j)?)
    });
    r.register("loaders.versions", P::Public, false, |c, a| async move {
        #[derive(Deserialize)]
        struct A {
            loader: String,
            game: String,
        }
        let A { loader, game } = args(a)?;
        if loader == "vanilla" || !instances::LOADERS.contains(&loader.as_str()) {
            return Err(CoreError::BadArgs(format!("unknown loader: {loader}")));
        }
        if game.is_empty()
            || game.len() > 32
            || !game
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || "._-".contains(ch))
        {
            return Err(CoreError::BadArgs("bad game version".into()));
        }
        Ok(json!(
            crate::game::loader::versions(&c, &loader, &game).await?
        ))
    });
    // `game.install` resolves when done; the UI polls `game.progress` meanwhile.
    r.register("game.install", P::GameLaunch, false, |c, a| async move {
        let InstallArg { instance, verify } = args(a)?;
        service::install_instance(&c, &instance, verify).await
    });
    r.register(
        "game.progress",
        P::InstancesRead,
        false,
        |c, a| async move {
            let InstanceArg { instance } = args(a)?;
            Ok(service::progress(&c, &instance))
        },
    );
    r.register("game.launch", P::GameLaunch, true, |c, a| async move {
        #[derive(Deserialize)]
        struct A {
            instance: String,
            #[serde(default)]
            world: Option<String>,
            #[serde(default, rename = "continue")]
            last: bool,
            #[serde(default)]
            server: Option<String>,
        }
        let A {
            instance,
            world,
            last,
            server,
        } = args(a)?;
        service::launch_instance(&c, &instance, world, last, server).await
    });
    r.register(
        "game.running",
        P::InstancesRead,
        false,
        |c, _a| async move { Ok(service::running(&c).await) },
    );
    r.register("game.stop", P::GameLaunch, true, |c, a| async move {
        let InstanceArg { instance } = args(a)?;
        Ok(service::stop(&c, &instance).await)
    });
    r.register("game.cancel", P::GameLaunch, false, |c, a| async move {
        #[derive(Deserialize)]
        struct A {
            #[serde(alias = "key")]
            instance: String,
        }
        let A { instance } = args(a)?;
        Ok(json!({ "instance": instance, "cancelled": service::cancel_progress(&c, &instance) }))
    });
    // «Ускорение сборки»: memory, Java flags and performance mods.
    r.register("perf.analyze", P::Internal, false, |c, a| async move {
        let InstanceArg { instance } = args(a)?;
        let i = instance_by_id(&c, &instance)?;
        crate::perf::analyze(&c, &i).await
    });
    r.register("perf.apply", P::Internal, false, |c, a| async move {
        #[derive(Deserialize)]
        struct A {
            instance: String,
            #[serde(default)]
            memory: bool,
            #[serde(default)]
            flags: bool,
            #[serde(default)]
            mods: Vec<String>,
        }
        let A {
            instance,
            memory,
            flags,
            mods,
        } = args(a)?;
        crate::perf::apply(&c, &instance, memory, flags, &mods).await
    });
}
