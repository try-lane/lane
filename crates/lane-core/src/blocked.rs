//! Pack files whose authors allow downloads only from the CurseForge site.
//! A launcher may not fetch them, so the user downloads each one in the browser
//! and the launcher picks it up from the Downloads folder (checked by SHA-1)
//! and puts it into the instance.
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::{game::download, mods, mrpack, store, CoreError};

/// The instance's list of files still to be downloaded by hand.
pub const FILE: &str = "lane-blocked.json";
/// Entries looked at per folder, so a huge Downloads folder stays fast.
const MAX_SCAN: usize = 5000;
/// Larger files are never hashed (no pack file is this big).
const MAX_FILE: u64 = 1 << 30;

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Blocked {
    pub title: String,
    pub file_name: String,
    /// Where the file goes in the instance, e.g. `mods/x.jar`.
    pub rel: String,
    /// Lowercase hex; empty when CurseForge gave none.
    #[serde(default)]
    pub sha1: String,
    #[serde(default)]
    pub size: u64,
    /// The file's download page on curseforge.com.
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<mods::Source>,
}

pub fn load(game_dir: &Path) -> Result<Vec<Blocked>, CoreError> {
    store::load(&game_dir.join(FILE))
}

pub fn save(game_dir: &Path, list: &[Blocked]) -> Result<(), CoreError> {
    let p = game_dir.join(FILE);
    if list.is_empty() {
        match std::fs::remove_file(&p) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
            _ => return Ok(()),
        }
    }
    store::save(&p, &list, false)
}

fn present(game_dir: &Path, b: &Blocked) -> bool {
    mrpack::safe_rel(&b.rel).is_some_and(|r| {
        let at = game_dir.join(r);
        at.exists() || PathBuf::from(format!("{}.disabled", at.display())).exists()
    })
}

/// Files of the list that are not in the instance yet.
pub fn pending(game_dir: &Path) -> Result<Vec<Blocked>, CoreError> {
    Ok(load(game_dir)?
        .into_iter()
        .filter(|b| !present(game_dir, b))
        .collect())
}

/// The user's Downloads folder(s), honoring custom Windows Known Folder (`FOLDERID_Downloads`)
/// and Linux XDG `user-dirs.dirs` (`XDG_DOWNLOAD_DIR`).
pub fn downloads_dirs() -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    let mut push = |p: PathBuf| {
        if p.is_dir() && !out.contains(&p) {
            out.push(p);
        }
    };
    #[cfg(windows)]
    if let Some(d) = win_known_downloads() {
        push(d);
    }
    #[cfg(target_os = "linux")]
    if let Some(d) = xdg_downloads() {
        push(d);
    }
    for var in ["USERPROFILE", "HOME"] {
        if let Some(h) = std::env::var_os(var).filter(|h| !h.is_empty()) {
            push(PathBuf::from(h).join("Downloads"));
        }
    }
    out
}

#[cfg(windows)]
fn win_known_downloads() -> Option<PathBuf> {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    #[repr(C)]
    struct Guid {
        d1: u32,
        d2: u16,
        d3: u16,
        d4: [u8; 8],
    }
    // FOLDERID_Downloads = {374DE290-123F-4565-9164-39C4925E467B}
    const FOLDERID_DOWNLOADS: Guid = Guid {
        d1: 0x374D_E290,
        d2: 0x123F,
        d3: 0x4565,
        d4: [0x91, 0x64, 0x39, 0xC4, 0x92, 0x5E, 0x46, 0x7B],
    };
    #[link(name = "shell32")]
    extern "system" {
        fn SHGetKnownFolderPath(
            rfid: *const Guid,
            flags: u32,
            token: *mut std::ffi::c_void,
            path: *mut *mut u16,
        ) -> i32;
    }
    #[link(name = "ole32")]
    extern "system" {
        fn CoTaskMemFree(pv: *mut std::ffi::c_void);
    }
    let mut raw: *mut u16 = std::ptr::null_mut();
    // SAFETY: valid GUID pointer and out-pointer; result freed with CoTaskMemFree.
    let hr =
        unsafe { SHGetKnownFolderPath(&FOLDERID_DOWNLOADS, 0, std::ptr::null_mut(), &mut raw) };
    if hr != 0 || raw.is_null() {
        return None;
    }
    let len = unsafe {
        let mut n = 0usize;
        while *raw.add(n) != 0 && n < 32768 {
            n += 1;
        }
        n
    };
    let slice = unsafe { std::slice::from_raw_parts(raw, len) };
    let path = PathBuf::from(OsString::from_wide(slice));
    unsafe { CoTaskMemFree(raw.cast()) };
    Some(path)
}

#[cfg(target_os = "linux")]
fn xdg_downloads() -> Option<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from)?;
    let cfg = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".config"))
        .join("user-dirs.dirs");
    let text = std::fs::read_to_string(cfg).ok()?;
    for line in text.lines() {
        let l = line.trim();
        let Some(rest) = l.strip_prefix("XDG_DOWNLOAD_DIR=") else {
            continue;
        };
        let val = rest.trim().trim_matches('"');
        if let Some(sub) = val.strip_prefix("$HOME/") {
            return Some(home.join(sub));
        }
        if val.starts_with('/') {
            return Some(PathBuf::from(val));
        }
    }
    None
}

