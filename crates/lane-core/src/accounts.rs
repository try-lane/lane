use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::CoreError;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AccountKind {
    Microsoft,
    /// Local profile. Only available once a Microsoft account with
    /// Minecraft: Java Edition is signed in.
    Offline,
    /// Provided by an account-provider addon.
    Provider {
        provider: String,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Account {
    pub id: String,
    pub kind: AccountKind,
    pub name: String,
    pub uuid: String,
    #[serde(default)]
    pub owns_game: bool,
    /// Xbox Live user ID (extracted from XSTS claims for Microsoft accounts; MC 1.19+ social/chat).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub xuid: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secrets: Option<Secrets>,
}

/// Normalizes a 32-hex or hyphenated UUID into canonical lowercase hyphenated form.
pub fn normalize_uuid(raw: &str) -> String {
    uuid::Uuid::parse_str(raw.trim())
        .map(|u| u.hyphenated().to_string())
        .unwrap_or_else(|_| raw.trim().to_ascii_lowercase())
}

/// Never leaves the core. Kept in the OS keychain where available (see `keychain`).
/// Secrets are always redacted in `Debug` output so tokens cannot leak into crash logs.
#[derive(Clone, Serialize, Deserialize)]
pub struct Secrets {
    pub refresh_token: String,
    pub mc_access_token: String,
    pub mc_expires_at: u64,
}

impl std::fmt::Debug for Secrets {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Secrets")
            .field("refresh_token", &"[REDACTED]")
            .field("mc_access_token", &"[REDACTED]")
            .field("mc_expires_at", &self.mc_expires_at)
            .finish()
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct AccountStore {
    pub selected: Option<String>,
    pub accounts: Vec<Account>,
}

impl AccountStore {
    pub fn offline_available(&self) -> bool {
        self.accounts
            .iter()
            .any(|a| a.kind == AccountKind::Microsoft && a.owns_game)
    }

    pub fn upsert(&mut self, mut acc: Account) -> String {
        acc.uuid = normalize_uuid(&acc.uuid);
        let id = if let Some(existing) = self
            .accounts
            .iter_mut()
            .find(|a| a.kind == acc.kind && normalize_uuid(&a.uuid) == acc.uuid)
        {
            let id = existing.id.clone();
            *existing = Account {
                id: id.clone(),
                ..acc
            };
            id
        } else {
            let id = acc.id.clone();
            self.accounts.push(acc);
            id
        };
        self.selected.get_or_insert_with(|| id.clone());
        id
    }

    pub fn remove(&mut self, id: &str) -> bool {
        let before = self.accounts.len();
        self.accounts.retain(|a| a.id != id);
        if self.selected.as_deref() == Some(id) {
            self.selected = self.accounts.first().map(|a| a.id.clone());
        }
        before != self.accounts.len()
    }

    /// What the UI and addons may see: no secrets.
    pub fn public_view(&self) -> Value {
        json!({
            "selected": self.selected,
            "offline_available": self.offline_available(),
            "accounts": self.accounts.iter().map(|a| json!({
                "id": a.id,
                "kind": a.kind,
                "name": a.name,
                "uuid": a.uuid,
                "owns_game": a.owns_game,
            })).collect::<Vec<_>>(),
        })
    }
}

pub fn validate_profile_name(name: &str) -> Result<(), CoreError> {
    let ok = (3..=16).contains(&name.len())
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    if ok {
        Ok(())
    } else {
        Err(CoreError::BadArgs(
            "name must be 3-16 characters: latin letters, digits, _".into(),
        ))
    }
}

/// The UUID the game itself derives for a local profile name
/// (Java `UUID.nameUUIDFromBytes("OfflinePlayer:" + name)`).
pub fn offline_uuid(name: &str) -> String {
    let mut b = md5::compute(format!("OfflinePlayer:{name}")).0;
    b[6] = (b[6] & 0x0f) | 0x30;
    b[8] = (b[8] & 0x3f) | 0x80;
    uuid::Uuid::from_bytes(b).hyphenated().to_string()
}

/// Loads accounts, filling secrets from the envelope vault (falling back to legacy
/// per-account keychain entries for seamless upgrade). Never touches keychain for
/// `AccountKind::Offline`, and never rewrites `accounts.json`.
pub fn load_store(path: &std::path::Path) -> Result<AccountStore, crate::CoreError> {
    let mut s: AccountStore = crate::store::load(path)?;
    let vault = crate::keychain::load_vault(path);
    for a in &mut s.accounts {
        a.uuid = normalize_uuid(&a.uuid);
        if a.kind == AccountKind::Offline || a.secrets.is_some() {
            continue;
        }
        a.secrets = vault.as_ref().and_then(|v| v.get(&a.id).cloned());
    }
    Ok(s)
}

/// Saves accounts; secrets go into the envelope-encrypted vault backed by a single
/// 32-byte master key in the OS keychain.
pub fn save_store(path: &std::path::Path, s: &AccountStore) -> Result<(), crate::CoreError> {
    let mut disk = s.clone();
    let mut secrets_map = std::collections::BTreeMap::new();
    for a in &disk.accounts {
        if a.kind != AccountKind::Offline {
            if let Some(sec) = &a.secrets {
                secrets_map.insert(a.id.clone(), sec.clone());
            }
        }
    }
    let vaulted = crate::keychain::save_vault(path, &secrets_map);
    if vaulted {
        for a in &mut disk.accounts {
            if a.kind != AccountKind::Offline {
                a.secrets = None;
            }
        }
    }
    crate::store::save(path, &disk, true)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn load_store_is_read_only() {
        let dir = std::env::temp_dir().join(format!("fl-acc-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("accounts.json");
        let raw = r#"{"selected":"a1","accounts":[{"id":"a1","kind":{"type":"microsoft"},"name":"Steve","uuid":"00000000-0000-0000-0000-000000000001","owns_game":true,"secrets":{"refresh_token":"r","mc_access_token":"t","mc_expires_at":9999999999}}]}"#;
        std::fs::write(&path, raw).unwrap();
        let before = std::fs::read(&path).unwrap();
        let loaded = load_store(&path).unwrap();
        assert_eq!(loaded.accounts.len(), 1);
        assert!(loaded.accounts[0].secrets.is_some());
        assert_eq!(std::fs::read(&path).unwrap(), before);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
