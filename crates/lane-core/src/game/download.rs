//! Concurrent downloader with SHA1 verification, retries and atomic writes.
//!
//! A file that already exists with the right hash (or the right size when no
//! hash is known) is skipped, so re-running an install is cheap.

use std::{
    collections::HashSet,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};

use futures_util::{stream, StreamExt};
use sha1::{Digest, Sha1};

use crate::CoreError;

pub const CONCURRENCY: usize = 8;
pub(crate) const ATTEMPTS: u32 = 3;

#[derive(Debug, Clone)]
pub struct Task {
    pub url: String,
    pub path: PathBuf,
    /// Lowercase hex; empty when unknown.
    pub sha1: String,
    pub size: u64,
}

/// Shared counters the UI can poll while an install runs.
pub struct Progress {
    pub total_files: AtomicU64,
    pub done_files: AtomicU64,
    pub total_bytes: AtomicU64,
    pub done_bytes: AtomicU64,
    stage: std::sync::Mutex<&'static str>,
    /// Change hook installed by [`Progress::attach`]; `None` for standalone
    /// counters the UI cannot see (nested installs).
    notify: std::sync::Mutex<Option<Notify>>,
    /// Created at instantiation; counter events are throttled against it.
    epoch: Instant,
    /// Milliseconds since `epoch` of the last counter emission; `u64::MAX`
    /// until the first one, so the first counter change always goes out.
    last_emit_ms: AtomicU64,
    /// Cooperative cancellation flag set by `game.cancel` / task cancellation.
    cancelled: AtomicBool,
}

/// A subscriber of progress snapshots (the core's event bus).
type Notify = Arc<dyn Fn(serde_json::Value) + Send + Sync>;

/// Minimum gap between counter-driven events; stage changes ignore it.
const EMIT_EVERY: u64 = 250;

impl Default for Progress {
    fn default() -> Self {
        Self {
            total_files: AtomicU64::new(0),
            done_files: AtomicU64::new(0),
            total_bytes: AtomicU64::new(0),
            done_bytes: AtomicU64::new(0),
            stage: std::sync::Mutex::new(""),
            notify: std::sync::Mutex::new(None),
            epoch: Instant::now(),
            last_emit_ms: AtomicU64::new(u64::MAX),
            cancelled: AtomicBool::new(false),
        }
    }
}

impl Progress {
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        self.set_stage("cancelled");
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    pub fn add_totals(&self, files: u64, bytes: u64) {
        self.total_files.fetch_add(files, Ordering::Relaxed);
        self.total_bytes.fetch_add(bytes, Ordering::Relaxed);
        self.totals_ready();
    }

    pub fn set_stage(&self, stage: &'static str) {
        *self.stage.lock().unwrap_or_else(|e| e.into_inner()) = stage;
        self.fire(true);
    }

