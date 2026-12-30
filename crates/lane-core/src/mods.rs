//! Content of one instance — mods, resource packs and shaders. Each kind is a
//! folder (`mods/`, `resourcepacks/`, `shaderpacks/`) plus a small index that
//! remembers where each file came from (Modrinth project, version, icon).
//! A disabled file is the same file renamed to `<file>.disabled`.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use crate::{
    catalog, curseforge, game::download, modrinth, modrinth::Kind, store, Core, CoreError,
};

const OFF: &str = ".disabled";
/// Guards against dependency cycles and runaway chains.
const MAX_DEPS: usize = 32;

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Source {
    pub project_id: String,
    pub version_id: String,
    pub title: String,
    #[serde(default)]
    pub version_number: String,
    #[serde(default)]
    pub icon_url: Option<String>,
    /// Modrinth metadata for the content list (filled by `refresh_meta`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub slug: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<Author>,
    /// SPDX id of the license, empty when unknown.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub license: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub client_side: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub server_side: String,
    /// Projects this version requires.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub deps: Vec<String>,
    /// Frozen: updates skip it («Заморозить версию»).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub locked: bool,
    /// The installed version's publish date (RFC 3339).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub published: String,
}

/// Who publishes a project: an organization or the team owner.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Author {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub avatar: Option<String>,
    #[serde(default)]
    pub org: bool,
}

/// Jar file name (without `.disabled`) → where it came from.
pub type Index = BTreeMap<String, Source>;

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ModEntry {
    /// Jar file name without `.disabled`; the id used by the actions.
    pub file: String,
    pub enabled: bool,
    pub title: String,
    /// File size in bytes and when it appeared on disk (unix seconds).
    pub size: u64,
    pub added: u64,
    #[serde(flatten)]
    pub source: Option<Source>,
}

pub fn mods_dir(game_dir: &Path) -> PathBuf {
    dir(game_dir, Kind::Mod)
}

pub fn dir(game_dir: &Path, kind: Kind) -> PathBuf {
    game_dir.join(kind.folder())
}

fn index_path(game_dir: &Path, kind: Kind) -> PathBuf {
    game_dir.join(format!("lane-{}.json", kind.folder()))
}

pub fn load_index(game_dir: &Path, kind: Kind) -> Result<Index, CoreError> {
    store::load(&index_path(game_dir, kind))
}

fn save_index(game_dir: &Path, kind: Kind, idx: &Index) -> Result<(), CoreError> {
    store::save(&index_path(game_dir, kind), idx, false)
}

/// Rejects anything that is not a plain jar name inside `mods/`.
pub fn check_name(file: &str) -> Result<(), CoreError> {
    check_file(Kind::Mod, file)
}

/// Rejects anything that is not a plain file name of this kind in its folder.
pub fn check_file(kind: Kind, file: &str) -> Result<(), CoreError> {
    let ok = file.ends_with(kind.ext())
        && !file.starts_with('.')
        && !file.contains(['/', '\\', ':'])
        && !file.contains("..");
    if ok {
        Ok(())
    } else {
        Err(CoreError::BadArgs(format!("bad file name: {file}")))
    }
}

/// Accepts regular content files AND unpacked folder resourcepacks/shaderpacks.
fn check_entry(kind: Kind, file: &str, is_dir: bool) -> Result<(), CoreError> {
    if is_dir && matches!(kind, Kind::ResourcePack | Kind::Shader | Kind::Datapack) {
        let ok = !file.is_empty()
            && !file.starts_with('.')
            && !file.contains(['/', '\\', ':'])
            && !file.contains("..");
        return if ok {
            Ok(())
        } else {
            Err(CoreError::BadArgs(format!("bad folder name: {file}")))
        };
    }
    check_file(kind, file)
}

/// Checks if a content item exists on disk (either enabled or `.disabled`), accepting both
/// regular files and unpacked pack folders for resourcepacks/shaders/datapacks.
fn entry_exists_on_disk(game_dir: &Path, kind: Kind, file: &str) -> bool {
    let d = dir(game_dir, kind);
    d.join(file).exists() || d.join(format!("{file}{OFF}")).exists()
}

/// Removes orphan entries from `idx` whose files were manually deleted outside the launcher.
pub fn reconcile_index(game_dir: &Path, kind: Kind, idx: &mut Index) -> bool {
    let before = idx.len();
    idx.retain(|file, _| entry_exists_on_disk(game_dir, kind, file));
    idx.len() != before
}

