//! Forge and NeoForge. Both ship an installer jar with `version.json` (a
//! child version merged onto vanilla, like Fabric) and `install_profile.json`
//! (extra libraries plus processors that patch the vanilla client jar).

use std::{
    collections::HashMap,
    fs,
    io::{Cursor, Read, Seek},
    path::{Path, PathBuf},
    sync::Arc,
};

use serde::Deserialize;
use serde_json::Value;

use super::{
    download::{self, Progress, Task},
    install::Layout,
    java,
    loader::get,
    version::{maven_path, Library, VersionJson},
};
use crate::{instances::Instance, Core, CoreError};

const FORGE_MAVEN: &str = "https://maven.minecraftforge.net/";
const FORGE_PROMOS: &str =
    "https://files.minecraftforge.net/net/minecraftforge/forge/promotions_slim.json";
const NEO_MAVEN: &str = "https://maven.neoforged.net/releases/";

fn err(e: impl std::fmt::Display) -> CoreError {
    CoreError::msg(e.to_string())
}

/// Recommended (else latest) Forge, or the newest stable NeoForge (including 1.20.1 `net.neoforged:forge`).
pub async fn latest(core: &Core, loader: &str, mc: &str) -> Result<String, CoreError> {
    let found = if loader == "forge" {
        let p: Value = serde_json::from_slice(&get(core, FORGE_PROMOS).await?)?;
        let promo = ["recommended", "latest"]
            .iter()
            .find_map(|k| p["promos"][format!("{mc}-{k}")].as_str().map(str::to_owned));
        // Legacy Forge (1.7.10, 1.8.9, etc.) may require a branch suffix (`-1.8.9`) present in maven-metadata.xml.
        match promo {
            Some(ver) => {
                if let Ok(all) = versions(core, "forge", mc).await {
                    let suffixed = format!("{ver}-{mc}");
                    if all.iter().any(|x| x == &suffixed) {
                        Some(suffixed)
                    } else {
                        Some(ver)
                    }
                } else {
                    Some(ver)
                }
            }
            None => None,
        }
    } else if mc == "1.20.1" {
        let url = format!("{NEO_MAVEN}net/neoforged/forge/maven-metadata.xml");
        let xml = String::from_utf8_lossy(&get(core, &url).await?).into_owned();
        let all: Vec<String> = xml
            .split("<version>")
            .skip(1)
            .filter_map(|s| s.split('<').next())
            .filter(|v| v.starts_with("1.20.1-"))
            .map(str::to_owned)
            .collect();
        all.iter()
            .filter(|v| !v.contains("beta") && !v.contains("alpha"))
            .max_by_key(|v| super::loader::ver_key(v))
            .or_else(|| all.iter().max_by_key(|v| super::loader::ver_key(v)))
            .cloned()
    } else {
        let url = format!("{NEO_MAVEN}net/neoforged/neoforge/maven-metadata.xml");
        pick_neoforge(&String::from_utf8_lossy(&get(core, &url).await?), mc)
    };
    found.ok_or_else(|| err(format!("{loader} is not available for {mc}")))
}

/// Every Forge / NeoForge build for a game version (unsorted).
pub async fn versions(core: &Core, loader: &str, mc: &str) -> Result<Vec<String>, CoreError> {
    let (url, prefix, strip_prefix) = if loader == "forge" {
        (
            format!("{FORGE_MAVEN}net/minecraftforge/forge/maven-metadata.xml"),
            format!("{mc}-"),
            true,
        )
    } else if mc == "1.20.1" {
        (
            format!("{NEO_MAVEN}net/neoforged/forge/maven-metadata.xml"),
            "1.20.1-".to_owned(),
            false,
        )
    } else {
        let pre = neo_prefix(mc).unwrap_or_else(|| "-".into());
        (
            format!("{NEO_MAVEN}net/neoforged/neoforge/maven-metadata.xml"),
            pre,
            false,
        )
    };
    let xml = String::from_utf8_lossy(&get(core, &url).await?).into_owned();
    Ok(xml
        .split("<version>")
        .skip(1)
        .filter_map(|s| s.split('<').next())
        .filter(|v| v.starts_with(&prefix))
        .map(|v| {
            if strip_prefix {
                v[prefix.len()..].to_owned()
            } else {
                v.to_owned()
            }
        })
        .collect())
}

