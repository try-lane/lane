//! Shared filesystem safety and atomic persistence primitives.
//!
//! Centralizes relative-path validation (including Windows reserved device names
//! and trailing dot/space traps), symlink rejection, atomic file replacement with
//! Windows AV/sharing-violation retry backoff, and symlink-safe directory copying.

use std::{
    fs, io,
    path::{Component, Path, PathBuf},
};

use crate::CoreError;

const WIN_RESERVED: [&str; 22] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

fn is_win_reserved(seg: &str) -> bool {
    let stem = seg.split('.').next().unwrap_or(seg);
    WIN_RESERVED.iter().any(|r| stem.eq_ignore_ascii_case(r))
}

/// Validates a relative `/`-separated path: normal components only, no `..`, no
/// root/drive prefix, no control chars, no Windows reserved device names, and no
/// trailing dots or spaces (which Windows silently strips).
pub fn safe_rel(rel: &str) -> Result<PathBuf, CoreError> {
    if rel.is_empty()
        || rel.starts_with('/')
        || rel.ends_with('/')
        || rel.contains('\\')
        || rel.contains('\0')
        || rel.chars().any(char::is_control)
    {
        return Err(CoreError::BadArgs(format!("недопустимый путь: {rel}")));
    }
    let mut out = PathBuf::new();
    for seg in rel.split('/') {
        if seg.is_empty()
            || seg == "."
            || seg == ".."
            || seg.ends_with('.')
            || seg.ends_with(' ')
            || seg.contains(':')
            || is_win_reserved(seg)
        {
            return Err(CoreError::BadArgs(format!("недопустимый путь: {rel}")));
        }
        out.push(seg);
    }
    if out.as_os_str().is_empty() {
        return Err(CoreError::BadArgs("пустой путь".into()));
    }
    Ok(out)
}

/// Like [`safe_rel`], normalizing Windows `\` separators from zip archives first.
pub fn safe_rel_zip(raw: &str) -> Result<PathBuf, CoreError> {
    let norm = raw.replace('\\', "/");
    let trimmed = norm.trim_end_matches('/');
    safe_rel(trimmed)
}

/// Verifies that a symlink target (relative to `link_path.parent()`) lexically
/// resolves strictly inside `root` with zero escape above `root`.
pub fn safe_symlink_target(
    root: &Path,
    link_path: &Path,
    target: &str,
) -> Result<PathBuf, CoreError> {
    if target.is_empty() || target.contains('\0') || target.chars().any(char::is_control) {
        return Err(CoreError::BadArgs("недопустимая цель ссылки".into()));
    }
    let tp = Path::new(target);
    if tp.is_absolute() {
        return Err(CoreError::BadArgs(
            "абсолютная символическая ссылка запрещена".into(),
        ));
    }
    let Ok(rel_link) = link_path.strip_prefix(root) else {
        return Err(CoreError::BadArgs("ссылка вне корневой папки".into()));
    };
    let mut stack: Vec<String> = Vec::new();
    if let Some(parent) = rel_link.parent() {
        for c in parent.components() {
            if let Component::Normal(s) = c {
                stack.push(s.to_string_lossy().into_owned());
            } else {
                return Err(CoreError::BadArgs("недопустимый путь ссылки".into()));
            }
        }
    }
    for c in tp.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                if stack.pop().is_none() {
                    return Err(CoreError::BadArgs(
                        "символическая ссылка выходит за пределы папки".into(),
                    ));
                }
            }
            Component::Normal(s) => {
                let s = s.to_string_lossy().into_owned();
                if s.ends_with('.') || s.ends_with(' ') || is_win_reserved(&s) {
                    return Err(CoreError::BadArgs("недопустимая цель ссылки".into()));
                }
                stack.push(s);
            }
            Component::RootDir | Component::Prefix(_) => {
                return Err(CoreError::BadArgs(
                    "абсолютная символическая ссылка запрещена".into(),
                ));
            }
        }
    }
    if stack.is_empty() {
        return Err(CoreError::BadArgs("ссылка указывает на корень".into()));
    }
    Ok(stack.into_iter().collect())
}