pub fn list(game_dir: &Path, kind: Kind) -> Result<Vec<ModEntry>, CoreError> {
    let idx = load_index(game_dir, kind)?;
    let rd = match std::fs::read_dir(dir(game_dir, kind)) {
        Ok(rd) => rd,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e.into()),
    };
    let mut out = Vec::new();
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let (file, enabled) = match name.strip_suffix(OFF) {
            Some(f) => (f.to_owned(), false),
            None => (name, true),
        };
        let is_dir = e.file_type().is_ok_and(|t| t.is_dir());
        if is_dir {
            // Only recognize unpacked pack directories (e.g. `pack.mcmeta`, `shaders/`, `data/`).
            let valid_pack_dir = match kind {
                Kind::ResourcePack => e.path().join("pack.mcmeta").is_file(),
                Kind::Shader => e.path().join("shaders").is_dir(),
                Kind::Datapack => {
                    e.path().join("pack.mcmeta").is_file() || e.path().join("data").is_dir()
                }
                _ => false,
            };
            if !valid_pack_dir || check_entry(kind, &file, true).is_err() {
                continue;
            }
        } else if check_file(kind, &file).is_err() {
            continue;
        }
        let (size, added) = e.metadata().map_or((0, 0), |m| {
            let t = m.created().or_else(|_| m.modified()).ok();
            let secs = t
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_secs());
            (if is_dir { 0 } else { m.len() }, secs)
        });
        let source = idx.get(&file).cloned();
        let title = source.as_ref().filter(|s| !s.title.is_empty()).map_or_else(
            || file.trim_end_matches(kind.ext()).to_owned(),
            |s| s.title.clone(),
        );
        out.push(ModEntry {
            file,
            enabled,
            title,
            size,
            added,
            source,
        });
    }
    out.sort_by_key(|m| m.title.to_lowercase());
    Ok(out)
}

pub fn set_enabled(
    game_dir: &Path,
    kind: Kind,
    file: &str,
    enabled: bool,
) -> Result<(), CoreError> {
    let on = dir(game_dir, kind).join(file);
    let off = dir(game_dir, kind).join(format!("{file}{OFF}"));
    let is_dir = on.is_dir() || off.is_dir();
    check_entry(kind, file, is_dir)?;
    let (from, to) = if enabled { (off, on) } else { (on, off) };
    if from.exists() {
        std::fs::rename(from, to)?;
    } else if !to.exists() {
        return Err(CoreError::BadArgs(format!("no such file: {file}")));
    }
    Ok(())
}

/// Freezes or unfreezes the installed version of an indexed file.
pub fn set_locked(game_dir: &Path, kind: Kind, file: &str, locked: bool) -> Result<(), CoreError> {
    check_file(kind, file)?;
    let mut idx = load_index(game_dir, kind)?;
    let src = idx
        .get_mut(file)
        .ok_or_else(|| CoreError::BadArgs(format!("not from Modrinth: {file}")))?;
    src.locked = locked;
    save_index(game_dir, kind, &idx)
}

/// Full path of a content file or unpacked pack folder on disk (with `.disabled` when off).
pub fn path_of(game_dir: &Path, kind: Kind, file: &str) -> Result<PathBuf, CoreError> {
    let on = dir(game_dir, kind).join(file);
    let off = dir(game_dir, kind).join(format!("{file}{OFF}"));
    let is_dir = on.is_dir() || off.is_dir();
    check_entry(kind, file, is_dir)?;
    if on.exists() {
        Ok(on)
    } else if off.exists() {
        Ok(off)
    } else {
        Err(CoreError::BadArgs(format!("no such file: {file}")))
    }
}

pub fn remove(game_dir: &Path, kind: Kind, file: &str) -> Result<(), CoreError> {
    let on = dir(game_dir, kind).join(file);
    let off = dir(game_dir, kind).join(format!("{file}{OFF}"));
    let is_dir = on.is_dir() || off.is_dir();
    check_entry(kind, file, is_dir)?;
    for p in [on, off] {
        if p.is_dir() {
            std::fs::remove_dir_all(&p)?;
        } else {
            match std::fs::remove_file(&p) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
                _ => {}
            }
        }
    }
    let mut idx = load_index(game_dir, kind)?;
    if idx.remove(file).is_some() {
        save_index(game_dir, kind, &idx)?;
    }
    Ok(())
}

/// Where and for what an install or update goes.
#[derive(Clone, Copy)]
pub struct Target<'a> {
    pub game_dir: &'a Path,
    pub kind: Kind,
    pub mc: &'a str,
    pub loaders: &'a [&'a str],
}

