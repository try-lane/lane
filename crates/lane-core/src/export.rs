//! `.mrpack` export: Modrinth-hosted files go into the index
//! by hash, everything else into `overrides/`.

use std::collections::{BTreeMap, HashMap};
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::{json, Value};
use sha1::{Digest, Sha1};
use sha2::Sha512;

use crate::{instances::Instance, modrinth, Core, CoreError};

/// Pre-checked in the export dialog (Modrinth's defaults).
pub const DEFAULT_SELECTED: &[&str] = &[
    "mods",
    "datapacks",
    "resourcepacks",
    "shaderpacks",
    "config",
];
/// Never exported: launcher/loader caches, natives, and private user/session files.
const NEVER: &[&str] = &[
    "profile.json",
    "modrinth_logs",
    "mods/.connector",
    ".sable/natives",
    "local/crash_assistant",
    "mods/mcef-libraries",
    "mods/mcef-cache",
    "config/super_resolution/libraries",
    "config/Veinminer/update",
    "config/epicfight/native",
    "essential",
    ".mixin.out",
    ".fabric",
    "__MACOSX",
    // Private / noisy runtime files that must never leak into shared modpacks:
    "command_history.txt",
    "servers.dat",
    "servers.dat_old",
    "logs",
    "crash-reports",
    "backups",
    "usernamecache.json",
    "usercache.json",
    "launcher_accounts.json",
    "launcher_msa_credentials.bin",
    "realms_persistence.json",
];
/// Folders whose files may be on Modrinth (looked up by hash).
const HOSTED: &[&str] = &["mods", "resourcepacks", "shaderpacks", "datapacks"];
const MAX_FILES: usize = 20_000;

#[derive(Debug, Serialize)]
pub struct Candidate {
    pub path: String,
    pub dir: bool,
    pub selected: bool,
    pub files: usize,
    pub size: u64,
}

#[derive(Debug, Serialize)]
pub struct Exported {
    pub path: String,
    pub file: String,
    /// Files referenced from Modrinth / copied into the pack.
    pub linked: usize,
    pub bundled: usize,
}

fn bad(m: impl Into<String>) -> CoreError {
    CoreError::BadArgs(m.into())
}

fn zerr(e: zip::result::ZipError) -> CoreError {
    CoreError::msg(format!("Не удалось записать сборку: {e}"))
}

fn hex(d: impl AsRef<[u8]>) -> String {
    d.as_ref().iter().map(|b| format!("{b:02x}")).collect()
}

pub fn exportable(rel: &str) -> bool {
    let fname = rel.rsplit('/').next().unwrap_or(rel);
    !(NEVER
        .iter()
        .any(|n| rel == *n || rel.starts_with(&format!("{n}/")))
        || rel.ends_with(".DS_Store")
        || (fname.starts_with("lane-") && fname.ends_with(".json"))
        || fname.starts_with(".pack-stage-"))
}

/// Exportable files under `rel` (file or folder) as `/` paths. Symlinks are skipped.
fn walk(root: &Path, rel: &str, out: &mut Vec<String>, truncated: &mut bool) {
    if !exportable(rel) {
        return;
    }
    if out.len() >= MAX_FILES {
        *truncated = true;
        return;
    }
    let Ok(m) = std::fs::symlink_metadata(root.join(rel)) else {
        return;
    };
    if m.is_file() {
        out.push(rel.to_owned());
    } else if m.is_dir() {
        let Ok(rd) = std::fs::read_dir(root.join(rel)) else {
            return;
        };
        let mut names: Vec<String> = rd
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        for n in names {
            walk(root, &format!("{rel}/{n}"), out, truncated);
        }
    }
}

/// Top-level entries of the game folder, for the export dialog.
pub fn candidates(game_dir: &Path) -> Vec<Candidate> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(game_dir) else {
        return out;
    };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let mut files = Vec::new();
        let mut trunc = false;
        walk(game_dir, &name, &mut files, &mut trunc);
        if files.is_empty() {
            continue;
        }
        let size = files
            .iter()
            .filter_map(|f| std::fs::metadata(game_dir.join(f)).ok())
            .map(|m| m.len())
            .sum();
        out.push(Candidate {
            selected: DEFAULT_SELECTED.contains(&name.as_str()),
            dir: e.file_type().map(|t| t.is_dir()).unwrap_or(false),
            files: files.len(),
            path: name,
            size,
        });
    }
    out.sort_by(|a, b| {
        b.selected
            .cmp(&a.selected)
            .then(b.dir.cmp(&a.dir))
            .then(a.path.cmp(&b.path))
    });
    out
}

