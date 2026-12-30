//! Accounts, skins, third-party account providers and addon data actions.

use serde::Deserialize;
use serde_json::json;

use super::{args, ACCOUNTS};
use crate::{
    accounts::{self, Account, AccountKind, AccountStore},
    actions::ActionRegistry,
    msauth, CoreError, Permission as P,
};

// `cape`: omitted = leave as is, "" = no cape, otherwise a cape id.
fn cape_arg(c: Option<String>) -> Option<Option<String>> {
    c.map(|c| (!c.is_empty()).then_some(c))
}

fn png_arg(d: &str) -> Result<Vec<u8>, CoreError> {
    let raw = d.rsplit(',').next().unwrap_or_default();
    if raw.len() > 1024 * 1024 {
        return Err(CoreError::BadArgs("Файл слишком большой для скина".into()));
    }
    crate::skins::b64_decode(raw).ok_or_else(|| CoreError::BadArgs("bad image".into()))
}

pub(super) fn register(r: &mut ActionRegistry) {
    r.register("accounts.list", P::AccountsRead, true, |c, _| async move {
        let s: AccountStore = crate::accounts::load_store(&c.path(ACCOUNTS))?;
        Ok(s.public_view())
    });
    // Skin PNG of an account as a data URL (`null` → UI draws the default head).
    r.register("accounts.skin", P::AccountsRead, false, |c, a| async move {
        #[derive(Deserialize)]
        struct A {
            id: String,
        }
        let A { id } = args(a)?;
        let s: AccountStore = crate::accounts::load_store(&c.path(ACCOUNTS))?;
        let acc = s
            .accounts
            .iter()
            .find(|x| x.id == id)
            .ok_or_else(|| CoreError::BadArgs("unknown account".into()))?;
        let png = crate::skins::skin_png(&c, acc).await?;
        Ok(json!({
            "data_url": png.map(|p| format!("data:image/png;base64,{}", crate::skins::b64_encode(&p)))
        }))
    });
    // Skins page: the official Minecraft services API for the account's own profile.
    r.register("skins.profile", P::AccountsRead, false, |c, a| async move {
        #[derive(Deserialize)]
        struct A {
            id: String,
        }
        let A { id } = args(a)?;
        crate::skins::profile(&c, &id).await
    });
    r.register(
        "skins.upload",
        P::AccountsManage,
        false,
        |c, a| async move {
            #[derive(Deserialize)]
            struct A {
                id: String,
                variant: String,
                data: String,
                #[serde(default)]
                cape: Option<String>,
            }
            let A {
                id,
                variant,
                data,
                cape,
            } = args(a)?;
            crate::skins::upload(&c, &id, &variant, &png_arg(&data)?, cape_arg(cape)).await
        },
    );
    r.register("skins.use", P::AccountsManage, false, |c, a| async move {
        #[derive(Deserialize)]
        struct A {
            id: String,
            name: String,
        }
        let A { id, name } = args(a)?;
        crate::skins::use_saved(&c, &id, &name).await
    });
    r.register("skins.edit", P::AccountsManage, false, |c, a| async move {
        #[derive(Deserialize)]
        struct A {
            id: String,
            name: String,
            variant: String,
            #[serde(default)]
            data: Option<String>,
            #[serde(default)]
            cape: Option<String>,
            #[serde(default)]
            wear: Option<bool>,
        }
        let A {
            id,
            name,
            variant,
            data,
            cape,
            wear,
        } = args(a)?;
        let png = match data {
            Some(d) => Some(png_arg(&d)?),
            None => None,
        };
        crate::skins::edit(&c, &id, &name, &variant, png, cape_arg(cape), wear).await
    });
    r.register("skins.save", P::AccountsManage, false, |c, a| async move {
        #[derive(Deserialize)]
        struct A {
            id: String,
            variant: String,
            data: String,
            #[serde(default)]
            cape: Option<String>,
        }
        let A {
            id,
            variant,
            data,
            cape,
        } = args(a)?;
        crate::skins::save(&c, &id, &variant, &png_arg(&data)?, cape_arg(cape)).await
    });
    r.register(
        "skins.variant",
        P::AccountsManage,
        false,
        |c, a| async move {
            #[derive(Deserialize)]
            struct A {
                id: String,
                variant: String,
            }
            let A { id, variant } = args(a)?;
            crate::skins::set_variant(&c, &id, &variant).await
        },
    );
    r.register("skins.reset", P::AccountsManage, false, |c, a| async move {
        #[derive(Deserialize)]
        struct A {
            id: String,
        }
        let A { id } = args(a)?;
        crate::skins::reset(&c, &id).await
    });
    r.register("skins.cape", P::AccountsManage, false, |c, a| async move {
        #[derive(Deserialize)]
        struct A {
            id: String,
            cape: Option<String>,
        }
        let A { id, cape } = args(a)?;
        crate::skins::set_cape(&c, &id, cape.as_deref().filter(|c| !c.is_empty())).await
    });
    r.register(
        "skins.forget",
        P::AccountsManage,
        false,
        |c, a| async move {
            #[derive(Deserialize)]
            struct A {
                name: String,
            }
            let A { name } = args(a)?;
            crate::skins::forget_saved(&c, &name).await?;
            Ok(json!({ "ok": true }))
        },
    );
    r.register("skins.order", P::AccountsManage, false, |c, a| async move {
        #[derive(Deserialize)]
        struct A {
            names: Vec<String>,
        }
        let A { names } = args(a)?;
        crate::skins::reorder(&c, names).await?;
        Ok(json!({ "ok": true }))
    });
    r.register(
        "skins.defaults",
        P::AccountsRead,
        false,
        |c, _a| async move { Ok(json!({ "skins": crate::skins::defaults(&c).await })) },
    );
    r.register(
        "skins.default",
        P::AccountsManage,
        false,
        |c, a| async move {
            #[derive(Deserialize)]
            struct A {
                id: String,
                key: String,
            }
            let A { id, key } = args(a)?;
            crate::skins::use_default(&c, &id, &key).await
        },
    );
    r.register("skins.read", P::Internal, false, |_c, a| async move {
        #[derive(Deserialize)]
        struct A {
            path: String,
        }
        let A { path } = args(a)?;
        tokio::task::spawn_blocking(move || crate::skins::read_png(&path))
            .await
            .map_err(|e| CoreError::msg(e.to_string()))?
    });
    r.register(
        "accounts.select",
        P::AccountsManage,
        true,
        |c, a| async move {
            #[derive(Deserialize)]
            struct A {
                id: String,
            }
            let A { id } = args(a)?;
            let _g = c.state_lock.lock().await;
            let mut s: AccountStore = crate::accounts::load_store(&c.path(ACCOUNTS))?;
            if !s.accounts.iter().any(|x| x.id == id) {
                return Err(CoreError::BadArgs("unknown account".into()));
            }
            s.selected = Some(id);
            crate::accounts::save_store(&c.path(ACCOUNTS), &s)?;
            Ok(s.public_view())
        },
    );
    r.register(
        "accounts.remove",
        P::AccountsManage,
        false,
        |c, a| async move {
            #[derive(Deserialize)]
            struct A {
                id: String,
            }
            let A { id } = args(a)?;
            let _g = c.state_lock.lock().await;
            let mut s: AccountStore = crate::accounts::load_store(&c.path(ACCOUNTS))?;
            let removed_uuid = s
                .accounts
                .iter()
                .find(|x| x.id == id)
                .map(|x| x.uuid.replace('-', ""));
            s.remove(&id);
            crate::accounts::save_store(&c.path(ACCOUNTS), &s)?;
            if let Some(u) = removed_uuid {
                let _ = std::fs::remove_file(
                    c.data_dir
                        .join("cache")
                        .join("skins")
                        .join(format!("{u}.png")),
                );
            }
            let view = s.public_view();
            c.events.send(crate::events::Event::AccountsUpdated {
                accounts: view.clone(),
            });
            Ok(view)
        },
    );
    r.register(
        "accounts.microsoft.cancel",
        P::Internal,
        false,
        |c, _| async move {
            c.cancel_ms_all().await;
            Ok(json!({ "cancelled": true }))
        },
    );
    r.register(
        "accounts.microsoft.begin",
        P::AccountsManage,
        true,
        |c, _| async move { msauth::begin(&c).await },
    );
    r.register(
        "accounts.microsoft.authorize",
        P::AccountsManage,
        true,
        |c, _| async move { msauth::authorize(&c).await },
    );
    r.register(
        "accounts.microsoft.complete",
        P::Internal,
        false,
        |c, a| async move {
            #[derive(Deserialize)]
            struct A {
                url: String,
            }
            let A { url } = args(a)?;
            let acc = msauth::complete(&c, &url).await?;
            let _g = c.state_lock.lock().await;
            let mut s: AccountStore = crate::accounts::load_store(&c.path(ACCOUNTS))?;
            let id = s.upsert(acc);
            s.selected = Some(id);
            crate::accounts::save_store(&c.path(ACCOUNTS), &s)?;
            Ok(s.public_view())
        },
    );
    r.register(
        "accounts.microsoft.wait",
        P::Internal,
        false,
        |c, _| async move {
            let acc = msauth::wait(&c).await?;
            let _g = c.state_lock.lock().await;
            let mut s: AccountStore = crate::accounts::load_store(&c.path(ACCOUNTS))?;
            let id = s.upsert(acc);
            s.selected = Some(id);
            crate::accounts::save_store(&c.path(ACCOUNTS), &s)?;
            Ok(s.public_view())
        },
    );
    r.register("accounts.offline.create", P::AccountsManage, false, |c, a| async move {
        #[derive(Deserialize)]
        struct A {
            name: String,
        }
        let A { name } = args(a)?;
        accounts::validate_profile_name(&name)?;
        let _g = c.state_lock.lock().await;
        let mut s: AccountStore = crate::accounts::load_store(&c.path(ACCOUNTS))?;
        if !s.offline_available() {
            return Err(CoreError::Denied(
                "offline profiles become available after signing in with a Microsoft account that has Minecraft: Java Edition".into(),
            ));
        }
        let id = s.upsert(Account {
            id: uuid::Uuid::new_v4().to_string(),
            kind: AccountKind::Offline,
            uuid: accounts::offline_uuid(&name),
            name,
            owns_game: false,
            xuid: String::new(),
            secrets: None,
        });
        s.selected = Some(id);
        crate::accounts::save_store(&c.path(ACCOUNTS), &s)?;
        let view = s.public_view();
        c.events
            .send(crate::events::Event::AccountsUpdated { accounts: view.clone() });
        Ok(view)
    });
    // Account providers are addons with the `accounts_provide` grant, see `providers`.
    r.register("accounts.providers.list", P::AccountsRead, true, |c, _| async move {
        Ok(json!({ "providers": crate::providers::list(&c), "catalog_category": "account-providers" }))
    });
    crate::providers::register(r);
    crate::addon_data::register(r);
}