/// Installs a Modrinth project into the instance: the given version, or the
/// best fit. Mods also bring their required dependencies. Already installed
/// projects are left alone. Returns the titles of what was added.
pub async fn install(
    core: &Core,
    t: Target<'_>,
    project_id: &str,
    version_id: Option<&str>,
) -> Result<Vec<String>, CoreError> {
    let (game_dir, kind, mc) = (t.game_dir, t.kind, t.mc);
    // Prune orphan index entries for manually deleted files so they never block reinstallation.
    let mut have: Vec<String> = {
        let mut idx = load_index(game_dir, kind)?;
        if reconcile_index(game_dir, kind, &mut idx) {
            let _g = core.state_lock.lock().await;
            let mut cur = load_index(game_dir, kind)?;
            if reconcile_index(game_dir, kind, &mut cur) {
                let _ = save_index(game_dir, kind, &cur);
            }
            cur.values().map(|s| s.project_id.clone()).collect()
        } else {
            idx.values().map(|s| s.project_id.clone()).collect()
        }
    };
    let mut queue = vec![project_id.to_owned()];
    let mut added = Vec::new();
    while let Some(id) = queue.pop() {
        if have.contains(&id) {
            continue;
        }
        if added.len() >= MAX_DEPS {
            return Err(CoreError::msg("too many dependencies"));
        }
        let want_explicit = version_id.filter(|_| id == project_id);
        let (project, chosen_opt, versions_for_err) = if let Some(want) = want_explicit {
            let (p, v) = futures_util::future::try_join(
                catalog::project(core, &id),
                catalog::version(core, &id, want),
            )
            .await?;
            let ok = v.primary_file().is_some();
            (p, ok.then_some(v.clone()), vec![v])
        } else {
            let (p, versions) = futures_util::future::try_join(
                catalog::project(core, &id),
                catalog::versions(core, &id, mc, t.loaders),
            )
            .await?;
            let c = modrinth::pick(&versions, mc, t.loaders).cloned();
            (p, c, versions)
        };
        let v = match chosen_opt {
            Some(v) => v,
            None => {
                let blocked_ver = if curseforge::is_cf(&id) {
                    versions_for_err.iter().find(|v| {
                        v.files.is_empty()
                            && (want_explicit.is_some() || v.game_versions.iter().any(|g| g == mc))
                    })
                } else {
                    None
                };
                if let Some(bv) = blocked_ver {
                    // Record the blocked CurseForge file into `lane-blocked.json` so the user
                    // can resolve it cleanly through the existing `FBlocked` browser/Downloads flow.
                    if let Ok(Some(entry)) =
                        curseforge::blocked_entry(core, kind, &id, &bv.id).await
                    {
                        let _g = core.state_lock.lock().await;
                        let mut list = crate::blocked::load(game_dir).unwrap_or_default();
                        if !list.iter().any(|x| x.rel == entry.rel) {
                            list.push(entry);
                            let _ = crate::blocked::save(game_dir, &list);
                        }
                    }
                    return Err(CoreError::msg(format!(
                        "{}: автор разрешает скачивать его только с сайта CurseForge (добавлен в список «Докачать»)",
                        project.title
                    )));
                }
                return Err(CoreError::msg(format!(
                    "{}: нет подходящей версии для {mc}",
                    project.title
                )));
            }
        };
        let f = v.primary_file().expect("chosen versions have files");
        // A dependency already present from the other catalog (same title or file) is not doubled.
        if id != project_id {
            let mut cur = load_index(game_dir, kind)?;
            reconcile_index(game_dir, kind, &mut cur);
            let dup = cur.contains_key(&f.filename)
                || cur
                    .values()
                    .any(|s| s.title.eq_ignore_ascii_case(&project.title));
            if dup {
                have.push(project.id.clone());
                have.push(id);
                continue;
            }
        }
        let bytes = fetch_checked(core, kind, f).await?;
        let _g = core.state_lock.lock().await;
        let mut idx = load_index(game_dir, kind)?;
        download::write_atomic(&dir(game_dir, kind).join(&f.filename), &bytes)?;
        idx.insert(
            f.filename.clone(),
            Source {
                project_id: project.id.clone(),
                version_id: v.id.clone(),
                title: project.title.clone(),
                version_number: v.version_number.clone(),
                icon_url: project.icon_url.clone(),
                slug: project.slug.clone(),
                license: project
                    .license
                    .as_ref()
                    .map(|l| l.id.clone())
                    .unwrap_or_default(),
                client_side: project.client_side.clone(),
                server_side: project.server_side.clone(),
                deps: v.required().map(str::to_owned).collect(),
                published: v.date_published.clone(),
                ..Default::default()
            },
        );
        save_index(game_dir, kind, &idx)?;
        drop(_g);
        have.push(project.id.clone());
        have.push(id);
        added.push(project.title);
        // A shader's "dependency" is the shader mod itself; that is the user's call.
        if kind == Kind::Mod {
            queue.extend(v.required().map(str::to_owned));
        }
    }
    Ok(added)
}

/// Records the Modrinth origin of jars that arrived another way (a modpack),
/// so they get titles, icons and updates. `files` is (jar name, sha1);
/// jars Modrinth does not know stay unindexed.
pub async fn index_known(
    core: &Core,
    game_dir: &Path,
    files: &[(String, String)],
) -> Result<(), CoreError> {
    let hashes: Vec<String> = files.iter().map(|f| f.1.clone()).collect();
    let by_hash = modrinth::versions_by_hash(core, &hashes).await?;
    let mut ids: Vec<String> = by_hash.values().map(|v| v.project_id.clone()).collect();
    ids.sort();
    ids.dedup();
    let projects = modrinth::projects(core, &ids).await?;
    let _g = core.state_lock.lock().await;
    let mut idx = load_index(game_dir, Kind::Mod)?;
    for (file, h) in files {
        let Some(v) = by_hash.get(h) else { continue };
        let Some(p) = projects.iter().find(|p| p.id == v.project_id) else {
            continue;
        };
        idx.insert(
            file.clone(),
            Source {
                project_id: p.id.clone(),
                version_id: v.id.clone(),
                title: p.title.clone(),
                version_number: v.version_number.clone(),
                icon_url: p.icon_url.clone(),
                ..Default::default()
            },
        );
    }
    save_index(game_dir, Kind::Mod, &idx)
}

/// Downloads a version file, refusing bad names and checksum mismatches (SHA-1 and/or SHA-512).
async fn fetch_checked(
    core: &Core,
    kind: Kind,
    f: &modrinth::VersionFile,
) -> Result<Vec<u8>, CoreError> {
    use sha2::{Digest as _, Sha512};
    check_file(kind, &f.filename)?;
    let bytes = core
        .http_stream()
        .get(&f.url)
        .send()
        .await?
        .error_for_status()?
        .bytes()
        .await?;
    if !f.hashes.sha1.is_empty() && !download::sha1_hex(&bytes).eq_ignore_ascii_case(&f.hashes.sha1)
    {
        return Err(CoreError::msg(format!("checksum mismatch: {}", f.filename)));
    }
    if !f.hashes.sha512.is_empty() {
        let h512: String = Sha512::digest(&bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        if !h512.eq_ignore_ascii_case(&f.hashes.sha512) {
            return Err(CoreError::msg(format!("checksum mismatch: {}", f.filename)));
        }
    }
    Ok(bytes.to_vec())
}

/// A newer version available for an installed mod.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Update {
    pub file: String,
    pub title: String,
    pub version_id: String,
    pub version_number: String,
}

