//! Java runtime manager.
//!
//! Primary source: Mojang's official `java-runtime` manifest. The component
//! comes from the version JSON (`javaVersion.component`) and every file is
//! SHA1-checked. Fallback: an Eclipse Temurin JRE archive (Windows zip), checked against the
//! SHA-256 and size Adoptium publishes for it before anything is unpacked.
//!
//! Layout: `<data_dir>/java/<component>/` with a `.version` marker.

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

use serde::Deserialize;

use super::{
    download::{self, Progress, Task},
    version::{Env, JavaVersion},
};
use crate::{Core, CoreError};

const RUNTIMES_URL: &str = "https://launchermeta.mojang.com/v1/products/java-runtime/2ec0cc96c44e5a76b9c8b7c39df7210883d12871/all.json";

/// Mojang platform key for the runtime manifest.
pub fn platform_key(env: &Env) -> &'static str {
    match (env.os, env.arch) {
        ("windows", "x86") => "windows-x86",
        ("windows", "arm64") => "windows-arm64",
        ("windows", _) => "windows-x64",
        ("osx", "arm64") => "mac-os-arm64",
        ("osx", _) => "mac-os",
        (_, "x86") => "linux-i386",
        (_, "arm64") => "linux-arm64",
        _ => "linux",
    }
}

/// Mojang platform keys to try in preference order (ARM64 Windows/macOS fall back to x64/Rosetta
/// when Mojang omits a legacy component such as `jre-legacy` for ARM64).
fn platform_keys(env: &Env) -> &'static [&'static str] {
    match (env.os, env.arch) {
        ("windows", "x86") => &["windows-x86"],
        ("windows", "arm64") => &["windows-arm64", "windows-x64"],
        ("windows", _) => &["windows-x64"],
        ("osx", "arm64") => &["mac-os-arm64", "mac-os"],
        ("osx", _) => &["mac-os"],
        (_, "x86") => &["linux-i386"],
        (_, "arm64") => &[], // Mojang does not publish Linux ARM64 runtimes; use Temurin fallback.
        _ => &["linux"],
    }
}

#[derive(Debug, Deserialize)]
struct RuntimeEntry {
    manifest: Remote,
    version: RuntimeVersion,
}

#[derive(Debug, Deserialize)]
struct RuntimeVersion {
    name: String,
}

#[derive(Debug, Clone, Deserialize)]
struct Remote {
    #[serde(default)]
    sha1: String,
    #[serde(default)]
    size: u64,
    url: String,
}

