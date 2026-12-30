//! Remote images in project descriptions (badges, screenshots from GitHub, imgur,
//! shields.io…). The WebView may load images only from allowlisted protocols, so
//! the core fetches them: https only, public addresses only (every redirect is
//! re-resolved), at most 8 MB, and only real image bytes. Results are cached on disk.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex, OnceLock,
    },
    time::Duration,
};

use reqwest::redirect::Policy;
use sha1::{Digest, Sha1};

pub const MAX_IMAGE: usize = 8 << 20;
/// Maximum total size of cached remote images (`cache/rimg/`).
const MAX_CACHE_BYTES: u64 = 256 << 20;
/// Maximum number of cached remote image files (`cache/rimg/`).
const MAX_CACHE_FILES: usize = 1000;
/// Re-fetch cached remote images after 7 days.
const CACHE_TTL: Duration = Duration::from_secs(7 * 24 * 3600);
/// Concurrency cap so a page with 40 embedded images never saturates sockets/CPU.
const MAX_CONCURRENT_FETCHES: usize = 12;

fn fetch_sem() -> &'static tokio::sync::Semaphore {
    static S: OnceLock<tokio::sync::Semaphore> = OnceLock::new();
    S.get_or_init(|| tokio::sync::Semaphore::new(MAX_CONCURRENT_FETCHES))
}

fn inflight() -> &'static Mutex<HashMap<String, Arc<tokio::sync::Notify>>> {
    static M: OnceLock<Mutex<HashMap<String, Arc<tokio::sync::Notify>>>> = OnceLock::new();
    M.get_or_init(Default::default)
}

static WRITES_SINCE_PRUNE: AtomicU64 = AtomicU64::new(0);

fn client() -> &'static reqwest::Client {
    static C: OnceLock<reqwest::Client> = OnceLock::new();
    C.get_or_init(|| {
        reqwest::Client::builder()
            .user_agent(concat!("Lane/", env!("LANE_VERSION")))
            .redirect(Policy::custom(|a| {
                if a.previous().len() >= 5 || !crate::net::safe_public_https(a.url()) {
                    a.stop()
                } else {
                    a.follow()
                }
            }))
            .no_proxy()
            .https_only(true)
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(30))
            .dns_resolver(Arc::new(crate::net::PublicOnly))
            .build()
            .expect("failed to build image HTTP client")
    })
}

/// The MIME type of image bytes, or `None` if they are not an image we show.
pub fn sniff(b: &[u8]) -> Option<&'static str> {
    if b.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if b.starts_with(&[0xff, 0xd8, 0xff]) {
        Some("image/jpeg")
    } else if b.starts_with(b"GIF87a") || b.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if b.len() > 12 && &b[..4] == b"RIFF" && &b[8..12] == b"WEBP" {
        Some("image/webp")
    } else if b.len() > 12 && &b[4..8] == b"ftyp" && (&b[8..12] == b"avif" || &b[8..12] == b"avis")
    {
        Some("image/avif")
    } else if b.starts_with(&[0, 0, 1, 0]) {
        Some("image/x-icon")
    } else if b.starts_with(b"BM") {
        Some("image/bmp")
    } else {
        // SVG is inert inside <img>: no scripts, no external loads.
        let head = String::from_utf8_lossy(&b[..b.len().min(1024)]);
        let t = head.trim_start_matches('\u{feff}').trim_start();
        ((t.starts_with("<svg") || t.starts_with("<?xml") || t.starts_with("<!--"))
            && head.contains("<svg"))
        .then_some("image/svg+xml")
    }
}

fn cached(data_dir: &Path, url: &str) -> PathBuf {
    let h = Sha1::digest(url.as_bytes());
    let hex: String = h.iter().map(|b| format!("{b:02x}")).collect();
    data_dir.join("cache").join("rimg").join(hex)
}

/// Evicts oldest files (by modification time) in `dir` until both `max_files`
/// and `max_bytes` are satisfied.
pub(crate) fn prune_cache(dir: &Path, max_bytes: u64, max_files: usize) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<(std::time::SystemTime, u64, PathBuf)> = rd
        .flatten()
        .filter_map(|e| {
            let m = e.metadata().ok()?;
            if !m.is_file() {
                return None;
            }
            let t = m.modified().unwrap_or(std::time::UNIX_EPOCH);
            Some((t, m.len(), e.path()))
        })
        .collect();
    let mut total_bytes: u64 = entries.iter().map(|(_, len, _)| *len).sum();
    let mut total_files = entries.len();
    if total_bytes <= max_bytes && total_files <= max_files {
        return;
    }
    // Oldest first.
    entries.sort_by_key(|(t, _, _)| *t);
    for (_, len, path) in entries {
        if total_bytes <= max_bytes && total_files <= max_files {
            break;
        }
        if std::fs::remove_file(&path).is_ok() {
            total_bytes = total_bytes.saturating_sub(len);
            total_files = total_files.saturating_sub(1);
        }
    }
}