/// Where to move from `current` (the installed version and file hash): the
/// newest release, else the newest of any type. Never offers a beta over a
/// release, and nothing when the installed file already is the newest.
pub fn choose_update<'a>(
    current: &str,
    hash: &str,
    any: Option<&'a modrinth::Version>,
    release: Option<&'a modrinth::Version>,
) -> Option<&'a modrinth::Version> {
    choose_update_dated(current, hash, "", any, release)
}

/// Like [`choose_update`], also refusing to downgrade to an older `release` when the user
/// intentionally installed a newer build (compared by RFC 3339 `date_published`).
pub fn choose_update_dated<'a>(
    current: &str,
    hash: &str,
    current_published: &str,
    any: Option<&'a modrinth::Version>,
    release: Option<&'a modrinth::Version>,
) -> Option<&'a modrinth::Version> {
    let same = |v: &modrinth::Version| {
        v.id == current
            || v.primary_file().is_some_and(|f| {
                !f.hashes.sha1.is_empty() && f.hashes.sha1.eq_ignore_ascii_case(hash)
            })
    };
    if any.is_some_and(same) {
        return None;
    }
    let not_older = |v: &&modrinth::Version| {
        current_published.is_empty()
            || v.date_published.is_empty()
            || v.date_published.as_str() >= current_published
    };
    release
        .filter(not_older)
        .or(any.filter(not_older))
        .filter(|v| !same(v) && v.primary_file().is_some())
}

/// Indexed mods as (file id, path on disk incl. `.disabled`, sha1).
async fn hashed(game_dir: &Path, kind: Kind) -> Result<Vec<(String, PathBuf, String)>, CoreError> {
    let entries = list(game_dir, kind)?;
    let dir = dir(game_dir, kind);
    tokio::task::spawn_blocking(move || {
        entries
            .into_iter()
            .filter(|m| m.source.is_some())
            .map(|m| {
                let name = if m.enabled {
                    m.file.clone()
                } else {
                    format!("{}{OFF}", m.file)
                };
                let path = dir.join(name);
                let sha1 = download::sha1_hex(&std::fs::read(&path)?);
                Ok((m.file, path, sha1))
            })
            .collect::<Result<Vec<_>, CoreError>>()
    })
    .await
    .map_err(|e| CoreError::msg(e.to_string()))?
}

/// Mods with a newer fitting version: (file id, path, new version).
async fn pending(
    core: &Core,
    t: Target<'_>,
) -> Result<Vec<(String, PathBuf, modrinth::Version)>, CoreError> {
    let mut idx = load_index(t.game_dir, t.kind)?;
    reconcile_index(t.game_dir, t.kind, &mut idx);
    let files = hashed(t.game_dir, t.kind).await?;
    let is_cf = |f: &str| idx.get(f).is_some_and(|s| curseforge::is_cf(&s.project_id));
    let hashes: Vec<String> = files
        .iter()
        .filter(|f| !is_cf(&f.0))
        .map(|f| f.2.clone())
        .collect();
    let (any, rel) = futures_util::future::try_join(
        modrinth::latest_by_hash(core, &hashes, t.mc, t.loaders, false),
        modrinth::latest_by_hash(core, &hashes, t.mc, t.loaders, true),
    )
    .await?;
    let cf_new = cf_latest(core, t, &idx, &files).await;
    let mut out = Vec::new();
    for (file, path, h) in files {
        let Some(src) = idx.get(&file) else { continue };
        if src.locked {
            continue;
        }
        let pick = if curseforge::is_cf(&src.project_id) {
            cf_new.get(&src.project_id).and_then(|(a, r)| {
                choose_update_dated(&src.version_id, &h, &src.published, a.as_ref(), r.as_ref())
            })
        } else {
            choose_update_dated(
                &src.version_id,
                &h,
                &src.published,
                any.get(&h),
                rel.get(&h),
            )
        };
        if let Some(v) = pick {
            if v.project_id == src.project_id {
                out.push((file, path, v.clone()));
            }
        }
    }
    Ok(out)
}

type Newest = (Option<modrinth::Version>, Option<modrinth::Version>);

/// For each CurseForge project in the index: its newest fitting file and newest
/// fitting release. A project that fails to load just gets no update offered.
async fn cf_latest(
    core: &Core,
    t: Target<'_>,
    idx: &Index,
    files: &[(String, PathBuf, String)],
) -> std::collections::HashMap<String, Newest> {
    let mut ids: Vec<String> = files
        .iter()
        .filter_map(|f| idx.get(&f.0))
        .map(|s| s.project_id.clone())
        .filter(|p| curseforge::is_cf(p))
        .collect();
    ids.sort();
    ids.dedup();
    let mut out = std::collections::HashMap::new();
    let fits = |v: &modrinth::Version| {
        v.game_versions.iter().any(|g| g == t.mc)
            && v.loaders.iter().any(|l| t.loaders.contains(&l.as_str()))
            && v.primary_file().is_some()
    };
    for chunk in ids.chunks(8) {
        let got = futures_util::future::join_all(
            chunk
                .iter()
                .map(|id| catalog::versions(core, id, t.mc, t.loaders)),
        )
        .await;
        for (id, r) in chunk.iter().zip(got) {
            let Ok(vs) = r else { continue };
            let any = vs.iter().find(|v| fits(v)).cloned();
            let rel = vs
                .iter()
                .find(|v| v.version_type == "release" && fits(v))
                .cloned();
            out.insert(id.clone(), (any, rel));
        }
    }
    out
}