#[derive(Debug, Deserialize)]
struct FileManifest {
    files: BTreeMap<String, FileEntry>,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum FileEntry {
    File {
        #[serde(default)]
        executable: bool,
        downloads: FileDownloads,
    },
    Directory,
    Link {
        target: String,
    },
}

#[derive(Debug, Deserialize)]
struct FileDownloads {
    raw: Remote,
}

pub fn runtime_dir(core: &Core, component: &str) -> PathBuf {
    core.data_dir.join("java").join(component)
}

/// Path to the Java executable inside a runtime directory.
pub fn java_exe(dir: &Path, env: &Env) -> PathBuf {
    match env.os {
        "windows" => dir.join("bin").join("javaw.exe"),
        "osx" => dir.join("jre.bundle/Contents/Home/bin/java"),
        _ => dir.join("bin").join("java"),
    }
}

/// Component to use when a (very old) version JSON names none.
pub fn component_for(java: Option<&JavaVersion>) -> (String, u32) {
    match java {
        Some(j) => (j.component.clone(), j.major_version),
        None => ("jre-legacy".into(), 8),
    }
}

/// The Java executable if this runtime is already fully installed (no network).
pub fn installed(core: &Core, java: Option<&JavaVersion>) -> Option<PathBuf> {
    let (component, _) = component_for(java);
    let dir = runtime_dir(core, &component);
    let exe = java_exe(&dir, &Env::current());
    (exe.exists() && dir.join(".version").exists()).then_some(exe)
}

/// Ensures the runtime is installed and returns the Java executable.
pub async fn ensure(
    core: &Core,
    java: Option<&JavaVersion>,
    progress: Arc<Progress>,
) -> Result<PathBuf, CoreError> {
    ensure_checked(core, java, progress, false).await
}

/// Ensures the runtime is installed (and re-verifies every file when `verify` is true).
pub async fn ensure_checked(
    core: &Core,
    java: Option<&JavaVersion>,
    progress: Arc<Progress>,
    verify: bool,
) -> Result<PathBuf, CoreError> {
    if !verify {
        if let Some(exe) = installed(core, java) {
            return Ok(exe);
        }
    }
    let env = Env::current();
    let (component, major) = component_for(java);
    let dir = runtime_dir(core, &component);
    let exe = java_exe(&dir, &env);
    match from_mojang(core, &env, &component, &dir, Arc::clone(&progress)).await {
        Ok(()) => {}
        Err(mojang_err) => {
            if progress.is_cancelled() {
                return Err(mojang_err);
            }
            if let Err(e) = from_temurin(core, &env, major, &dir, Arc::clone(&progress)).await {
                return Err(CoreError::msg(format!(
                    "could not install Java {major}: {mojang_err}; fallback: {e}"
                )));
            }
        }
    }
    if !exe.exists() {
        return Err(CoreError::msg(format!(
            "Java installed but {} is missing",
            exe.display()
        )));
    }
    Ok(exe)
}

async fn from_mojang(
    core: &Core,
    env: &Env,
    component: &str,
    dir: &Path,
    progress: Arc<Progress>,
) -> Result<(), CoreError> {
    let keys = platform_keys(env);
    if keys.is_empty() {
        return Err(CoreError::msg(format!(
            "no Mojang runtime for {}",
            platform_key(env)
        )));
    }
    let http = core.http();
    let mirror = crate::mirror::rule(core);
    let all: BTreeMap<String, BTreeMap<String, Vec<RuntimeEntry>>> = serde_json::from_slice(
        &crate::mirror::get_with_fallback(http, &mirror, RUNTIMES_URL).await?,
    )?;
    let entry = keys
        .iter()
        .find_map(|k| {
            all.get(*k)
                .and_then(|p| p.get(component))
                .and_then(|v| v.first())
        })
        .ok_or_else(|| CoreError::msg(format!("no {component} for {}", platform_key(env))))?;

    let bytes = crate::mirror::get_with_fallback(http, &mirror, &entry.manifest.url).await?;
    if !entry.manifest.sha1.is_empty()
        && !download::sha1_hex(&bytes).eq_ignore_ascii_case(&entry.manifest.sha1)
    {
        return Err(CoreError::msg("runtime manifest checksum mismatch"));
    }
    let files: FileManifest = serde_json::from_slice(&bytes)?;

    let (tasks, executables, links) = plan(&files, dir);
    download::fetch_all(core.http_stream(), tasks, progress, &mirror).await?;
    finish(dir, &executables, &links)?;
    download::write_atomic(&dir.join(".version"), entry.version.name.as_bytes())?;
    Ok(())
}

type Plan = (Vec<Task>, Vec<PathBuf>, Vec<(PathBuf, String)>);

fn plan(files: &FileManifest, dir: &Path) -> Plan {
    let mut tasks = Vec::new();
    let mut executables = Vec::new();
    let mut links = Vec::new();
    for (name, entry) in &files.files {
        let Ok(rel) = crate::fs_safe::safe_rel(name) else {
            continue;
        };
        let path = dir.join(rel);
        match entry {
            FileEntry::File {
                executable,
                downloads,
            } => {
                if *executable {
                    executables.push(path.clone());
                }
                tasks.push(Task {
                    url: downloads.raw.url.clone(),
                    path,
                    sha1: downloads.raw.sha1.clone(),
                    size: downloads.raw.size,
                });
            }
            FileEntry::Directory => {}
            FileEntry::Link { target } => {
                if crate::fs_safe::safe_symlink_target(dir, &path, target).is_ok() {
                    links.push((path, target.clone()));
                }
            }
        }
    }
    (tasks, executables, links)
}

#[allow(unused_variables)]
fn finish(
    dir: &Path,
    executables: &[PathBuf],
    links: &[(PathBuf, String)],
) -> Result<(), CoreError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for p in executables {
            crate::fs_safe::ensure_no_symlinks(dir, p)?;
            fs::set_permissions(p, fs::Permissions::from_mode(0o755))?;
        }
        for (p, target) in links {
            crate::fs_safe::safe_symlink_target(dir, p, target)?;
            if let Some(d) = p.parent() {
                crate::fs_safe::ensure_no_symlinks(dir, d)?;
                fs::create_dir_all(d)?;
            }
            let _ = fs::remove_file(p);
            std::os::unix::fs::symlink(target, p)?;
        }
    }
    Ok(())
}

