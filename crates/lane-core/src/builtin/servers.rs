//! Multiplayer server list (`servers.dat`) and server list ping actions.

use serde::Deserialize;
use serde_json::json;

use super::{args, idle, instance_by_id, InstanceArg};
use crate::{actions::ActionRegistry, addons, servers, CoreError, Permission as P};

pub(super) fn register(r: &mut ActionRegistry) {
    // The game's own multiplayer list (`servers.dat`) and the server list ping.
    r.register("servers.list", P::InstancesRead, false, |c, a| async move {
        let InstanceArg { instance } = args(a)?;
        let i = instance_by_id(&c, &instance)?;
        let gd = i.game_dir(&c.instances_root());
        Ok(json!({ "instance": instance, "servers": servers::list(&gd)? }))
    });
    r.register(
        "servers.save",
        P::InstancesManage,
        false,
        |c, a| async move {
            #[derive(Deserialize)]
            struct A {
                instance: String,
                #[serde(default)]
                index: Option<usize>,
                #[serde(default)]
                ip_was: Option<String>,
                #[serde(default)]
                name: String,
                ip: String,
            }
            let A {
                instance,
                index,
                ip_was,
                name,
                ip,
            } = args(a)?;
            let _g = c.state_lock.lock().await;
            let i = instance_by_id(&c, &instance)?;
            idle(&c, &i)?;
            let gd = i.game_dir(&c.instances_root());
            Ok(json!(servers::save(
                &gd,
                index,
                ip_was.as_deref(),
                &name,
                &ip
            )?))
        },
    );
    r.register(
        "servers.delete",
        P::InstancesManage,
        false,
        |c, a| async move {
            #[derive(Deserialize)]
            struct A {
                instance: String,
                index: usize,
                ip: String,
            }
            let A {
                instance,
                index,
                ip,
            } = args(a)?;
            let _g = c.state_lock.lock().await;
            let i = instance_by_id(&c, &instance)?;
            idle(&c, &i)?;
            let gd = i.game_dir(&c.instances_root());
            servers::remove(&gd, index, &ip)?;
            Ok(json!({ "instance": instance, "deleted": true }))
        },
    );
    r.register("servers.ping", P::Network, false, |c, a| async move {
        #[derive(Deserialize)]
        struct A {
            #[serde(rename = "$addon")]
            addon: Option<String>,
            address: String,
        }
        let A { addon, address } = args(a)?;
        if let Some(id) = addon {
            let m = addons::load(&c.data_dir, &id).map_err(CoreError::Msg)?;
            let addr = address.trim();
            let Some((host, _)) = servers::split(addr).filter(|_| servers::valid_address(addr))
            else {
                return Err(CoreError::BadArgs("Неверный адрес сервера".into()));
            };
            if host.parse::<std::net::IpAddr>().is_ok() {
                return Err(CoreError::Denied(
                    "сервер должен быть указан по доменному имени, а не IP".into(),
                ));
            }
            if !m.hosts.iter().any(|h| h.eq_ignore_ascii_case(&host)) {
                return Err(CoreError::Denied(format!(
                    "хост {host} не указан в hosts плагина"
                )));
            }
            return Ok(servers::ping_checked(c.http(), addr, true, Some(&m.hosts)).await);
        }
        Ok(servers::ping(c.http(), &address).await)
    });
}