/// Puts version `v` in place of `file`: the new file is written before the
/// old one goes, a disabled file stays disabled. `None` when another indexed
/// file already uses the new name. Returns the title.
async fn replace(
    core: &Core,
    t: Target<'_>,
    file: &str,
    old_path: &Path,
    v: &modrinth::Version,
) -> Result<Option<String>, CoreError> {
    let f = v
        .primary_file()
        .ok_or_else(|| CoreError::msg("у версии нет файла"))?;
    let new_name = f.filename.clone();
    if new_name != file && load_index(t.game_dir, t.kind)?.contains_key(&new_name) {
        return Ok(None);
    }
    let disabled = old_path.to_string_lossy().ends_with(OFF);
    let bytes = fetch_checked(core, t.kind, f).await?;
    let on_disk = if disabled {
        format!("{new_name}{OFF}")
    } else {
        new_name.clone()
    };
    let new_path = dir(t.game_dir, t.kind).join(on_disk);
    let _g = core.state_lock.lock().await;
    let mut idx = load_index(t.game_dir, t.kind)?;
    if new_name != file && idx.contains_key(&new_name) {
        return Ok(None);
    }
    let Some(mut src) = idx.remove(file) else {
        return Ok(None);
    };
    download::write_atomic(&new_path, &bytes)?;
    if new_path != old_path {
        std::fs::remove_file(old_path)?;
    }
    src.version_id = v.id.clone();
    src.version_number = v.version_number.clone();
    src.published = v.date_published.clone();
    src.deps = v.required().map(str::to_owned).collect();
    let title = src.title.clone();
    idx.insert(new_name, src);
    save_index(t.game_dir, t.kind, &idx)?;
    Ok(Some(title))
}

/// A project version for «Сменить версию», with whether it fits the instance.
#[derive(Debug, Clone, Serialize)]
pub struct Choice {
    #[serde(flatten)]
    pub version: modrinth::Version,
    pub compatible: bool,
}

/// Every version of the project behind `file`, newest first.
pub async fn versions_for(
    core: &Core,
    t: Target<'_>,
    file: &str,
) -> Result<Vec<Choice>, CoreError> {
    check_file(t.kind, file)?;
    let idx = load_index(t.game_dir, t.kind)?;
    let src = idx
        .get(file)
        .ok_or_else(|| CoreError::BadArgs(format!("not from Modrinth: {file}")))?;
    let all = catalog::project_versions(core, &src.project_id).await?;
    Ok(all
        .into_iter()
        .filter(|v| v.primary_file().is_some())
        .map(|v| {
            let compatible = v.game_versions.iter().any(|g| g == t.mc)
                && v.loaders.iter().any(|l| t.loaders.contains(&l.as_str()));
            Choice {
                version: v,
                compatible,
            }
        })
        .collect())
}

/// Switches `file` to another version of the same project (up or down).
pub async fn switch(
    core: &Core,
    t: Target<'_>,
    file: &str,
    version_id: &str,
) -> Result<String, CoreError> {
    check_file(t.kind, file)?;
    let idx = load_index(t.game_dir, t.kind)?;
    let project = idx
        .get(file)
        .map(|s| s.project_id.clone())
        .ok_or_else(|| CoreError::BadArgs(format!("not from Modrinth: {file}")))?;
    let v = catalog::version(core, &project, version_id).await?;
    if v.project_id != project {
        return Err(CoreError::BadArgs("version of another project".into()));
    }
    let old = path_of(t.game_dir, t.kind, file)?;
    replace(core, t, file, &old, &v)
        .await?
        .ok_or_else(|| CoreError::msg(format!("{} уже установлен", v.version_number)))
}

/// Copies files the user picked into the kind's folder; names that do not
/// fit the kind are skipped. Returns the names added.
pub fn add_files(game_dir: &Path, kind: Kind, paths: &[PathBuf]) -> Result<Vec<String>, CoreError> {
    let d = dir(game_dir, kind);
    std::fs::create_dir_all(&d)?;
    let mut out = Vec::new();
    for p in paths {
        let Some(name) = p.file_name().map(|n| n.to_string_lossy().into_owned()) else {
            continue;
        };
        if check_file(kind, &name).is_err() || !p.is_file() {
            continue;
        }
        std::fs::copy(p, d.join(&name))?;
        out.push(name);
    }
    Ok(out)
}