pub fn dependencies(inst: &Instance) -> BTreeMap<String, String> {
    let mut d = BTreeMap::from([("minecraft".to_owned(), inst.version.clone())]);
    let key = match inst.loader.as_str() {
        "fabric" => Some("fabric-loader"),
        "quilt" => Some("quilt-loader"),
        "forge" => Some("forge"),
        "neoforge" => Some("neoforge"),
        _ => None,
    };
    if let (Some(k), false) = (key, inst.loader_version.is_empty()) {
        d.insert(k.to_owned(), inst.loader_version.clone());
    }
    d
}

fn hosted_candidate(f: &str) -> bool {
    let mut it = f.split('/');
    matches!((it.next(), it.next(), it.next()), (Some(t), Some(_), None) if HOSTED.contains(&t))
        && !f.ends_with(".disabled")
}

/// Writes `index` plus `overrides/<file>` for each bundled file to `out`.
pub fn write_pack(
    out: &Path,
    index: &Value,
    game_dir: &Path,
    bundled: &[String],
) -> Result<(), CoreError> {
    let mut tmp = out.as_os_str().to_owned();
    tmp.push(format!(".{}.part", uuid::Uuid::new_v4()));
    let tmp = PathBuf::from(tmp);
    let res = (|| {
        let mut w = zip::ZipWriter::new(std::fs::File::create(&tmp)?);
        let opts = zip::write::SimpleFileOptions::default().large_file(true);
        w.start_file("modrinth.index.json", opts).map_err(zerr)?;
        w.write_all(&serde_json::to_vec_pretty(index)?)?;
        for f in bundled {
            w.start_file(format!("overrides/{f}"), opts).map_err(zerr)?;
            std::io::copy(&mut std::fs::File::open(game_dir.join(f))?, &mut w)?;
        }
        let file = w.finish().map_err(zerr)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&tmp, out)?;
        Ok(())
    })();
    if res.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    res
}

/// Streams a file through both SHA-1 and SHA-512 without buffering huge packs in RAM.
fn hash_file_pair(path: &Path) -> std::io::Result<(String, String, u64)> {
    use std::io::Read;
    let mut f = std::fs::File::open(path)?;
    let mut h1 = Sha1::new();
    let mut h5 = Sha512::new();
    let mut buf = [0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h1.update(&buf[..n]);
        h5.update(&buf[..n]);
        total += n as u64;
    }
    Ok((hex(h1.finalize()), hex(h5.finalize()), total))
}

