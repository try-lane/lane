//! Screenshots, logs and custom instance art library actions.

use serde::Deserialize;
use serde_json::json;

use super::{args, instance_by_id, IdArg, InstanceArg};
use crate::{actions::ActionRegistry, CoreError, Permission as P};

#[derive(Deserialize)]
struct ShotArg {
    instance: String,
    file: String,
}

pub(super) fn register(r: &mut ActionRegistry) {
    r.register(
        "instances.screenshots",
        P::InstancesRead,
        false,
        |c, a| async move {
            let InstanceArg { instance } = args(a)?;
            let i = instance_by_id(&c, &instance)?;
            let gd = i.game_dir(&c.instances_root());
            let shots = tokio::task::spawn_blocking(move || crate::media::list_shots(&gd))
                .await
                .map_err(|e| CoreError::msg(e.to_string()))?;
            Ok(json!(shots))
        },
    );
    r.register(
        "screenshots.delete",
        P::InstancesManage,
        false,
        |c, a| async move {
            let ShotArg { instance, file } = args(a)?;
            let i = instance_by_id(&c, &instance)?;
            let p = crate::media::shot_path(&i.game_dir(&c.instances_root()), &file)
                .ok_or_else(|| CoreError::BadArgs(format!("no such screenshot: {file}")))?;
            std::fs::remove_file(p)?;
            Ok(json!({ "instance": instance, "file": file, "deleted": true }))
        },
    );
    r.register(
        "screenshots.folder",
        P::InstancesRead,
        true,
        |c, a| async move {
            let InstanceArg { instance } = args(a)?;
            let i = instance_by_id(&c, &instance)?;
            let d = i.game_dir(&c.instances_root()).join("screenshots");
            std::fs::create_dir_all(&d)?;
            Ok(json!({ "instance": instance, "path": d }))
        },
    );
    r.register(
        "instances.log",
        P::InstancesRead,
        false,
        |c, a| async move {
            #[derive(Deserialize)]
            struct A {
                instance: String,
                #[serde(default)]
                from: Option<u64>,
                #[serde(default)]
                before: Option<u64>,
                /// `output` (default), `prev` (previous launch) or `latest` (game's own log).
                #[serde(default)]
                file: Option<String>,
            }
            let A {
                instance,
                from,
                before,
                file,
            } = args(a)?;
            let i = instance_by_id(&c, &instance)?;
            let name = match file.as_deref().unwrap_or("output") {
                "output" => "launcher-output.log",
                "prev" => "launcher-output.prev.log",
                "latest" => "latest.log",
                other => {
                    return Err(CoreError::BadArgs(format!("unknown log file: {other}")));
                }
            };
            let p = i.game_dir(&c.instances_root()).join("logs").join(name);
            let mut v = crate::media::read_log(&p, from, before)?;
            v["running"] = json!(c.game_running.is_busy(&instance));
            Ok(v)
        },
    );
    r.register("logs.folder", P::InstancesRead, true, |c, a| async move {
        let InstanceArg { instance } = args(a)?;
        let i = instance_by_id(&c, &instance)?;
        let d = i.game_dir(&c.instances_root()).join("logs");
        std::fs::create_dir_all(&d)?;
        Ok(json!({ "instance": instance, "path": d }))
    });
    // Pictures cropped before, offered again in the cover and icon pickers.
    r.register("art.library", P::InstancesRead, false, |c, a| async move {
        #[derive(Deserialize)]
        struct A {
            kind: String,
        }
        let A { kind } = args(a)?;
        Ok(json!({ "kind": kind, "items": crate::art::library(&c.data_dir, &kind) }))
    });
    r.register("art.use", P::InstancesManage, false, |c, a| async move {
        #[derive(Deserialize)]
        struct A {
            instance: String,
            id: String,
        }
        let A { instance, id } = args(a)?;
        instance_by_id(&c, &instance)?;
        let kind = crate::art::use_lib(&c.data_dir, &instance, &id)?;
        Ok(json!({ "instance": instance, "kind": kind, "id": id }))
    });
    r.register("art.forget", P::InstancesManage, false, |c, a| async move {
        let IdArg { id } = args(a)?;
        crate::art::lib_remove(&c.data_dir, &id)?;
        Ok(json!({ "id": id, "removed": true }))
    });
}