/// Fills what the content list shows: files that arrived another way are
/// identified on Modrinth by hash; slug, author, license, sides, required
/// projects and the publish date are added where missing. Returns the list.
pub async fn refresh_meta(
    core: &Core,
    game_dir: &Path,
    kind: Kind,
) -> Result<Vec<ModEntry>, CoreError> {
    let entries = list(game_dir, kind)?;
    let mut idx = load_index(game_dir, kind)?;
    let d = dir(game_dir, kind);
    let unknown: Vec<(String, PathBuf)> = entries
        .iter()
        .filter(|m| m.source.is_none())
        .map(|m| {
            let n = if m.enabled {
                m.file.clone()
            } else {
                format!("{}{OFF}", m.file)
            };
            (m.file.clone(), d.join(n))
        })
        .collect();
    if !unknown.is_empty() {
        let cf_ready = curseforge::available_for(core);
        let hashed = tokio::task::spawn_blocking(move || {
            unknown
                .into_iter()
                .filter_map(|(f, p)| {
                    if !p.is_file() {
                        return None;
                    }
                    let b = std::fs::read(&p).ok()?;
                    let sha1 = download::sha1_hex(&b);
                    let fp = cf_ready.then(|| curseforge::murmur2(&b));
                    Some((f, sha1, fp))
                })
                .collect::<Vec<_>>()
        })
        .await
        .map_err(|e| CoreError::msg(e.to_string()))?;
        let hashes: Vec<String> = hashed.iter().map(|h| h.1.clone()).collect();
        let by_hash = modrinth::versions_by_hash(core, &hashes)
            .await
            .unwrap_or_default();
        let mut cf_unmatched = Vec::new();
        for (file, h, fp) in &hashed {
            if let Some(v) = by_hash.get(h) {
                idx.insert(
                    file.clone(),
                    Source {
                        project_id: v.project_id.clone(),
                        version_id: v.id.clone(),
                        version_number: v.version_number.clone(),
                        deps: v.required().map(str::to_owned).collect(),
                        published: v.date_published.clone(),
                        ..Default::default()
                    },
                );
            } else if let Some(print) = fp {
                cf_unmatched.push((file.clone(), *print));
            }
        }
        // Fallback: identify CurseForge files via Murmur2 fingerprint API.
        if !cf_unmatched.is_empty() && cf_ready {
            let prints: Vec<u32> = cf_unmatched.iter().map(|(_, p)| *p).collect();
            if let Ok(by_fp) = curseforge::fingerprints(core, &prints).await {
                for (file, fp) in cf_unmatched {
                    let Some(cf_file) = by_fp.get(&fp) else {
                        continue;
                    };
                    let v = curseforge::to_version(cf_file.clone());
                    let deps: Vec<String> = v.required().map(str::to_owned).collect();
                    idx.insert(
                        file,
                        Source {
                            project_id: v.project_id,
                            version_id: v.id,
                            version_number: v.version_number,
                            deps,
                            published: v.date_published,
                            ..Default::default()
                        },
                    );
                }
            }
        }
    }
    fill_projects(core, &mut idx).await?;
    let vids: Vec<String> = idx
        .values()
        .filter(|s| {
            s.published.is_empty() && !s.version_id.is_empty() && !curseforge::is_cf(&s.version_id)
        })
        .map(|s| s.version_id.clone())
        .collect();
    if !vids.is_empty() {
        for v in modrinth::versions_by_ids(core, &vids).await? {
            for s in idx.values_mut().filter(|s| s.version_id == v.id) {
                s.deps = v.required().map(str::to_owned).collect();
                s.published = v.date_published.clone();
            }
        }
    }
    // Re-read under `state_lock` so concurrent `install`/`lock`/`remove`/`switch` edits are preserved.
    let _g = core.state_lock.lock().await;
    let mut cur = load_index(game_dir, kind)?;
    reconcile_index(game_dir, kind, &mut cur);
    let folder = dir(game_dir, kind);
    for (file, fresh) in idx {
        if let Some(existing) = cur.get_mut(&file) {
            if existing.project_id == fresh.project_id {
                if existing.slug.is_empty() {
                    existing.slug = fresh.slug;
                }
                if existing.title.is_empty() {
                    existing.title = fresh.title;
                }
                if existing.icon_url.is_none() {
                    existing.icon_url = fresh.icon_url;
                }
                if existing.license.is_empty() {
                    existing.license = fresh.license;
                }
                if existing.client_side.is_empty() {
                    existing.client_side = fresh.client_side;
                }
                if existing.server_side.is_empty() {
                    existing.server_side = fresh.server_side;
                }
                if existing.author.is_none() {
                    existing.author = fresh.author;
                }
                if existing.version_id == fresh.version_id {
                    if existing.deps.is_empty() {
                        existing.deps = fresh.deps;
                    }
                    if existing.published.is_empty() {
                        existing.published = fresh.published;
                    }
                }
            }
        } else if folder.join(&file).exists() || folder.join(format!("{file}{OFF}")).exists() {
            cur.insert(file, fresh);
        }
    }
    save_index(game_dir, kind, &cur)?;
    drop(_g);
    list(game_dir, kind)
}

