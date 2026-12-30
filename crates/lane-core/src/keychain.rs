//! OS keychain & envelope-encrypted secrets vault for account tokens.
//!
//! Windows Credential Manager caps a single credential blob at 2560 bytes, and
//! `keyring::Entry::set_password` encodes strings as UTF-16LE (1280 ASCII
//! characters). Mojang JWTs sit close to that limit and custom Yggdrasil tokens
//! (up to 8192 chars) routinely exceed it.
//!
//! Instead of storing 2×N long tokens directly in Credential Manager, Lane
//! stores one random 32-byte master key (64 hex chars = 128 bytes UTF-16LE) in
//! the OS keychain (Windows Credential Manager / macOS Keychain / Linux Secret
//! Service) and keeps all account secrets in an authenticated encrypted vault
//! file (`accounts.secrets.enc`, Encrypt-then-MAC: HMAC-SHA256 subkey
//! derivation + SHA-256-CTR + HMAC-SHA256).
//!
//! `LANE_NO_KEYCHAIN=1` (and unit tests under `cfg(test)`) disable OS keychain
//! access cleanly.

use std::{collections::BTreeMap, fs, path::Path};

use sha2::{Digest, Sha256};

use crate::accounts::Secrets;

const VAULT_FILE: &str = "accounts.secrets.enc";
const VAULT_MAGIC: &[u8; 4] = b"LNV1";

/// Whether the OS keychain should be tried at all.
pub fn available() -> bool {
    #[cfg(test)]
    {
        return false;
    }
    #[allow(unreachable_code)]
    {
        !disabled(std::env::var("LANE_NO_KEYCHAIN").ok().as_deref()) && imp::available()
    }
}

fn disabled(env: Option<&str>) -> bool {
    env.is_some_and(|v| !v.is_empty() && v != "0")
}

// ---------- Authenticated envelope encryption (HMAC-SHA256 KDF + SHA-256-CTR + HMAC-SHA256) ----------

fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    let mut k = [0u8; 64];
    if key.len() > 64 {
        k[..32].copy_from_slice(&Sha256::digest(key));
    } else {
        k[..key.len()].copy_from_slice(key);
    }
    let mut ipad = [0x36u8; 64];
    let mut opad = [0x5cu8; 64];
    for i in 0..64 {
        ipad[i] ^= k[i];
        opad[i] ^= k[i];
    }
    let mut inner = Sha256::new();
    inner.update(ipad);
    inner.update(data);
    let inner_hash = inner.finalize();
    let mut outer = Sha256::new();
    outer.update(opad);
    outer.update(inner_hash);
    outer.finalize().into()
}

fn ct_eq(a: &[u8; 32], b: &[u8; 32]) -> bool {
    let mut diff = 0u8;
    for i in 0..32 {
        diff |= a[i] ^ b[i];
    }
    diff == 0
}

fn derive_subkeys(master: &[u8; 32], nonce: &[u8; 16]) -> ([u8; 32], [u8; 32]) {
    let mut enc_in = Vec::with_capacity(33);
    enc_in.extend_from_slice(b"lane-vault-enc-v1");
    enc_in.extend_from_slice(nonce);
    let mut mac_in = Vec::with_capacity(33);
    mac_in.extend_from_slice(b"lane-vault-mac-v1");
    mac_in.extend_from_slice(nonce);
    (hmac_sha256(master, &enc_in), hmac_sha256(master, &mac_in))
}

fn ctr_xor(enc_key: &[u8; 32], nonce: &[u8; 16], data: &mut [u8]) {
    for (block_idx, chunk) in data.chunks_mut(32).enumerate() {
        let mut h = Sha256::new();
        h.update(enc_key);
        h.update(nonce);
        h.update((block_idx as u64).to_be_bytes());
        let stream: [u8; 32] = h.finalize().into();
        for (dst, s) in chunk.iter_mut().zip(stream.iter()) {
            *dst ^= *s;
        }
    }
}

pub(crate) fn seal(master: &[u8; 32], plaintext: &[u8]) -> Vec<u8> {
    let mut nonce = [0u8; 16];
    getrandom::fill(&mut nonce).expect("OS CSPRNG unavailable");
    let (enc_key, mac_key) = derive_subkeys(master, &nonce);
    let mut ct = plaintext.to_vec();
    ctr_xor(&enc_key, &nonce, &mut ct);
    let mut body = Vec::with_capacity(4 + 16 + ct.len() + 32);
    body.extend_from_slice(VAULT_MAGIC);
    body.extend_from_slice(&nonce);
    body.extend_from_slice(&ct);
    let tag = hmac_sha256(&mac_key, &body);
    body.extend_from_slice(&tag);
    body
}

pub(crate) fn open_sealed(master: &[u8; 32], blob: &[u8]) -> Option<Vec<u8>> {
    if blob.len() < 4 + 16 + 32 || &blob[..4] != VAULT_MAGIC {
        return None;
    }
    let body_len = blob.len() - 32;
    let body = &blob[..body_len];
    let tag: [u8; 32] = blob[body_len..].try_into().ok()?;
    let nonce: [u8; 16] = blob[4..20].try_into().ok()?;
    let (enc_key, mac_key) = derive_subkeys(master, &nonce);
    let expected = hmac_sha256(&mac_key, body);
    if !ct_eq(&tag, &expected) {
        return None;
    }
    let mut pt = blob[20..body_len].to_vec();
    ctr_xor(&enc_key, &nonce, &mut pt);
    Some(pt)
}