/// Fallback: Eclipse Temurin JRE archive across Windows (`.zip`), macOS and Linux (`.tar.gz`),
/// SHA-256 verified and staged atomically before replacing `dir`.
async fn from_temurin(
    core: &Core,
    env: &Env,
    major: u32,
    dir: &Path,
    progress: Arc<Progress>,
) -> Result<(), CoreError> {
    use sha2::{Digest, Sha256};

    let os = match env.os {
        "windows" => "windows",
        "osx" => "mac",
        _ => "linux",
    };
    let arch = match env.arch {
        "x86" => "x32",
        "arm64" => "aarch64",
        _ => "x64",
    };
    // Try JRE first, then JDK (Adoptium doesn't ship JRE for some older/macOS releases).
    let mut pkg = None;
    let mut last_err = CoreError::msg("no Adoptium package found");
    for image_type in ["jre", "jdk"] {
        let meta_url = format!(
            "https://api.adoptium.net/v3/assets/latest/{major}/hotspot?architecture={arch}&image_type={image_type}&os={os}&vendor=eclipse&release_type=ga&jvm_impl=hotspot&heap_size=normal"
        );
        match core.http().get(&meta_url).send().await {
            Ok(resp) if resp.status().is_success() => {
                if let Ok(meta) = resp.json::<serde_json::Value>().await {
                    match pick_package(&meta) {
                        Ok(p) => {
                            pkg = Some(p);
                            break;
                        }
                        Err(e) => last_err = e,
                    }
                }
            }
            Ok(resp) => last_err = CoreError::msg(format!("Adoptium HTTP {}", resp.status())),
            Err(e) => last_err = e.into(),
        }
    }
    let pkg = pkg.ok_or(last_err)?;

    let mut resp = core
        .http_stream()
        .get(&pkg.link)
        .send()
        .await?
        .error_for_status()?;
    let expected_len = pkg.size.or(resp.content_length()).unwrap_or(0);
    if expected_len > 0 {
        progress.add_totals(1, expected_len);
    }
    const MAX_ARCHIVE: usize = 512 << 20;
    let mut bytes = Vec::with_capacity((expected_len as usize).min(64 << 20));
    let mut hasher = Sha256::new();
    while let Some(chunk) = resp.chunk().await? {
        if progress.is_cancelled() {
            return Err(CoreError::msg("Установка отменена"));
        }
        if bytes.len().saturating_add(chunk.len()) > MAX_ARCHIVE {
            return Err(CoreError::msg("Java archive exceeds size limit"));
        }
        hasher.update(&chunk);
        bytes.extend_from_slice(&chunk);
    }
    if pkg.size.is_some_and(|s| s != bytes.len() as u64) {
        return Err(CoreError::msg(
            "Java archive has the wrong size, download again",
        ));
    }
    if crate::signing::hex(&hasher.finalize()) != pkg.sha256 {
        return Err(CoreError::msg(
            "Java archive checksum does not match Adoptium's, refusing to unpack it",
        ));
    }
    progress.file_done(bytes.len() as u64);

    let dir = dir.to_path_buf();
    let is_zip = pkg.link.to_ascii_lowercase().ends_with(".zip") || env.os == "windows";
    let is_mac = env.os == "osx";
    tokio::task::spawn_blocking(move || -> Result<(), CoreError> {
        let parent = dir
            .parent()
            .ok_or_else(|| CoreError::msg("bad Java target directory"))?;
        fs::create_dir_all(parent)?;
        let stage = parent.join(format!(".java-stage-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&stage)?;
        // On macOS, `java_exe` expects `<dir>/jre.bundle/Contents/Home/bin/java`.
        let unpack_target = if is_mac {
            let bundle = stage.join("jre.bundle");
            fs::create_dir_all(&bundle)?;
            bundle
        } else {
            stage.clone()
        };
        let unpack_res = if is_zip {
            unzip_strip(&bytes, &unpack_target)
        } else {
            untar_gz_strip(&bytes, &unpack_target)
        };
        if let Err(e) = unpack_res {
            let _ = fs::remove_dir_all(&stage);
            return Err(e);
        }
        download::write_atomic(
            &stage.join(".version"),
            format!("temurin-{major}").as_bytes(),
        )?;
        // Atomic-ish directory swap: move old aside, rename stage in, then remove old.
        let backup = parent.join(format!(".java-old-{}", uuid::Uuid::new_v4()));
        let had_old = dir.exists();
        if had_old {
            if let Err(e) = fs::rename(&dir, &backup) {
                let _ = fs::remove_dir_all(&stage);
                return Err(e.into());
            }
        }
        if let Err(e) = fs::rename(&stage, &dir) {
            if had_old {
                let _ = fs::rename(&backup, &dir);
            }
            let _ = fs::remove_dir_all(&stage);
            return Err(e.into());
        }
        if had_old {
            let _ = fs::remove_dir_all(&backup);
        }
        Ok(())
    })
    .await
    .map_err(|e| CoreError::msg(e.to_string()))??;
    Ok(())
}

/// Extracts a `.tar.gz` archive (POSIX ustar / GNU LongName / PAX path), stripping its
/// single top-level folder, with size/entry/symlink guards.
fn untar_gz_strip(bytes: &[u8], dir: &Path) -> Result<(), CoreError> {
    use std::io::Read;
    const MAX_ENTRIES: usize = 25_000;
    const MAX_UNPACKED: u64 = 1024 << 20; // 1 GiB

    let mut gz = flate2::read::GzDecoder::new(std::io::Cursor::new(bytes));
    let mut header = [0u8; 512];
    let mut entries = 0usize;
    let mut total = 0u64;
    let mut next_long_name: Option<String> = None;
    let mut next_long_link: Option<String> = None;

    let parse_octal = |field: &[u8]| -> u64 {
        if field.first().copied() == Some(0x80) {
            let mut n = 0u64;
            for &b in &field[1..] {
                n = (n << 8) | b as u64;
            }
            return n;
        }
        let s = std::str::from_utf8(field)
            .unwrap_or("")
            .trim_matches(|c: char| c == '\0' || c.is_ascii_whitespace());
        u64::from_str_radix(s, 8).unwrap_or(0)
    };
    let cstr = |field: &[u8]| -> String {
        let end = field.iter().position(|&b| b == 0).unwrap_or(field.len());
        String::from_utf8_lossy(&field[..end]).into_owned()
    };

    loop {
        match gz.read_exact(&mut header) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(e) => return Err(CoreError::msg(format!("bad Java tar.gz: {e}"))),
        }
        if header.iter().all(|&b| b == 0) {
            break;
        }
        entries += 1;
        if entries > MAX_ENTRIES {
            return Err(CoreError::msg("Java archive contains too many entries"));
        }
        let size = parse_octal(&header[124..136]);
        #[allow(unused_variables)]
        let mode = parse_octal(&header[100..108]) as u32;
        let typeflag = header[156];
        let pad = (512 - (size % 512)) % 512;

        // GNU long name ('L') / long link ('K')
        if typeflag == b'L' || typeflag == b'K' {
            let cap = (size as usize).min(4096);
            let mut buf = vec![0u8; cap];
            gz.read_exact(&mut buf)?;
            let skip = (size - cap as u64) + pad;
            if skip > 0 {
                std::io::copy(&mut (&mut gz).take(skip), &mut std::io::sink())?;
            }
            let s = cstr(&buf);
            if typeflag == b'L' {
                next_long_name = Some(s);
            } else {
                next_long_link = Some(s);
            }
            continue;
        }
        // PAX extended header ('x' / 'g')
        if typeflag == b'x' || typeflag == b'g' {
            let cap = (size as usize).min(64 * 1024);
            let mut buf = vec![0u8; cap];
            gz.read_exact(&mut buf)?;
            let skip = (size - cap as u64) + pad;
            if skip > 0 {
                std::io::copy(&mut (&mut gz).take(skip), &mut std::io::sink())?;
            }
            if typeflag == b'x' {
                let text = String::from_utf8_lossy(&buf);
                for line in text.lines() {
                    if let Some((_, kv)) = line.split_once(' ') {
                        if let Some(p) = kv.strip_prefix("path=") {
                            next_long_name = Some(p.to_owned());
                        } else if let Some(l) = kv.strip_prefix("linkpath=") {
                            next_long_link = Some(l.to_owned());
                        }
                    }
                }
            }
            continue;
        }

        let raw_name = next_long_name.take().unwrap_or_else(|| {
            let name = cstr(&header[0..100]);
            let prefix = cstr(&header[345..500]);
            if prefix.is_empty() {
                name
            } else {
                format!("{prefix}/{name}")
            }
        });
        #[allow(unused_variables)]
        let raw_link = next_long_link
            .take()
            .unwrap_or_else(|| cstr(&header[157..257]));

        // Strip top-level directory component.
        let stripped = raw_name
            .trim_start_matches("./")
            .split_once('/')
            .map(|(_, rest)| rest)
            .unwrap_or("");
        let clean = if stripped.is_empty() {
            None
        } else {
            crate::fs_safe::safe_rel(stripped).ok()
        };

        if let Some(rel) = clean {
            let out = dir.join(rel);
            match typeflag {
                b'5' => {
                    crate::fs_safe::ensure_no_symlinks(dir, &out)?;
                    fs::create_dir_all(&out)?;
                }
                b'0' | 0 => {
                    crate::fs_safe::ensure_no_symlinks(dir, &out)?;
                    if let Some(d) = out.parent() {
                        fs::create_dir_all(d)?;
                    }
                    let rem = MAX_UNPACKED.saturating_sub(total);
                    if size > rem {
                        return Err(CoreError::msg("Java archive exceeds unpacked size limit"));
                    }
                    let mut f = fs::File::create(&out)?;
                    let n = std::io::copy(&mut (&mut gz).take(size), &mut f)?;
                    total += n;
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::PermissionsExt;
                        let perms = if mode & 0o111 != 0 { 0o755 } else { 0o644 };
                        let _ = fs::set_permissions(&out, fs::Permissions::from_mode(perms));
                    }
                    if pad > 0 {
                        std::io::copy(&mut (&mut gz).take(pad), &mut std::io::sink())?;
                    }
                    continue;
                }
                #[cfg(unix)]
                b'2' if crate::fs_safe::safe_symlink_target(dir, &out, &raw_link).is_ok() => {
                    if let Some(d) = out.parent() {
                        crate::fs_safe::ensure_no_symlinks(dir, d)?;
                        fs::create_dir_all(d)?;
                    }
                    let _ = fs::remove_file(&out);
                    let _ = std::os::unix::fs::symlink(&raw_link, &out);
                }
                _ => {}
            }
        }
        // Skip unread payload + padding for non-file or skipped entries.
        let skip = size + pad;
        if skip > 0 {
            std::io::copy(&mut (&mut gz).take(skip), &mut std::io::sink())?;
        }
    }
    Ok(())
}