    /// Sends every meaningful change of this counter to the bus under `key`:
    /// stages at once, counter updates at most one per [`EMIT_EVERY`].
    pub(crate) fn attach(&self, events: Arc<crate::events::Events>, key: String) {
        *self.notify.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(move |v| {
            events.send(crate::events::Event::GameProgress {
                key: key.clone(),
                progress: v,
            });
        }));
    }

    /// One file finished downloading or copying.
    pub fn file_done(&self, bytes: u64) {
        self.done_bytes.fetch_add(bytes, Ordering::Relaxed);
        self.done_files.fetch_add(1, Ordering::Relaxed);
        self.fire(false);
    }

    /// One file was already valid: it leaves the byte totals.
    pub fn file_skipped(&self, size: u64) {
        // Plain CAS loop: `fetch_update` is deprecated on newer toolchains, `try_update` is too new for MSRV.
        let mut cur = self.total_bytes.load(Ordering::Relaxed);
        while let Err(v) = self.total_bytes.compare_exchange_weak(
            cur,
            cur.saturating_sub(size),
            Ordering::Relaxed,
            Ordering::Relaxed,
        ) {
            cur = v;
        }
        self.done_files.fetch_add(1, Ordering::Relaxed);
        self.fire(false);
    }

    /// The totals are known: one immediate event, so the UI gets `0/N` at once.
    pub fn totals_ready(&self) {
        self.fire(true);
    }

    pub fn snapshot(&self) -> serde_json::Value {
        serde_json::json!({
            "stage": *self.stage.lock().unwrap_or_else(|e| e.into_inner()),
            "total_files": self.total_files.load(Ordering::Relaxed),
            "done_files": self.done_files.load(Ordering::Relaxed),
            "total_bytes": self.total_bytes.load(Ordering::Relaxed),
            "done_bytes": self.done_bytes.load(Ordering::Relaxed),
            "cancelled": self.is_cancelled(),
        })
    }

    /// Sends a snapshot through the hook. Counter updates race through
    /// `compare_exchange`, so among concurrent downloaders exactly one wins
    /// per window; `force` (stages, first totals) bypasses the throttle.
    fn fire(&self, force: bool) {
        let hook = self
            .notify
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let Some(hook) = hook else { return };
        let now = self.epoch.elapsed().as_millis() as u64;
        if force {
            self.last_emit_ms.store(now, Ordering::Relaxed);
        } else {
            let mut seen = self.last_emit_ms.load(Ordering::Relaxed);
            loop {
                if seen != u64::MAX && now.saturating_sub(seen) < EMIT_EVERY {
                    return;
                }
                match self.last_emit_ms.compare_exchange(
                    seen,
                    now,
                    Ordering::Relaxed,
                    Ordering::Relaxed,
                ) {
                    Ok(_) => break,
                    Err(actual) => seen = actual,
                }
            }
        }
        hook(self.snapshot());
    }
}

pub fn sha1_hex(bytes: &[u8]) -> String {
    let d = Sha1::digest(bytes);
    d.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn sha1_file(path: &Path) -> std::io::Result<String> {
    let mut f = std::fs::File::open(path)?;
    let mut h = Sha1::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// True when `path` already holds the expected content (never accepting 0-byte unknown files).
pub fn is_valid(path: &Path, sha1: &str, size: u64) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    if size > 0 && meta.len() != size {
        return false;
    }
    if sha1.is_empty() {
        return meta.len() > 0;
    }
    sha1_file(path).is_ok_and(|h| h.eq_ignore_ascii_case(sha1))
}

/// Downloads one file with streaming SHA-1 + size validation and cooperative cancellation.
/// `Ok(None)` means it was already valid and skipped.
async fn fetch_one(
    http: &reqwest::Client,
    t: &Task,
    mirror: &crate::mirror::Rule,
    progress: &Progress,
) -> Result<Option<u64>, CoreError> {
    if progress.is_cancelled() {
        return Err(CoreError::msg("Загрузка отменена"));
    }
    let path_check = t.path.clone();
    let sha_check = t.sha1.clone();
    let sz_check = t.size;
    let valid = tokio::task::spawn_blocking(move || is_valid(&path_check, &sha_check, sz_check))
        .await
        .unwrap_or(false);
    if valid {
        return Ok(None);
    }
    let urls = crate::mirror::attempts(mirror, &t.url);
    let mut last = None;
    let mut prev_url: Option<&str> = None;
    for (attempt, url) in urls.iter().enumerate() {
        if progress.is_cancelled() {
            return Err(CoreError::msg("Загрузка отменена"));
        }
        // Skip redundant retry on the exact same URL if the previous attempt was a hard 404/410.
        if prev_url == Some(url.as_str())
            && last
                .as_ref()
                .is_some_and(|e: &CoreError| e.to_string().contains("HTTP 404"))
        {
            continue;
        }
        prev_url = Some(url.as_str());
        if attempt > 0 {
            let delay = (400u64 * (1u64 << attempt.min(4))).min(4000);
            tokio::time::sleep(Duration::from_millis(delay)).await;
        }
        match try_fetch(http, url, t, progress).await {
            Ok(n) => return Ok(Some(n)),
            Err(e) => {
                if progress.is_cancelled() {
                    return Err(CoreError::msg("Загрузка отменена"));
                }
                last = Some(e);
            }
        }
    }
    Err(last.unwrap_or_else(|| CoreError::msg("download failed")))
}

async fn try_fetch(
    http: &reqwest::Client,
    url: &str,
    t: &Task,
    progress: &Progress,
) -> Result<u64, CoreError> {
    let bounded = (url != t.url).then_some(crate::mirror::MIRROR_ANSWER);
    let mut resp = crate::mirror::get(http, url, bounded).await?;
    let st = resp.status();
    if st.as_u16() == 429 || st.as_u16() == 503 {
        if let Some(secs) = resp
            .headers()
            .get(reqwest::header::RETRY_AFTER)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.trim().parse::<u64>().ok())
        {
            tokio::time::sleep(Duration::from_secs(secs.min(10))).await;
        }
        return Err(CoreError::msg(format!("HTTP {} for {url}", st.as_u16())));
    }
    if !st.is_success() {
        return Err(CoreError::msg(format!("HTTP {} for {url}", st.as_u16())));
    }
    if let Some(dir) = t.path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut tmp_os = t.path.as_os_str().to_owned();
    tmp_os.push(format!(".{}.tmp", uuid::Uuid::new_v4()));
    let tmp = PathBuf::from(tmp_os);
    let stream_res = async {
        let mut f = std::fs::File::create(&tmp)?;
        let mut hasher = Sha1::new();
        let mut got = 0u64;
        while let Some(chunk) = resp.chunk().await? {
            if progress.is_cancelled() {
                return Err(CoreError::msg("Загрузка отменена"));
            }
            f.write_all(&chunk)?;
            hasher.update(&chunk);
            got += chunk.len() as u64;
        }
        drop(f);
        if t.size > 0 && got != t.size {
            return Err(CoreError::msg(format!(
                "size mismatch ({got} != {}): {url}",
                t.size
            )));
        }
        if got == 0 {
            return Err(CoreError::msg(format!("empty download: {url}")));
        }
        if !t.sha1.is_empty() {
            let hex: String = hasher
                .finalize()
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect();
            if !hex.eq_ignore_ascii_case(&t.sha1) {
                return Err(CoreError::msg(format!("checksum mismatch: {url}")));
            }
        }
        if let Err(e) = crate::fs_safe::replace_atomic(&tmp, &t.path) {
            // Another concurrent worker may have placed the exact same verified artifact.
            if is_valid(&t.path, &t.sha1, t.size) {
                let _ = std::fs::remove_file(&tmp);
                return Ok(got);
            }
            return Err(e.into());
        }
        Ok(got)
    }
    .await;
    if stream_res.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    stream_res
}