fn hex_key(b: &[u8; 32]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn unhex_key(s: &str) -> Option<[u8; 32]> {
    if s.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, slot) in out.iter_mut().enumerate() {
        *slot = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(out)
}

fn random_master_key() -> [u8; 32] {
    let mut k = [0u8; 32];
    getrandom::fill(&mut k).expect("OS CSPRNG unavailable");
    k
}

fn vault_path(accounts_path: &Path) -> std::path::PathBuf {
    accounts_path.with_file_name(VAULT_FILE)
}

/// Reads all vaulted account secrets for `accounts_path` using the OS-keychain master key.
/// Returns `None` if keychain is unavailable or no vault exists yet.
pub fn load_vault(accounts_path: &Path) -> Option<BTreeMap<String, Secrets>> {
    if !available() {
        return None;
    }
    let vp = vault_path(accounts_path);
    let blob = fs::read(&vp).ok()?;
    let master = imp::get_master_key()?;
    let pt = open_sealed(&master, &blob)?;
    serde_json::from_slice(&pt).ok()
}

/// Persists all account secrets for `accounts_path` into the encrypted vault using the
/// OS-keychain master key. Returns `true` when secrets are safely vaulted.
pub fn save_vault(accounts_path: &Path, map: &BTreeMap<String, Secrets>) -> bool {
    if !available() {
        return false;
    }
    let vp = vault_path(accounts_path);
    if map.is_empty() {
        let _ = fs::remove_file(&vp);
        return true;
    }
    let Some(master) = imp::get_or_create_master_key() else {
        return false;
    };
    let Ok(pt) = serde_json::to_vec(map) else {
        return false;
    };
    let sealed = seal(&master, &pt);
    let tmp = vp.with_file_name(format!(".{VAULT_FILE}.{}.tmp", uuid::Uuid::new_v4()));
    if let Some(dir) = vp.parent() {
        if fs::create_dir_all(dir).is_err() {
            return false;
        }
    }
    let ok_write = write_private_bytes(&tmp, &sealed).is_ok();
    if !ok_write {
        let _ = fs::remove_file(&tmp);
        return false;
    }
    if crate::fs_safe::replace_atomic(&tmp, &vp).is_err() {
        let _ = fs::remove_file(&tmp);
        return false;
    }
    true
}

fn write_private_bytes(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    #[cfg(unix)]
    let mut f = {
        use std::os::unix::fs::OpenOptionsExt;
        fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(path)?
    };
    #[cfg(not(unix))]
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(path)?;
    f.write_all(bytes)?;
    f.sync_all()
}

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
mod imp {
    use super::*;

    const SERVICE: &str = "lane";
    const MASTER_ENTRY: &str = "vault.master.v1";

    /// Windows and macOS always have a keychain. On Linux, probe Secret Service with a
    /// short 10s retry cooldown when unavailable (never permanently latching `false`
    /// if the keyring was briefly locked at desktop startup).
    pub fn available() -> bool {
        #[cfg(target_os = "linux")]
        {
            use std::sync::Mutex;
            use std::time::{Duration, Instant};
            static STATE: Mutex<Option<(bool, Instant)>> = Mutex::new(None);
            let now = Instant::now();
            if let Some(ok) = STATE
                .lock()
                .ok()
                .and_then(|g| *g)
                .filter(|(ok, at)| *ok || now.duration_since(*at) < Duration::from_secs(10))
                .map(|(ok, _)| ok)
            {
                return ok;
            }
            let bus = std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_some()
                || std::env::var_os("XDG_RUNTIME_DIR")
                    .is_some_and(|d| std::path::Path::new(&d).join("bus").exists());
            let ok = bus
                && matches!(
                    keyring::Entry::new(SERVICE, "probe").map(|e| e.get_password()),
                    Ok(Ok(_)) | Ok(Err(keyring::Error::NoEntry))
                );
            if let Ok(mut g) = STATE.lock() {
                *g = Some((ok, now));
            }
            ok
        }
        #[cfg(not(target_os = "linux"))]
        {
            true
        }
    }

    pub fn get_master_key() -> Option<[u8; 32]> {
        let e = keyring::Entry::new(SERVICE, MASTER_ENTRY).ok()?;
        let hex = e.get_password().ok()?;
        unhex_key(hex.trim())
    }

    pub fn get_or_create_master_key() -> Option<[u8; 32]> {
        if let Some(k) = get_master_key() {
            return Some(k);
        }
        let k = random_master_key();
        let e = keyring::Entry::new(SERVICE, MASTER_ENTRY).ok()?;
        e.set_password(&hex_key(&k)).ok()?;
        Some(k)
    }
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
mod imp {
    pub fn available() -> bool {
        false
    }
    pub fn get_master_key() -> Option<[u8; 32]> {
        None
    }
    pub fn get_or_create_master_key() -> Option<[u8; 32]> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disabled_env() {
        assert!(!disabled(None));
        assert!(!disabled(Some("")));
        assert!(!disabled(Some("0")));
        assert!(disabled(Some("1")));
        assert!(disabled(Some("yes")));
    }

    #[test]
    fn envelope_roundtrip_and_tamper_detection() {
        let master = random_master_key();
        // Test with an 8 KiB provider token (far beyond Windows 1280-char Credential Manager limit).
        let big = "T".repeat(8192);
        let sealed = seal(&master, big.as_bytes());
        assert_eq!(open_sealed(&master, &sealed).unwrap(), big.as_bytes());
        // Flipping any byte must fail authentication.
        let mut tampered = sealed.clone();
        tampered[25] ^= 0x01;
        assert!(open_sealed(&master, &tampered).is_none());
        let mut wrong_key = master;
        wrong_key[0] ^= 0xff;
        assert!(open_sealed(&wrong_key, &sealed).is_none());
    }
}