/// NeoForge versions follow the game: MC 1.21.4 → `21.4.x`, MC 1.21 →
/// `21.0.x`; from the year-based releases on all three numbers are kept:
/// MC 26.1 → `26.1.0.x`, MC 26.1.2 → `26.1.2.x`.
pub fn neo_prefix(mc: &str) -> Option<String> {
    let p: Vec<&str> = mc.split('.').collect();
    if p.iter()
        .any(|x| x.is_empty() || !x.bytes().all(|b| b.is_ascii_digit()))
    {
        return None;
    }
    if p.first() == Some(&"1") {
        Some(format!("{}.{}.", p.get(1)?, p.get(2).unwrap_or(&"0")))
    } else {
        Some(format!(
            "{}.{}.{}.",
            p.first()?,
            p.get(1)?,
            p.get(2).unwrap_or(&"0")
        ))
    }
}

fn pick_neoforge(xml: &str, mc: &str) -> Option<String> {
    let prefix = neo_prefix(mc)?;
    let all: Vec<&str> = xml
        .split("<version>")
        .skip(1)
        .filter_map(|s| s.split('<').next())
        .filter(|v| v.starts_with(&prefix))
        .collect();
    all.iter()
        .filter(|v| !v.contains('-'))
        .max_by_key(|v| super::loader::ver_key(v))
        .or_else(|| all.iter().max_by_key(|v| super::loader::ver_key(v)))
        .map(|v| v.to_string())
}

fn installer(layout: &Layout, inst: &Instance) -> (String, PathBuf) {
    let (base, coords) = if inst.loader == "forge" {
        let v = format!("{}-{}", inst.version, inst.loader_version);
        (
            FORGE_MAVEN,
            format!("net.minecraftforge:forge:{v}:installer"),
        )
    } else if inst.version == "1.20.1" {
        let v = if inst.loader_version.starts_with("1.20.1-") {
            inst.loader_version.clone()
        } else {
            format!("1.20.1-{}", inst.loader_version)
        };
        (NEO_MAVEN, format!("net.neoforged:forge:{v}:installer"))
    } else {
        (
            NEO_MAVEN,
            format!("net.neoforged:neoforge:{}:installer", inst.loader_version),
        )
    };
    let rel = maven_path(&coords).unwrap_or_default();
    (format!("{base}{rel}"), layout.libraries().join(rel))
}

async fn installer_zip(
    core: &Core,
    layout: &Layout,
    inst: &Instance,
) -> Result<zip::ZipArchive<Cursor<Vec<u8>>>, CoreError> {
    let (url, path) = installer(layout, inst);
    let p_read = path.clone();
    let existing = tokio::task::spawn_blocking(move || fs::read(&p_read))
        .await
        .map_err(err)?;
    if let Ok(b) = existing {
        if let Ok(z) = zip::ZipArchive::new(Cursor::new(b)) {
            return Ok(z);
        }
        // Corrupt cached installer: remove and re-download once.
        let _ = fs::remove_file(&path);
    }
    let b = get(core, &url).await?;
    let z = zip::ZipArchive::new(Cursor::new(b.clone())).map_err(err)?;
    let p_write = path.clone();
    tokio::task::spawn_blocking(move || download::write_atomic(&p_write, &b))
        .await
        .map_err(err)??;
    Ok(z)
}

fn entry<R: Read + Seek>(z: &mut zip::ZipArchive<R>, name: &str) -> Result<Vec<u8>, CoreError> {
    let mut f = z.by_name(name.trim_start_matches('/')).map_err(err)?;
    let mut b = Vec::new();
    f.read_to_end(&mut b)?;
    Ok(b)
}