async fn fill_projects(core: &Core, idx: &mut Index) -> Result<(), CoreError> {
    let mut need: Vec<String> = idx
        .values()
        .filter(|s| s.slug.is_empty() || s.author.is_none() || s.title.is_empty())
        .map(|s| s.project_id.clone())
        .collect();
    need.sort();
    need.dedup();
    let (cf_need, need): (Vec<String>, Vec<String>) =
        need.into_iter().partition(|id| curseforge::is_cf(id));
    if !cf_need.is_empty() {
        fill_cf(core, idx, &cf_need).await;
    }
    if need.is_empty() {
        return Ok(());
    }
    let projects = modrinth::projects(core, &need).await?;
    let team_ids: Vec<String> = projects
        .iter()
        .filter(|p| p.organization.is_none() && !p.team.is_empty())
        .map(|p| p.team.clone())
        .collect();
    let org_ids: Vec<String> = projects
        .iter()
        .filter_map(|p| p.organization.clone())
        .collect();
    // Authors are a nicety: the list still works when these fail.
    let teams = modrinth::teams(core, &team_ids).await.unwrap_or_default();
    let orgs = modrinth::organizations(core, &org_ids)
        .await
        .unwrap_or_default();
    for p in &projects {
        let author = match &p.organization {
            Some(o) => orgs.iter().find(|x| &x.id == o).map(|x| Author {
                id: x.id.clone(),
                name: x.name.clone(),
                avatar: x.icon_url.clone(),
                org: true,
            }),
            None => teams
                .iter()
                .find(|t| t.first().is_some_and(|m| m.team_id == p.team))
                .and_then(|t| modrinth::owner_of(t))
                .map(|u| Author {
                    id: u.id.clone(),
                    name: u.username.clone(),
                    avatar: u.avatar_url.clone(),
                    org: false,
                }),
        };
        for s in idx.values_mut().filter(|s| s.project_id == p.id) {
            s.slug = p.slug.clone();
            if s.title.is_empty() {
                s.title = p.title.clone();
            }
            if s.icon_url.is_none() {
                s.icon_url = p.icon_url.clone();
            }
            s.license = p.license.as_ref().map(|l| l.id.clone()).unwrap_or_default();
            s.client_side = p.client_side.clone();
            s.server_side = p.server_side.clone();
            if author.is_some() {
                s.author = author.clone();
            }
        }
    }
    Ok(())
}

/// Title, slug, icon and author of CurseForge entries. Best effort: without a key
/// or network the list simply keeps what it has.
async fn fill_cf(core: &Core, idx: &mut Index, ids: &[String]) {
    let nums: Vec<u64> = ids.iter().filter_map(|i| curseforge::num(i)).collect();
    let Ok(ms) = curseforge::mods(core, &nums).await else {
        return;
    };
    for m in &ms {
        let id = curseforge::cid(m.id);
        for s in idx.values_mut().filter(|s| s.project_id == id) {
            s.slug = m.slug.clone();
            if s.title.is_empty() {
                s.title = m.name.clone();
            }
            if s.icon_url.is_none() {
                s.icon_url = curseforge::icon(m);
            }
            if s.author.is_none() {
                s.author = curseforge::author(m);
            }
        }
    }
}

/// Records where files a pack brought came from. `entries` are (path in the
/// instance, origin); files not on disk (or not content) are skipped.
pub fn index_sources(game_dir: &Path, entries: &[(String, Source)]) -> Result<(), CoreError> {
    for kind in [Kind::Mod, Kind::ResourcePack, Kind::Shader] {
        let folder = kind.folder();
        let mine: Vec<(&str, &Source)> = entries
            .iter()
            .filter_map(|(p, s)| p.strip_prefix(folder)?.strip_prefix('/').map(|f| (f, s)))
            .collect();
        if mine.is_empty() {
            continue;
        }
        let d = dir(game_dir, kind);
        let mut idx = load_index(game_dir, kind)?;
        for (f, s) in mine {
            if check_file(kind, f).is_err() {
                continue;
            }
            if d.join(f).exists() || d.join(format!("{f}{OFF}")).exists() {
                idx.insert(f.to_owned(), s.clone());
            }
        }
        save_index(game_dir, kind, &idx)?;
    }
    Ok(())
}

/// Updates one mod (`only`), a selected batch (`batch`), or all mods with updates.
/// A disabled mod stays disabled. Hashes are computed once per batch instead of O(N²).
pub async fn apply_updates(
    core: &Core,
    t: Target<'_>,
    only: Option<&str>,
) -> Result<Vec<String>, CoreError> {
    let filter: Option<Vec<String>> = only.map(|f| vec![f.to_owned()]);
    apply_updates_batch(core, t, filter.as_deref()).await
}

pub async fn apply_updates_batch(
    core: &Core,
    t: Target<'_>,
    only: Option<&[String]>,
) -> Result<Vec<String>, CoreError> {
    let kind = t.kind;
    if let Some(fs) = only {
        for f in fs {
            check_file(kind, f)?;
        }
    }
    let mut todo = pending(core, t).await?;
    if let Some(fs) = only {
        todo.retain(|(file, ..)| fs.iter().any(|x| x == file));
    }
    let mut done = Vec::new();
    for (file, old_path, v) in todo {
        if let Some(title) = replace(core, t, &file, &old_path, &v).await? {
            done.push(title);
        }
    }
    Ok(done)
}

pub async fn updates(core: &Core, t: Target<'_>) -> Result<Vec<Update>, CoreError> {
    let idx = load_index(t.game_dir, t.kind)?;
    Ok(pending(core, t)
        .await?
        .into_iter()
        .map(|(file, _, v)| Update {
            title: idx.get(&file).map(|s| s.title.clone()).unwrap_or_default(),
            file,
            version_id: v.id,
            version_number: v.version_number,
        })
        .collect())
}
#[cfg(test)]
mod tests {
    use super::*;