/// Looks for the pending files in `extra` folders and Downloads and copies the
/// ones found into the instance. A file matches by SHA-1 (so a browser-renamed
/// `x (1).jar` still counts); without a known hash only the exact name does.
/// Returns the titles added and what is still missing.
pub fn resolve(
    game_dir: &Path,
    extra: &[PathBuf],
) -> Result<(Vec<String>, Vec<Blocked>), CoreError> {
    let mut want = pending(game_dir)?;
    let mut found = Vec::new();
    if want.is_empty() {
        return Ok((found, want));
    }
    let mut dirs: Vec<PathBuf> = extra.iter().filter(|d| d.is_dir()).cloned().collect();
    dirs.extend(downloads_dirs());
    for d in dirs {
        let Ok(rd) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in rd.flatten().take(MAX_SCAN) {
            if want.is_empty() {
                break;
            }
            let Ok(ft) = e.file_type() else { continue };
            if !ft.is_file() || ft.is_symlink() {
                continue;
            }
            let Ok(meta) = e.metadata() else { continue };
            let len = meta.len();
            if len == 0 || len > MAX_FILE {
                continue;
            }
            let name = e.file_name().to_string_lossy().into_owned();
            // Refuse auto-importing unverified files with empty SHA-1 from Downloads.
            let cand = |b: &Blocked| {
                !b.sha1.is_empty() && (name == b.file_name || (b.size > 0 && b.size == len))
            };
            if !want.iter().any(cand) {
                continue;
            }
            let Ok(hash) = download::sha1_file(&e.path()) else {
                continue;
            };
            let Some(pos) = want
                .iter()
                .position(|b| !b.sha1.is_empty() && hash.eq_ignore_ascii_case(&b.sha1))
            else {
                continue;
            };
            let b = want.remove(pos);
            let Ok(rel) = crate::fs_safe::safe_rel(&b.rel) else {
                continue;
            };
            let at = game_dir.join(rel);
            crate::fs_safe::ensure_no_symlinks(game_dir, &at)?;
            if let Some(p) = at.parent() {
                std::fs::create_dir_all(p)?;
            }
            let tmp = at.with_file_name(format!(
                ".{}.{}.tmp",
                at.file_name().and_then(|n| n.to_str()).unwrap_or("file"),
                uuid::Uuid::new_v4()
            ));
            if let Err(err) = std::fs::copy(e.path(), &tmp)
                .and_then(|_| crate::fs_safe::replace_atomic(&tmp, &at))
            {
                let _ = std::fs::remove_file(&tmp);
                return Err(err.into());
            }
            if let Some(s) = &b.source {
                let _ = mods::index_sources(game_dir, &[(b.rel.clone(), s.clone())]);
            }
            found.push(b.title);
        }
    }
    if !found.is_empty() {
        save(game_dir, &want)?;
    }
    Ok((found, want))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("fl-blk-{tag}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn picks_up_renamed_download_by_hash() {
        let (gd, dl) = (tmp("gd"), tmp("dl"));
        let body = b"jar bytes".to_vec();
        let list = vec![
            Blocked {
                title: "Structory".into(),
                file_name: "Structory_1.20.1.jar".into(),
                rel: "mods/Structory_1.20.1.jar".into(),
                sha1: download::sha1_hex(&body),
                size: body.len() as u64,
                url: "https://www.curseforge.com/minecraft/mc-mods/structory/download/1".into(),
                source: Some(mods::Source {
                    project_id: "cf:1".into(),
                    version_id: "cf:2".into(),
                    title: "Structory".into(),
                    ..Default::default()
                }),
            },
            Blocked {
                title: "Other".into(),
                file_name: "o.jar".into(),
                rel: "mods/o.jar".into(),
                size: 3,
                sha1: "00".repeat(20),
                url: String::new(),
                source: None,
            },
        ];
        save(&gd, &list).unwrap();
        std::fs::write(dl.join("Structory_1.20.1 (1).jar"), &body).unwrap();
        std::fs::write(dl.join("o.jar"), b"bad").unwrap(); // right name, wrong hash
        let (found, left) = resolve(&gd, std::slice::from_ref(&dl)).unwrap();
        assert_eq!(found, ["Structory"]);
        assert_eq!(left.len(), 1);
        assert_eq!(
            std::fs::read(gd.join("mods/Structory_1.20.1.jar")).unwrap(),
            body
        );
        assert_eq!(pending(&gd).unwrap().len(), 1);
        let idx = mods::load_index(&gd, crate::modrinth::Kind::Mod).unwrap();
        assert!(idx.contains_key("Structory_1.20.1.jar"));
        save(&gd, &[]).unwrap();
        assert!(!gd.join(FILE).exists());
    }
}