fn norm_side(s: &str, default: &'static str) -> &'static str {
    match s {
        "required" => "required",
        "optional" => "optional",
        "unsupported" => "unsupported",
        _ => default,
    }
}

pub async fn export(
    c: &Core,
    inst: &Instance,
    paths: &[String],
    name: &str,
    version: &str,
) -> Result<Exported, CoreError> {
    let name = name.trim();
    let version = match version.trim() {
        "" => "1.0.0",
        v => v,
    };
    if name.is_empty()
        || name.chars().count() > 64
        || version.chars().count() > 32
        || version.chars().any(char::is_control)
    {
        return Err(bad("Укажите название (до 64 символов) и версию"));
    }
    let game_dir = inst.game_dir(&c.instances_root());
    let mut rels = Vec::with_capacity(paths.len());
    for p in paths {
        let rel =
            crate::mrpack::safe_rel(p).ok_or_else(|| bad(format!("Недопустимый путь: {p}")))?;
        rels.push(rel.to_string_lossy().replace('\\', "/"));
    }
    type FileSums = HashMap<String, (String, String, u64)>;
    let gd_scan = game_dir.clone();
    let (files, sums) =
        tokio::task::spawn_blocking(move || -> Result<(Vec<String>, FileSums), CoreError> {
            let mut files = Vec::new();
            let mut truncated = false;
            for rel in &rels {
                walk(&gd_scan, rel, &mut files, &mut truncated);
            }
            if truncated {
                return Err(bad(format!(
                    "Слишком много файлов для экспорта (лимит — {MAX_FILES})"
                )));
            }
            files.sort();
            files.dedup();
            if files.is_empty() {
                return Err(bad("Выберите, что положить в сборку"));
            }
            let mut sums: HashMap<String, (String, String, u64)> = HashMap::new();
            for f in files.iter().filter(|f| hosted_candidate(f)) {
                sums.insert(f.clone(), hash_file_pair(&gd_scan.join(f))?);
            }
            Ok((files, sums))
        })
        .await
        .map_err(|e| CoreError::msg(e.to_string()))??;
    // Offline or Modrinth down: everything is bundled, the pack still works.
    let hash_list: Vec<String> = sums.values().map(|s| s.0.clone()).collect();
    let hosted = modrinth::versions_by_hash(c, &hash_list)
        .await
        .unwrap_or_default();
    // Look up real client_side / server_side metadata for hosted Modrinth projects.
    let mut proj_ids: Vec<String> = hosted.values().map(|v| v.project_id.clone()).collect();
    proj_ids.sort();
    proj_ids.dedup();
    let env_by_proj: HashMap<String, (String, String)> = if proj_ids.is_empty() {
        HashMap::new()
    } else {
        modrinth::projects(c, &proj_ids)
            .await
            .unwrap_or_default()
            .into_iter()
            .map(|p| (p.id, (p.client_side, p.server_side)))
            .collect()
    };
    let (mut linked, mut bundled) = (Vec::new(), Vec::new());
    for f in &files {
        let hit = sums.get(f).and_then(|s| {
            let v = hosted.get(&s.0)?;
            let x = v.files.iter().find(|x| {
                x.hashes.sha1.eq_ignore_ascii_case(&s.0)
                    && x.url.starts_with("https://cdn.modrinth.com/")
            })?;
            Some((s, v.project_id.as_str(), x.url.clone()))
        });
        match hit {
            Some((s, pid, url)) => {
                let (c_side, s_side) = env_by_proj
                    .get(pid)
                    .map_or(("required", "required"), |(cs, ss)| {
                        (norm_side(cs, "required"), norm_side(ss, "required"))
                    });
                linked.push(json!({
                    "path": f, "hashes": { "sha1": s.0, "sha512": s.1 },
                    "env": { "client": c_side, "server": s_side }, "downloads": [url], "fileSize": s.2,
                }));
            }
            None => bundled.push(f.clone()),
        }
    }
    let index = json!({
        "formatVersion": 1, "game": "minecraft", "versionId": version, "name": name,
        "files": linked, "dependencies": dependencies(inst),
    });
    let dir = c.data_dir.join("exports");
    std::fs::create_dir_all(&dir)?;
    let safe_ver = crate::instances::folder_base(version);
    let base = format!("{} {safe_ver}", crate::instances::folder_base(name));
    let mut out: PathBuf = dir.join(format!("{base}.mrpack"));
    for n in 2.. {
        if !out.exists() {
            break;
        }
        out = dir.join(format!("{base} ({n}).mrpack"));
    }
    let out_w = out.clone();
    let gd_w = game_dir.clone();
    let idx_w = index;
    let bundled_w = bundled.clone();
    tokio::task::spawn_blocking(move || write_pack(&out_w, &idx_w, &gd_w, &bundled_w))
        .await
        .map_err(|e| CoreError::msg(e.to_string()))??;
    Ok(Exported {
        file: out
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default(),
        path: out.to_string_lossy().into_owned(),
        linked: linked.len(),
        bundled: bundled.len(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exclusions_follow_modrinth() {
        assert!(
            exportable("mods/sodium.jar")
                && exportable("config/a.toml")
                && exportable("options.txt")
        );
        assert!(
            !exportable("essential")
                && !exportable("essential/x")
                && !exportable("mods/.connector/a")
        );
        assert!(
            !exportable("config/.DS_Store")
                && !exportable("lane-mods.json")
                && !exportable("lane-mods.json")
        );
        assert!(
            hosted_candidate("mods/a.jar")
                && !hosted_candidate("mods/a.jar.disabled")
                && !hosted_candidate("config/a/b.jar")
        );
    }

    #[test]
    fn exported_pack_imports_back() {
        let root = std::env::temp_dir().join(format!("fl-export-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(root.join("config")).unwrap();
        std::fs::write(root.join("config/a.toml"), b"x=1").unwrap();
        std::fs::write(root.join("lane-mods.json"), b"{}").unwrap();
        let mut files = Vec::new();
        let mut trunc = false;
        walk(&root, "config", &mut files, &mut trunc);
        walk(&root, "lane-mods.json", &mut files, &mut trunc);
        assert_eq!(files, ["config/a.toml"]);
        let c = candidates(&root);
        assert_eq!(
            (c.len(), c[0].path.as_str(), c[0].selected),
            (1, "config", true)
        );
        let idx = json!({ "formatVersion": 1, "game": "minecraft", "versionId": "1.0.0", "name": "T", "files": [],
            "dependencies": { "minecraft": "1.21.1", "fabric-loader": "0.16.9" } });
        let out = root.join("t.mrpack");
        write_pack(&out, &idx, &root, &files).unwrap();
        let mut z = zip::ZipArchive::new(std::fs::File::open(&out).unwrap()).unwrap();
        let plan =
            crate::mrpack::plan(crate::mrpack::read_index(&mut z).unwrap(), Path::new("")).unwrap();
        assert_eq!(
            (plan.mc.as_str(), plan.loader.as_str()),
            ("1.21.1", "fabric")
        );
        assert!(z.by_name("overrides/config/a.toml").is_ok());
        let _ = std::fs::remove_dir_all(&root);
    }
}