/// The loader's `version.json` (child of vanilla) from the installer.
/// Supports both modern v1 installers (`version.json`) and legacy v0 pre-1.13
/// Forge installers (`install_profile.json -> versionInfo`).
pub async fn version_json(
    core: &Core,
    layout: &Layout,
    inst: &Instance,
) -> Result<Vec<u8>, CoreError> {
    let mut z = installer_zip(core, layout, inst).await?;
    if let Ok(vj) = entry(&mut z, "version.json") {
        return Ok(vj);
    }
    let raw = entry(&mut z, "install_profile.json")?;
    let prof: Value = serde_json::from_slice(&raw)?;
    if let Some(mut vi) = prof.get("versionInfo").cloned() {
        // Legacy Forge v0 libraries can mark `clientreq: false` (server-only): strip those.
        if let Some(arr) = vi.get_mut("libraries").and_then(Value::as_array_mut) {
            arr.retain(|l| l.get("clientreq").and_then(Value::as_bool) != Some(false));
        }
        return Ok(serde_json::to_vec(&vi)?);
    }
    Err(err(
        "installer has neither version.json nor legacy versionInfo",
    ))
}

#[derive(Deserialize)]
struct Profile {
    #[serde(default)]
    data: HashMap<String, Sides>,
    #[serde(default)]
    processors: Vec<Processor>,
    #[serde(default)]
    libraries: Vec<Library>,
}
#[derive(Deserialize)]
struct Sides {
    #[serde(default)]
    client: String,
}
#[derive(Deserialize)]
struct Processor {
    sides: Option<Vec<String>>,
    jar: String,
    #[serde(default)]
    classpath: Vec<String>,
    #[serde(default)]
    args: Vec<String>,
    #[serde(default)]
    outputs: HashMap<String, String>,
}

/// `[maven:coords]` → library path, `'x'` → literal, `{KEY}` → variable.
fn resolve_arg(a: &str, vars: &HashMap<String, String>, libs: &Path) -> Result<String, CoreError> {
    if let Some(c) = a.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        let rel = maven_path(c).ok_or_else(|| err(format!("bad coordinates: {c}")))?;
        return Ok(libs.join(rel).to_string_lossy().into_owned());
    }
    if let Some(l) = a.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')) {
        return Ok(l.into());
    }
    let mut out = a.to_string();
    for (k, v) in vars {
        out = out.replace(&format!("{{{k}}}"), v);
    }
    Ok(out)
}

