//! Small JSON state files, written atomically (temp file + Windows-safe rename + `.bak`).

use std::{fs, io::Write, path::Path};

use serde::{de::DeserializeOwned, Serialize};

use crate::{fs_safe, CoreError};

pub fn load<T: DeserializeOwned + Default>(path: &Path) -> Result<T, CoreError> {
    match fs::read(path) {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(T::default()),
        Err(e) => Err(e.into()),
    }
}

/// Moves a corrupted state file aside (`<name>.corrupt.<unix>`) so recovery can proceed
/// without losing forensic evidence.
pub fn quarantine(path: &Path) {
    if !path.exists() {
        return;
    }
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "state.json".into());
    let dst = path.with_file_name(format!("{name}.corrupt.{}", crate::unix_now()));
    let _ = fs::rename(path, dst);
}

/// `private = true` restricts the file to the current user (0600 on Unix).
pub fn save<T: Serialize>(path: &Path, value: &T, private: bool) -> Result<(), CoreError> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy())
        .unwrap_or_else(|| "state".into());
    let tmp = path.with_file_name(format!(".{name}.{}.tmp", uuid::Uuid::new_v4()));
    let bytes = serde_json::to_vec_pretty(value)?;
    let write_res = (|| -> Result<(), CoreError> {
        let mut f = open(&tmp, private)?;
        f.write_all(&bytes)?;
        f.sync_all()?;
        Ok(())
    })();
    if let Err(e) = write_res {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    // Keep a best-effort `.bak` of the last good file (skipping `.bak` for private secret files).
    if !private && path.is_file() {
        let bak = path.with_file_name(format!("{name}.bak"));
        let _ = fs::copy(path, &bak);
    }
    if let Err(e) = fs_safe::replace_atomic(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(e.into());
    }
    Ok(())
}

#[cfg(unix)]
fn open(path: &Path, private: bool) -> std::io::Result<fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(if private { 0o600 } else { 0o644 })
        .open(path)
}

#[cfg(not(unix))]
fn open(path: &Path, _private: bool) -> std::io::Result<fs::File> {
    fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(path)
}