/// Write to a unique `<file>.<uuid>.tmp` file and atomically replace `path`.
/// Uses Windows rename retry without per-asset `fsync` storms (state JSON uses `store::save`).
pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(format!(".{}.tmp", uuid::Uuid::new_v4()));
    let tmp = PathBuf::from(tmp);
    let res = (|| -> std::io::Result<()> {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        drop(f);
        crate::fs_safe::replace_atomic(&tmp, path)
    })();
    if res.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    res
}

/// Downloads all tasks, at most [`CONCURRENCY`] at a time (deduplicated by target path).
/// Stops promptly when `progress.cancel()` is invoked or on first unrecoverable error.
pub async fn fetch_all(
    http: &reqwest::Client,
    tasks: Vec<Task>,
    progress: Arc<Progress>,
    mirror: &crate::mirror::Rule,
) -> Result<(), CoreError> {
    let mut seen_paths = HashSet::with_capacity(tasks.len());
    let tasks: Vec<Task> = tasks
        .into_iter()
        .filter(|t| seen_paths.insert(t.path.clone()))
        .collect();
    progress.add_totals(tasks.len() as u64, tasks.iter().map(|t| t.size).sum());
    let mut results = stream::iter(tasks)
        .map(|t| {
            let progress = Arc::clone(&progress);
            async move {
                match fetch_one(http, &t, mirror, &progress).await? {
                    Some(n) => {
                        // When metadata omitted `size` (0), add actual downloaded bytes to total
                        // so `done_bytes` never exceeds `total_bytes`.
                        if t.size == 0 {
                            progress.total_bytes.fetch_add(n, Ordering::Relaxed);
                        }
                        progress.file_done(n);
                    }
                    None => progress.file_skipped(t.size),
                }
                Ok::<_, CoreError>(())
            }
        })
        .buffer_unordered(CONCURRENCY);
    while let Some(r) = results.next().await {
        r?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_hook_emits_stages_now_and_throttles_counters() {
        let events = Arc::new(crate::events::Events::default());
        let mut rx = events.subscribe();
        let p = Progress::default();
        p.attach(Arc::clone(&events), "k".into());

        // Two fast counter updates collapse into one event: the first goes
        // out (nothing emitted before), the second is throttled.
        p.file_done(1);
        p.file_done(1);
        match rx.blocking_recv().unwrap() {
            crate::events::Event::GameProgress { key, progress } => {
                assert_eq!(key, "k");
                // The first update wins the throttle race, so the one event
                // carries the state right after that single file.
                assert_eq!(progress["done_files"].as_u64(), Some(1));
            }
            ev => panic!("unexpected event: {ev:?}"),
        }
        assert!(rx.try_recv().is_err(), "the fast pair emitted one event");

        // After the throttle window the next counter update goes out.
        std::thread::sleep(std::time::Duration::from_millis(EMIT_EVERY + 60));
        p.file_done(1);
        assert!(matches!(
            rx.blocking_recv().unwrap(),
            crate::events::Event::GameProgress { .. }
        ));

        // Stages and the first totals bypass the throttle.
        p.set_stage("done");
        assert!(matches!(
            rx.blocking_recv().unwrap(),
            crate::events::Event::GameProgress { .. }
        ));
        p.totals_ready();
        assert!(matches!(
            rx.blocking_recv().unwrap(),
            crate::events::Event::GameProgress { .. }
        ));
    }

    #[test]
    fn progress_without_a_hook_stays_silent_and_correct() {
        let p = Progress::default();
        p.set_stage("game");
        p.total_bytes.store(20, Ordering::Relaxed);
        p.file_done(10);
        p.file_skipped(5);
        p.totals_ready();
        assert_eq!(p.snapshot()["stage"], "game");
        assert_eq!(p.snapshot()["done_files"].as_u64(), Some(2));
        assert_eq!(p.snapshot()["done_bytes"].as_u64(), Some(10));
        assert_eq!(p.snapshot()["total_bytes"].as_u64(), Some(15));
    }

    #[test]
    fn sha1_known_value() {
        assert_eq!(sha1_hex(b"abc"), "a9993e364706816aba3e25717850c26c9cd0d89d");
    }

    #[test]
    fn existing_file_is_validated() {
        let dir = std::env::temp_dir().join(format!("fl-dl-{}", uuid::Uuid::new_v4()));
        let p = dir.join("a/b.txt");
        write_atomic(&p, b"abc").unwrap();
        assert!(is_valid(&p, "a9993e364706816aba3e25717850c26c9cd0d89d", 3));
        assert!(!is_valid(&p, "0000000000000000000000000000000000000000", 3));
        assert!(!is_valid(&p, "", 4));
        assert!(is_valid(&p, "", 0));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn valid_files_are_not_downloaded_again() {
        let dir = std::env::temp_dir().join(format!("fl-dl-{}", uuid::Uuid::new_v4()));
        let p = dir.join("x.txt");
        write_atomic(&p, b"abc").unwrap();
        let progress = Arc::new(Progress::default());
        let task = Task {
            // Unreachable on purpose: a skipped file must not touch the network.
            url: "http://127.0.0.1:9/never".into(),
            path: p,
            sha1: "a9993e364706816aba3e25717850c26c9cd0d89d".into(),
            size: 3,
        };
        fetch_all(
            &reqwest::Client::new(),
            vec![task],
            Arc::clone(&progress),
            &crate::mirror::Rule::Never,
        )
        .await
        .unwrap();
        assert_eq!(progress.done_files.load(Ordering::Relaxed), 1);
        assert_eq!(progress.total_bytes.load(Ordering::Relaxed), 0);
        assert_eq!(progress.done_bytes.load(Ordering::Relaxed), 0);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