/// What Adoptium says about the archive: where it is, how big, and its SHA-256.
#[derive(Debug, PartialEq)]
struct Package {
    link: String,
    sha256: String,
    size: Option<u64>,
}

/// First package of an Adoptium `assets/latest` answer. The link must be https and the checksum
/// a real SHA-256, otherwise there is nothing to check the download against, so we refuse.
fn pick_package(v: &serde_json::Value) -> Result<Package, CoreError> {
    let p = &v[0]["binary"]["package"];
    let link = p["link"].as_str().unwrap_or_default();
    let sha = p["checksum"].as_str().unwrap_or_default();
    if !link.starts_with("https://") {
        return Err(CoreError::msg("Adoptium: no https download link for Java"));
    }
    if sha.len() != 64 || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(CoreError::msg(
            "Adoptium: no SHA-256 for the Java archive, refusing to unpack it",
        ));
    }
    Ok(Package {
        link: link.to_owned(),
        sha256: sha.to_ascii_lowercase(),
        size: p["size"].as_u64(),
    })
}

#[cfg(test)]
fn verify_package(bytes: &[u8], p: &Package) -> Result<(), CoreError> {
    use sha2::{Digest, Sha256};
    if p.size.is_some_and(|s| s != bytes.len() as u64) {
        return Err(CoreError::msg(
            "Java archive has the wrong size, download again",
        ));
    }
    if crate::signing::hex(&Sha256::digest(bytes)) != p.sha256 {
        return Err(CoreError::msg(
            "Java archive checksum does not match Adoptium's, refusing to unpack it",
        ));
    }
    Ok(())
}