/// After the merged version is installed: fetches the profile libraries and
/// runs the client processors (or extracts the bundled universal jar for legacy Forge v0).
/// Uses `preferred_java` if provided, else ensures managed Java.
pub async fn post_install(
    core: &Core,
    layout: &Layout,
    inst: &Instance,
    v: &VersionJson,
    progress: Arc<Progress>,
    preferred_java: Option<PathBuf>,
) -> Result<(), CoreError> {
    let mut z = installer_zip(core, layout, inst).await?;
    let raw_profile = entry(&mut z, "install_profile.json")?;
    let raw_val: Value = serde_json::from_slice(&raw_profile)?;
    let libs = layout.libraries();

    // Legacy v0 pre-1.13 Forge installer: extract universal jar at `install.filePath` → `libraries/<maven_path(install.path)>`.
    if let Some(install_v0) = raw_val.get("install") {
        if let (Some(file_path), Some(coords)) =
            (install_v0["filePath"].as_str(), install_v0["path"].as_str())
        {
            if let Some(rel) = maven_path(coords) {
                let rel_clean = crate::fs_safe::safe_rel(&rel)?;
                let target = libs.join(rel_clean);
                if let Ok(b) = entry(&mut z, file_path) {
                    download::write_atomic(&target, &b)?;
                }
            }
        }
        return Ok(());
    }

    let profile: Profile = serde_json::from_value(raw_val)?;
    let env = super::version::Env::current();
    let mut tasks = Vec::new();
    let all = profile
        .libraries
        .iter()
        .filter(|l| l.applies(&env))
        .map(|l| (l, true))
        .chain(
            v.libraries
                .iter()
                .filter(|l| l.applies(&env))
                .map(|l| (l, false)),
        );
    for (lib, fetch) in all {
        let Some(a) = lib.artifact() else { continue };
        let Some(rel) = a.path.as_deref() else {
            continue;
        };
        let Ok(clean) = crate::fs_safe::safe_rel(rel) else {
            continue;
        };
        let path = libs.join(clean);
        if !a.url.is_empty() {
            if fetch {
                tasks.push(Task {
                    url: a.url.clone(),
                    path,
                    sha1: a.sha1.clone(),
                    size: a.size,
                });
            }
        } else if !download::is_valid(&path, &a.sha1, a.size) {
            // Shipped inside the installer (or produced by a processor).
            if let Ok(b) = entry(&mut z, &format!("maven/{rel}")) {
                download::write_atomic(&path, &b)?;
            }
        }
    }
    let mirror = crate::mirror::rule(core);
    download::fetch_all(core.http_stream(), tasks, Arc::clone(&progress), &mirror).await?;

    let tmp = layout
        .root
        .join("tmp")
        .join(format!("forge-{}", uuid::Uuid::new_v4()));
    let s = |p: &Path| p.to_string_lossy().into_owned();
    let mut vars: HashMap<String, String> = [
        ("SIDE", "client".to_string()),
        ("MINECRAFT_JAR", s(&layout.client_jar(&inst.version))),
        ("MINECRAFT_VERSION", inst.version.clone()),
        ("ROOT", s(&layout.root)),
        ("INSTALLER", s(&installer(layout, inst).1)),
        ("LIBRARY_DIR", s(&libs)),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v))
    .collect();
    for (k, d) in &profile.data {
        let val = if d.client.starts_with('/') {
            let clean = crate::fs_safe::safe_rel(d.client.trim_start_matches('/'))?;
            let dest = tmp.join(clean);
            if let Ok(b) = entry(&mut z, &d.client) {
                download::write_atomic(&dest, &b)?;
                s(&dest)
            } else {
                continue;
            }
        } else {
            resolve_arg(&d.client, &vars, &libs)?
        };
        vars.insert(k.clone(), val);
    }

    let java = match preferred_java {
        Some(p) if p.is_file() => p,
        _ => java::ensure(core, v.java_version.as_ref(), Arc::clone(&progress)).await?,
    };
    let processors = profile.processors;
    let libs_run = libs.clone();
    let tmp_run = tmp.clone();
    let prog_run = Arc::clone(&progress);
    tokio::task::spawn_blocking(move || -> Result<(), CoreError> {
        let client = |p: &&Processor| {
            p.sides
                .as_ref()
                .is_none_or(|s| s.iter().any(|x| x == "client"))
        };
        for pr in processors.iter().filter(client) {
            if prog_run.is_cancelled() {
                let _ = fs::remove_dir_all(&tmp_run);
                return Err(CoreError::msg("Установка отменена"));
            }
            let mut outputs = Vec::new();
            for (f, sha) in &pr.outputs {
                outputs.push((
                    resolve_arg(f, &vars, &libs_run)?,
                    resolve_arg(sha, &vars, &libs_run)?,
                ));
            }
            let done = |o: &[(String, String)]| {
                o.iter()
                    .all(|(f, h)| download::is_valid(Path::new(f), h, 0))
            };
            if !outputs.is_empty() && done(&outputs) {
                continue;
            }
            let mut cp = Vec::new();
            for c in std::iter::once(&pr.jar).chain(&pr.classpath) {
                let rel = maven_path(c).ok_or_else(|| err(format!("bad coordinates: {c}")))?;
                cp.push(libs_run.join(crate::fs_safe::safe_rel(&rel)?));
            }
            let args: Vec<String> = pr
                .args
                .iter()
                .map(|a| resolve_arg(a, &vars, &libs_run))
                .collect::<Result<_, _>>()?;
            run_java(&java, &cp, &main_class(&cp[0])?, &args)?;
            if !done(&outputs) {
                return Err(err(format!(
                    "{} produced a file with a wrong checksum",
                    pr.jar
                )));
            }
        }
        let _ = fs::remove_dir_all(&tmp_run);
        Ok(())
    })
    .await
    .map_err(err)??;
    Ok(())
}