    fn tmp() -> PathBuf {
        let d = std::env::temp_dir().join(format!("fl-mods-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(mods_dir(&d)).unwrap();
        d
    }

    #[test]
    fn names_outside_mods_are_rejected() {
        for bad in [
            "../x.jar",
            "a/b.jar",
            "a\\b.jar",
            "x.txt",
            ".hidden.jar",
            "C:x.jar",
        ] {
            assert!(check_name(bad).is_err(), "{bad}");
        }
        assert!(check_name("fabric-api-0.119.4+1.21.4.jar").is_ok());
    }

    #[test]
    fn list_toggle_remove() {
        let d = tmp();
        std::fs::write(mods_dir(&d).join("sodium.jar"), b"a").unwrap();
        std::fs::write(mods_dir(&d).join("zoom.jar.disabled"), b"b").unwrap();
        std::fs::write(mods_dir(&d).join("notes.txt"), b"c").unwrap();
        let mut idx = Index::new();
        idx.insert(
            "sodium.jar".into(),
            Source {
                project_id: "AANobbMI".into(),
                title: "Sodium".into(),
                ..Default::default()
            },
        );
        save_index(&d, Kind::Mod, &idx).unwrap();
        assert!(
            d.join("lane-mods.json").exists(),
            "mods keep their index name"
        );

        let l = list(&d, Kind::Mod).unwrap();
        assert_eq!(l.len(), 2);
        assert_eq!((l[0].title.as_str(), l[0].enabled), ("Sodium", true));
        assert_eq!((l[1].file.as_str(), l[1].enabled), ("zoom.jar", false));

        set_enabled(&d, Kind::Mod, "sodium.jar", false).unwrap();
        set_enabled(&d, Kind::Mod, "sodium.jar", false).unwrap(); // idempotent
        assert!(mods_dir(&d).join("sodium.jar.disabled").exists());
        set_enabled(&d, Kind::Mod, "zoom.jar", true).unwrap();
        assert!(mods_dir(&d).join("zoom.jar").exists());
        assert!(set_enabled(&d, Kind::Mod, "missing.jar", true).is_err());

        remove(&d, Kind::Mod, "sodium.jar").unwrap();
        assert!(!mods_dir(&d).join("sodium.jar.disabled").exists());
        assert!(load_index(&d, Kind::Mod).unwrap().is_empty());
        assert_eq!(list(&d, Kind::Mod).unwrap().len(), 1);
        std::fs::remove_dir_all(d).unwrap();
    }

    fn ver(id: &str, ty: &str, sha1: &str) -> modrinth::Version {
        serde_json::from_value(serde_json::json!({
            "id": id, "project_id": "p", "version_number": id, "version_type": ty,
            "files": [{ "url": "u", "filename": format!("{id}.jar"), "primary": true,
                        "hashes": { "sha1": sha1 } }]
        }))
        .unwrap()
    }

    #[test]
    fn update_choice() {
        let (rel, beta, cur) = (
            ver("rel", "release", "aa"),
            ver("beta", "beta", "bb"),
            ver("cur", "release", "cc"),
        );
        // Newer release wins over a newer beta.
        assert_eq!(
            choose_update("cur", "cc", Some(&beta), Some(&rel))
                .unwrap()
                .id,
            "rel"
        );
        // Only betas exist: offer the beta.
        assert_eq!(
            choose_update("cur", "cc", Some(&beta), None).unwrap().id,
            "beta"
        );
        // Already newest (by id or by hash): nothing.
        assert!(choose_update("cur", "cc", Some(&cur), Some(&cur)).is_none());
        assert!(choose_update("old-id", "cc", Some(&cur), None).is_none());
        // Installed a beta that is newer than the newest release: no downgrade.
        assert!(choose_update("beta", "bb", Some(&beta), Some(&rel)).is_none());
        assert!(choose_update("cur", "cc", None, None).is_none());
    }

    #[test]
    fn missing_mods_dir_is_empty_list() {
        let d = std::env::temp_dir().join(format!("fl-mods-{}", uuid::Uuid::new_v4()));
        assert!(list(&d, Kind::Mod).unwrap().is_empty());
    }

    #[test]
    fn packs_live_in_their_own_folders() {
        let d = tmp();
        let rp = dir(&d, Kind::ResourcePack);
        std::fs::create_dir_all(&rp).unwrap();
        std::fs::write(rp.join("Faithful.zip"), b"a").unwrap();
        std::fs::write(rp.join("x.jar"), b"b").unwrap();
        std::fs::write(mods_dir(&d).join("sodium.jar"), b"c").unwrap();
        let l = list(&d, Kind::ResourcePack).unwrap();
        assert_eq!(l.len(), 1);
        assert_eq!(
            (l[0].file.as_str(), l[0].title.as_str()),
            ("Faithful.zip", "Faithful")
        );
        set_enabled(&d, Kind::ResourcePack, "Faithful.zip", false).unwrap();
        assert!(rp.join("Faithful.zip.disabled").exists());
        assert!(set_enabled(&d, Kind::ResourcePack, "sodium.jar", false).is_err());
        assert!(list(&d, Kind::Shader).unwrap().is_empty());
        remove(&d, Kind::ResourcePack, "Faithful.zip").unwrap();
        assert!(list(&d, Kind::ResourcePack).unwrap().is_empty());
        std::fs::remove_dir_all(d).unwrap();
    }
}
