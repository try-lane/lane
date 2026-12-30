//! Built-in actions. The built-in screens use exactly these, like any addon.

use serde::{de::DeserializeOwned, Deserialize};
use serde_json::{json, Value};

use crate::{
    actions::ActionRegistry,
    instances::{Instance, InstanceStore},
    settings::Settings,
    store, Core, CoreError,
};

mod accounts;
mod addons;
mod app;
mod content;
mod doctor;
mod game;
mod instances;
mod media;
mod packs;
mod servers;
mod share;
mod themes;
mod worlds;

pub(super) const ACCOUNTS: &str = "accounts.json";
pub(super) const INSTANCES: &str = "instances.json";

#[derive(Deserialize)]
pub(super) struct InstanceArg {
    pub instance: String,
}

#[derive(Deserialize)]
pub(super) struct IdArg {
    pub id: String,
}

pub(super) fn args<T: DeserializeOwned>(v: Value) -> Result<T, CoreError> {
    let v = if v.is_null() { json!({}) } else { v };
    serde_json::from_value(v).map_err(|e| CoreError::BadArgs(e.to_string()))
}

pub(crate) fn register(r: &mut ActionRegistry, safe_mode: bool) {
    app::register_safe(r);
    if safe_mode {
        return;
    }

    app::register(r);
    themes::register(r);
    addons::register(r);
    accounts::register(r);
    instances::register(r);
    share::register(r);
    packs::register_foreign(r);
    game::register(r);
    servers::register(r);
    content::register(r);
    doctor::register(r);
    media::register(r);
    worlds::register(r);
    packs::register_packs(r);
}

pub(super) async fn update_settings(
    c: &Core,
    f: impl FnOnce(&mut Settings),
) -> Result<Value, CoreError> {
    let _g = c.state_lock.lock().await;
    let mut s = c.settings()?.as_ref().clone();
    f(&mut s);
    c.save_settings(&s)?;
    Ok(serde_json::to_value(s)?)
}

/// Like [`update_settings`], but recovers from a corrupted `settings.json` by
/// quarantining it and starting from defaults so Safe Mode can never be bricked.
pub(super) async fn update_settings_safe(
    c: &Core,
    f: impl FnOnce(&mut Settings),
) -> Result<Value, CoreError> {
    let _g = c.state_lock.lock().await;
    let mut s = match c.settings() {
        Ok(cur) => cur.as_ref().clone(),
        Err(_) => {
            store::quarantine(&c.path(crate::SETTINGS));
            c.invalidate_settings();
            Settings::default()
        }
    };
    f(&mut s);
    c.save_settings(&s)?;
    Ok(serde_json::to_value(s)?)
}

pub(super) fn instance_by_id(c: &Core, id: &str) -> Result<Instance, CoreError> {
    let s: InstanceStore = store::load(&c.path(INSTANCES))?;
    s.instances
        .into_iter()
        .find(|i| i.id == id)
        .ok_or_else(|| CoreError::BadArgs(format!("no such instance: {id}")))
}

pub(super) fn busy(c: &Core, id: &str) -> Result<(), CoreError> {
    if c.game_running.is_busy(id) {
        return Err(CoreError::msg("close the game first"));
    }
    Ok(())
}

pub(super) fn idle(c: &Core, i: &Instance) -> Result<(), CoreError> {
    if c.game_running.is_busy(&i.id) {
        return Err(CoreError::msg("Сначала закройте игру"));
    }
    Ok(())
}

/// A plain folder name: no separators, no `..`, nothing hidden.
pub(super) fn valid_world(w: &str) -> bool {
    !w.trim().is_empty()
        && w.len() <= 128
        && !w.starts_with('.')
        && !w.contains(['/', '\\', ':', '\0'])
}