/// Bytes and MIME type of the image at `url` (`http://` is upgraded to https).
/// Deduplicates concurrent requests for the same URL, caps in-flight fetches, honors
/// a 7-day cache TTL, and lazily prunes the disk cache every 20 writes.
pub async fn get(data_dir: &Path, url: &str) -> Result<(Vec<u8>, &'static str), String> {
    let url = match url.strip_prefix("http://") {
        Some(rest) => format!("https://{rest}"),
        None => url.to_owned(),
    };
    let u = reqwest::Url::parse(&url).map_err(|_| "bad url")?;
    if !crate::net::safe_public_https(&u) {
        return Err("bad url".into());
    }
    let key = u.as_str().to_owned();
    let path = cached(data_dir, &key);

    let read_fresh = |p: PathBuf| async move {
        tokio::task::spawn_blocking(move || {
            let md = std::fs::metadata(&p).ok()?;
            if md
                .modified()
                .ok()
                .and_then(|t| t.elapsed().ok())
                .is_some_and(|age| age > CACHE_TTL)
            {
                return None;
            }
            let b = std::fs::read(&p).ok()?;
            let m = sniff(&b)?;
            Some((b, m))
        })
        .await
        .ok()
        .flatten()
    };

    if let Some(hit) = read_fresh(path.clone()).await {
        return Ok(hit);
    }

    // Singleflight deduplication: if another task is already downloading `key`, wait for it.
    let waiter = {
        let mut map = inflight().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(n) = map.get(&key) {
            Some(Arc::clone(n))
        } else {
            map.insert(key.clone(), Arc::new(tokio::sync::Notify::new()));
            None
        }
    };
    if let Some(n) = waiter {
        n.notified().await;
        if let Some(hit) = read_fresh(path.clone()).await {
            return Ok(hit);
        }
        // Fallback if the leader failed — let this caller try once.
        let mut map = inflight().lock().unwrap_or_else(|e| e.into_inner());
        map.entry(key.clone())
            .or_insert_with(|| Arc::new(tokio::sync::Notify::new()));
    }

    struct Cleanup(String);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            if let Some(n) = inflight()
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&self.0)
            {
                n.notify_waiters();
            }
        }
    }
    let _guard = Cleanup(key);

    let _permit = fetch_sem()
        .acquire()
        .await
        .map_err(|_| "fetch closed".to_owned())?;
    let mut res = client()
        .get(u)
        .header(
            "Accept",
            "image/avif,image/webp,image/svg+xml,image/*;q=0.8",
        )
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !res.status().is_success() {
        return Err(format!("HTTP {}", res.status().as_u16()));
    }
    if res.content_length().is_some_and(|n| n as usize > MAX_IMAGE) {
        return Err("too large".into());
    }
    let mut buf = Vec::new();
    while let Some(c) = res.chunk().await.map_err(|e| e.to_string())? {
        buf.extend_from_slice(&c);
        if buf.len() > MAX_IMAGE {
            return Err("too large".into());
        }
    }
    let mime = sniff(&buf).ok_or("not an image")?;
    let write_path = path;
    let write_buf = buf.clone();
    let should_prune = WRITES_SINCE_PRUNE.fetch_add(1, Ordering::Relaxed) % 20 == 19;
    let _ = tokio::task::spawn_blocking(move || {
        if let Some(dir) = write_path.parent() {
            let _ = std::fs::create_dir_all(dir);
            if crate::game::download::write_atomic(&write_path, &write_buf).is_ok() && should_prune
            {
                prune_cache(dir, MAX_CACHE_BYTES, MAX_CACHE_FILES);
            }
        }
    })
    .await;
    Ok((buf, mime))
}

#[cfg(test)]
mod tests {
    use super::{prune_cache, sniff};

    #[test]
    fn sniffs_images_only() {
        assert_eq!(sniff(b"\x89PNG\r\n\x1a\n...."), Some("image/png"));
        assert_eq!(sniff(b"GIF89a.."), Some("image/gif"));
        assert_eq!(sniff(b"RIFF\0\0\0\0WEBPVP8 "), Some("image/webp"));
        assert_eq!(
            sniff(b"<svg xmlns=\"http://www.w3.org/2000/svg\"></svg>"),
            Some("image/svg+xml")
        );
        assert_eq!(
            sniff(b"<?xml version=\"1.0\"?><svg></svg>"),
            Some("image/svg+xml")
        );
        assert_eq!(sniff(b"<!DOCTYPE html><html>"), None);
        assert_eq!(sniff(b"<?xml version=\"1.0\"?><feed/>"), None);
    }

    #[test]
    fn prune_cache_enforces_limits() {
        let dir = std::env::temp_dir().join(format!("fl-rimg-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        for i in 0..5u8 {
            std::fs::write(dir.join(format!("f{i}")), vec![i; 100]).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
        // Cap to 250 bytes and 3 files -> keeps newest 2 files (200 bytes).
        prune_cache(&dir, 250, 3);
        let mut left: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        left.sort();
        assert_eq!(left, vec!["f3", "f4"]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