/// Unfolds JAR MANIFEST.MF 72-byte continuation lines (`\r\n ` / `\n `) before reading Main-Class.
fn main_class(jar: &Path) -> Result<String, CoreError> {
    let mut z = zip::ZipArchive::new(fs::File::open(jar)?).map_err(err)?;
    let raw = String::from_utf8_lossy(&entry(&mut z, "META-INF/MANIFEST.MF")?).into_owned();
    let unfolded = raw.replace("\r\n ", "").replace("\n ", "");
    unfolded
        .lines()
        .find_map(|l| l.strip_prefix("Main-Class:"))
        .map(|m| m.trim().to_string())
        .ok_or_else(|| err(format!("no Main-Class in {}", jar.display())))
}

/// Uses console `java.exe` (not GUI `javaw.exe`) on Windows with headless mode and bounded heap.
fn console_java(java: &Path) -> PathBuf {
    #[cfg(windows)]
    if java
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.eq_ignore_ascii_case("javaw.exe"))
    {
        let cli = java.with_file_name("java.exe");
        if cli.is_file() {
            return cli;
        }
    }
    java.to_path_buf()
}

fn run_java(java: &Path, cp: &[PathBuf], main: &str, args: &[String]) -> Result<(), CoreError> {
    let exe = console_java(java);
    let mut cmd = std::process::Command::new(&exe);
    cmd.arg("-Djava.awt.headless=true")
        .arg("-Xmx1536M")
        .arg("-cp")
        .arg(std::env::join_paths(cp).map_err(err)?)
        .arg(main)
        .args(args);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let out = cmd.output()?;
    if out.status.success() {
        return Ok(());
    }
    let text =
        String::from_utf8_lossy(&out.stderr).into_owned() + &String::from_utf8_lossy(&out.stdout);
    let tail: Vec<&str> = text.lines().rev().take(4).collect();
    Err(err(format!(
        "{main} failed: {}",
        tail.into_iter().rev().collect::<Vec<_>>().join(" | ")
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn neoforge_version_pick_and_args() {
        let xml = "<versions><version>21.3.5</version><version>21.4.150-beta</version>\
                   <version>21.4.158</version><version>21.4.161</version></versions>";
        assert_eq!(pick_neoforge(xml, "1.21.4").as_deref(), Some("21.4.161"));
        assert_eq!(pick_neoforge(xml, "1.20.1"), None);
        let xml26 = "<version>26.1.0.4</version><version>26.1.2.7</version><version>26.1.2.9-beta</version>";
        assert_eq!(pick_neoforge(xml26, "26.1").as_deref(), Some("26.1.0.4"));
        assert_eq!(pick_neoforge(xml26, "26.1.2").as_deref(), Some("26.1.2.7"));
        assert_eq!(neo_prefix("1.21").as_deref(), Some("21.0."));
        assert_eq!(neo_prefix("26.4-snapshot-1"), None);
        let vars = HashMap::from([("SIDE".to_string(), "client".to_string())]);
        let l = Path::new("/l");
        assert_eq!(resolve_arg("{SIDE}", &vars, l).unwrap(), "client");
        assert_eq!(resolve_arg("'abc'", &vars, l).unwrap(), "abc");
        // Paths come back in the platform's own separators; compare with `/`.
        assert_eq!(
            resolve_arg("[net.minecraft:client:1.21.4:mappings@tsrg]", &vars, l)
                .unwrap()
                .replace('\\', "/"),
            "/l/net/minecraft/client/1.21.4/client-1.21.4-mappings.tsrg"
        );
    }
}