/// Extracts a zip, dropping its single top-level folder (with zip-bomb & symlink guards).
pub fn unzip_strip(bytes: &[u8], dir: &Path) -> Result<(), CoreError> {
    use std::io::Read;
    const MAX_ENTRIES: usize = 20_000;
    const MAX_UNPACKED: u64 = 1024 << 20; // 1 GiB
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes))
        .map_err(|e| CoreError::msg(format!("bad Java archive: {e}")))?;
    if zip.len() > MAX_ENTRIES {
        return Err(CoreError::msg("Java archive contains too many entries"));
    }
    let mut total = 0u64;
    for i in 0..zip.len() {
        let mut entry = zip
            .by_index(i)
            .map_err(|e| CoreError::msg(format!("bad Java archive: {e}")))?;
        if entry.unix_mode().is_some_and(|m| m & 0o170000 == 0o120000) {
            continue;
        }
        let Some(rel) = entry.enclosed_name() else {
            continue;
        };
        let rel: PathBuf = rel.components().skip(1).collect();
        if rel.as_os_str().is_empty() {
            continue;
        }
        let rel_str = rel.to_string_lossy().replace('\\', "/");
        let Ok(clean) = crate::fs_safe::safe_rel(&rel_str) else {
            continue;
        };
        let out = dir.join(clean);
        crate::fs_safe::ensure_no_symlinks(dir, &out)?;
        if entry.is_dir() {
            fs::create_dir_all(&out)?;
            continue;
        }
        if let Some(d) = out.parent() {
            fs::create_dir_all(d)?;
        }
        let rem = MAX_UNPACKED.saturating_sub(total);
        let n = std::io::copy(
            &mut (&mut entry).take(rem + 1),
            &mut fs::File::create(&out)?,
        )?;
        total += n;
        if total > MAX_UNPACKED {
            return Err(CoreError::msg("Java archive exceeds unpacked size limit"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn env(os: &'static str, arch: &'static str) -> Env {
        Env {
            os,
            arch,
            os_version: String::new(),
            features: BTreeMap::new(),
        }
    }

    #[test]
    fn platform_keys() {
        assert_eq!(platform_key(&env("windows", "x86_64")), "windows-x64");
        assert_eq!(platform_key(&env("osx", "arm64")), "mac-os-arm64");
        assert_eq!(platform_key(&env("linux", "x86_64")), "linux");
    }

    #[test]
    fn exe_paths() {
        let d = Path::new("/j");
        assert_eq!(
            java_exe(d, &env("windows", "x86_64")),
            PathBuf::from("/j/bin/javaw.exe")
        );
        assert_eq!(
            java_exe(d, &env("linux", "x86_64")),
            PathBuf::from("/j/bin/java")
        );
    }

    #[test]
    fn manifest_plan() {
        let m: FileManifest = serde_json::from_value(json!({"files": {
            "bin": {"type": "directory"},
            "bin/javaw.exe": {"type": "file", "executable": true,
                "downloads": {"raw": {"sha1": "aa", "size": 5, "url": "https://e/javaw"}}},
            "lib/x": {"type": "link", "target": "../y"},
            "../evil": {"type": "file", "downloads": {"raw": {"url": "https://e/evil"}}}
        }}))
        .unwrap();
        let (tasks, exes, links) = plan(&m, Path::new("/j"));
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0].path, PathBuf::from("/j/bin/javaw.exe"));
        assert_eq!(exes.len(), 1);
        assert_eq!(links.len(), 1);
    }

    #[test]
    fn legacy_versions_get_java_8() {
        assert_eq!(component_for(None), ("jre-legacy".into(), 8));
    }
}

#[cfg(test)]
mod temurin_tests {
    use super::*;
    use serde_json::json;
    use sha2::{Digest, Sha256};

    fn answer(link: &str, sum: &str) -> serde_json::Value {
        json!([{ "binary": { "package": { "link": link, "checksum": sum, "size": 4 } } }])
    }
    const SUM: &str = "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08"; // sha256("test")

    #[test]
    fn a_real_package_is_picked() {
        let p = pick_package(&answer("https://github.com/adoptium/x.zip", SUM)).unwrap();
        assert_eq!(p.link, "https://github.com/adoptium/x.zip");
        assert_eq!(p.sha256, SUM);
        assert_eq!(p.size, Some(4));
    }

    #[test]
    fn no_proof_no_download() {
        for bad in [
            answer("http://example.org/x.zip", SUM),    // plain http
            answer("https://example.org/x.zip", ""),    // no checksum
            answer("https://example.org/x.zip", "abc"), // not a SHA-256
            answer("https://example.org/x.zip", &"z".repeat(64)), // not hex
            json!([]),
            json!({"message": "nope"}),
        ] {
            assert!(pick_package(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_archive_must_match_checksum_and_size() {
        let p = pick_package(&answer("https://example.org/x.zip", SUM)).unwrap();
        assert!(verify_package(b"test", &p).is_ok());
        assert!(verify_package(b"tesx", &p)
            .unwrap_err()
            .to_string()
            .contains("checksum"));
        assert!(verify_package(b"test!", &p)
            .unwrap_err()
            .to_string()
            .contains("size"));
        // Uppercase hex from the server is the same sum.
        let up = pick_package(&answer(
            "https://example.org/x.zip",
            &SUM.to_ascii_uppercase(),
        ))
        .unwrap();
        assert!(verify_package(b"test", &up).is_ok());
        assert_eq!(crate::signing::hex(&Sha256::digest(b"test")), SUM);
    }
}