/// Ensures no existing component between `root` (exclusive) and `target` (inclusive)
/// is a symbolic link, preventing symlink-traversal overwrites in existing directories.
pub fn ensure_no_symlinks(root: &Path, target: &Path) -> Result<(), CoreError> {
    let Ok(rel) = target.strip_prefix(root) else {
        return Err(CoreError::BadArgs("путь вне корневой папки".into()));
    };
    let mut cur = root.to_path_buf();
    for c in rel.components() {
        match c {
            Component::Normal(s) => {
                cur.push(s);
                match fs::symlink_metadata(&cur) {
                    Ok(md) if md.file_type().is_symlink() => {
                        return Err(CoreError::BadArgs(
                            "обнаружена символическая ссылка на пути записи".into(),
                        ));
                    }
                    Ok(_) => {}
                    Err(e) if e.kind() == io::ErrorKind::NotFound => break,
                    Err(e) => return Err(e.into()),
                }
            }
            _ => return Err(CoreError::BadArgs("недопустимый компонент пути".into())),
        }
    }
    Ok(())
}

/// Atomically replaces `dst` with `tmp`.
///
/// On Windows, retries transient `ERROR_ACCESS_DENIED (5)` and
/// `ERROR_SHARING_VIOLATION (32)` errors caused by Defender / indexers / unlocked
/// concurrent readers. On Unix, fsyncs the parent directory after rename.
pub fn replace_atomic(tmp: &Path, dst: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        const DELAYS_MS: [u64; 8] = [10, 20, 40, 80, 120, 200, 300, 400];
        let mut last_err = None;
        for (attempt, delay) in std::iter::once(0u64).chain(DELAYS_MS).enumerate() {
            if delay > 0 {
                std::thread::sleep(std::time::Duration::from_millis(delay));
            }
            match fs::rename(tmp, dst) {
                Ok(()) => return Ok(()),
                Err(e) => {
                    let retryable = e.kind() == io::ErrorKind::PermissionDenied
                        || matches!(e.raw_os_error(), Some(5 | 32));
                    if !retryable || attempt == DELAYS_MS.len() {
                        return Err(e);
                    }
                    last_err = Some(e);
                }
            }
        }
        Err(last_err.unwrap_or_else(|| io::Error::other("rename failed")))
    }
    #[cfg(not(windows))]
    {
        fs::rename(tmp, dst)?;
        if let Some(dir) = dst.parent().and_then(|p| fs::File::open(p).ok()) {
            let _ = dir.sync_all();
        }
        Ok(())
    }
}

/// Copies a directory tree while strictly skipping symlinks (never dereferencing
/// external targets and never recursing into cyclic directory symlinks).
pub fn copy_dir_no_symlinks(from: &Path, to: &Path, max_depth: usize) -> io::Result<()> {
    if max_depth == 0 {
        return Err(io::Error::other("directory nesting too deep"));
    }
    fs::create_dir_all(to)?;
    for e in fs::read_dir(from)? {
        let e = e?;
        let t = e.file_type()?;
        if t.is_symlink() {
            continue;
        }
        let dest = to.join(e.file_name());
        if t.is_dir() {
            copy_dir_no_symlinks(&e.path(), &dest, max_depth - 1)?;
        } else if t.is_file() {
            fs::copy(e.path(), dest)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safe_rel_blocks_traversal_and_windows_devices() {
        assert!(safe_rel("mods/sodium.jar").is_ok());
        assert!(safe_rel("../etc/passwd").is_err());
        assert!(safe_rel("/abs").is_err());
        assert!(safe_rel("a/CON/b").is_err());
        assert!(safe_rel("NUL.txt").is_err());
        assert!(safe_rel("foo. ").is_err());
        assert!(safe_rel("foo.").is_err());
        assert!(safe_rel_zip(r"overrides\config\a.toml").is_ok());
    }

    #[test]
    fn safe_symlink_target_blocks_escapes() {
        let root = Path::new("/jre");
        assert!(safe_symlink_target(root, &root.join("lib/a.so"), "b.so").is_ok());
        assert!(safe_symlink_target(root, &root.join("lib/sub/a.so"), "../b.so").is_ok());
        assert!(safe_symlink_target(root, &root.join("lib/a.so"), "../../etc/passwd").is_err());
        assert!(safe_symlink_target(root, &root.join("lib/a.so"), "/etc/passwd").is_err());
    }
}
