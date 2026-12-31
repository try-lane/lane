//! Discord Rich Presence: displays active instance, game version, and elapsed
//! session time on the user's Discord profile. Disabled until enabled in settings.
//!
//! Local programs communicate with a running Discord client over an IPC pipe
//! (named pipe on Windows, Unix socket on macOS/Linux) using a framed-JSON
//! protocol: 8-byte little-endian header (`[opcode: u32][length: u32]`) followed
//! by UTF-8 JSON.
//!
//! No worker thread is spawned while unused. When idle it blocks without timers;
//! while connected it uses single-handle request/response I/O and probes pipe
//! liveness periodically to detect Discord restarts.
//!
//! The application ID comes from `LANE_DISCORD_CLIENT_ID` (runtime env or build
//! time); art asset `lane` is the brand icon (used as the small corner badge when
//! an instance provides a public `https://` icon URL, or as the primary icon otherwise).
//! Plugins with `rich_presence` permission may override text and `large_image`.

use std::{
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{
        mpsc::{self, Sender},
        Mutex, Weak,
    },
    time::{Duration, Instant},
};

use serde::Deserialize;
use serde_json::{json, Value};

use crate::{actions::ActionRegistry, instances, store, Core, CoreError, Permission as P};

/// Discord's own limit for `details`, `state` and the asset tooltips, in characters.
const LIMIT: usize = 128;
/// Largest frame accepted from Discord (the handshake reply is a few hundred bytes).
const MAX_FRAME: usize = 256 * 1024;
/// How often to look for Discord again while a game runs and it is not there.
const RETRY: Duration = Duration::from_secs(10);
/// How often to check if Discord closed while a game is running and connected.
const LIVENESS: Duration = Duration::from_secs(15);
/// Maximum wait for Discord to answer a handshake or `SET_ACTIVITY`.
const IO_TIMEOUT: Duration = Duration::from_secs(5);
/// The activity's picture: an art asset of the Discord application by that key.
const ART: &str = "lane";
/// Default link for the subtle Rich Presence action button.
const DEFAULT_SITE_URL: &str = "https://github.com/try-lane/lane";

/// Discord IPC wire opcodes.
const OP_HANDSHAKE: u32 = 0;
const OP_FRAME: u32 = 1;
const OP_CLOSE: u32 = 2;
const OP_PING: u32 = 3;
const OP_PONG: u32 = 4;

/// Discord application ID for Rich Presence. Runtime env overrides the build-time value.
pub fn client_id() -> Option<String> {
    std::env::var("LANE_DISCORD_CLIENT_ID")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            option_env!("LANE_DISCORD_CLIENT_ID")
                .filter(|s| !s.trim().is_empty())
                .map(str::to_owned)
        })
}

fn site_url() -> Option<String> {
    if std::env::var("LANE_DISCORD_BUTTON")
        .ok()
        .is_some_and(|v| v == "0" || v.eq_ignore_ascii_case("false"))
    {
        return None;
    }
    let u = std::env::var("LANE_SITE_URL")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            option_env!("LANE_SITE_URL")
                .filter(|s| !s.trim().is_empty())
                .map(str::to_owned)
        })
        .unwrap_or_else(|| DEFAULT_SITE_URL.to_owned());
    u.starts_with("https://").then_some(u)
}

fn is_https_url(s: &str) -> bool {
    let s = s.trim();
    s.starts_with("https://")
        && s.len() > "https://".len()
        && s.len() <= 512
        && !s.chars().any(|c| c.is_control() || c.is_whitespace())
}

/// Where Discord clients listen, the stable client first: `discord-ipc-{0..9}`,
/// including Linux Flatpak and Snap sandbox directories.
pub fn pipes() -> Vec<PathBuf> {
    if cfg!(windows) {
        return (0..10)
            .map(|n| PathBuf::from(format!(r"\\.\pipe\discord-ipc-{n}")))
            .collect();
    }
    let base = if cfg!(target_os = "macos") {
        std::env::var("TMPDIR").unwrap_or_else(|_| "/tmp".into())
    } else {
        std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| "/tmp".into())
    };
    let root = Path::new(base.trim_end_matches('/'));
    let mut dirs = vec![root.to_path_buf()];
    if cfg!(target_os = "linux") {
        dirs.push(root.join("app/com.discordapp.Discord"));
        dirs.push(root.join("snap.discord"));
    }
    let mut out = Vec::with_capacity(dirs.len() * 10);
    for dir in dirs {
        for n in 0..10 {
            out.push(dir.join(format!("discord-ipc-{n}")));
        }
    }
    out
}

// ---------- Protocol ----------

/// One Discord IPC packet: 4-byte LE opcode, 4-byte LE length, then UTF-8 JSON.
/// Written in a single `write_all` call so named-pipe message writes stay atomic.
fn write_frame(out: &mut dyn Write, op: u32, message: &Value) -> io::Result<()> {
    let body = serde_json::to_vec(message)?;
    let mut packet = Vec::with_capacity(8 + body.len());
    packet.extend_from_slice(&op.to_le_bytes());
    packet.extend_from_slice(&(body.len() as u32).to_le_bytes());
    packet.extend_from_slice(&body);
    out.write_all(&packet)?;
    out.flush()
}

fn read_frame(input: &mut dyn Read) -> io::Result<(u32, Value)> {
    let mut head = [0u8; 8];
    input.read_exact(&mut head)?;
    let op = u32::from_le_bytes([head[0], head[1], head[2], head[3]]);
    let len = u32::from_le_bytes([head[4], head[5], head[6], head[7]]) as usize;
    if len > MAX_FRAME {
        return Err(io::Error::other("Discord sent an oversized frame"));
    }
    let mut body = vec![0u8; len];
    input.read_exact(&mut body)?;
    let v = if len == 0 {
        Value::Null
    } else {
        serde_json::from_slice(&body)?
    };
    Ok((op, v))
}

/// Reads the next `OP_FRAME` payload, answering `OP_PING` with `OP_PONG` and
/// turning `OP_CLOSE` into a clean disconnect error.
fn read_reply<S: Read + Write>(stream: &mut S) -> io::Result<Value> {
    for _ in 0..8 {
        let (op, body) = read_frame(stream)?;
        match op {
            OP_FRAME => return Ok(body),
            OP_PING => {
                write_frame(stream, OP_PONG, &body)?;
            }
            OP_PONG => {}
            OP_CLOSE => {
                return Err(io::Error::new(
                    io::ErrorKind::ConnectionReset,
                    "Discord closed the pipe",
                ));
            }
            other => {
                return Err(io::Error::other(format!(
                    "Unexpected Discord IPC opcode {other}"
                )));
            }
        }
    }
    Err(io::Error::other("Discord sent too many control frames"))
}

/// Presents the application on an open pipe. `Err` when the other end is not
/// a Discord client or does not answer the handshake.
fn handshake<S: Read + Write>(stream: &mut S, client_id: &str) -> Result<(), String> {
    write_frame(
        stream,
        OP_HANDSHAKE,
        &json!({ "v": 1, "client_id": client_id }),
    )
    .map_err(|e| e.to_string())?;
    let reply = read_reply(stream).map_err(|e| e.to_string())?;
    if reply["cmd"] == "DISPATCH" && reply["evt"] == "READY" {
        Ok(())
    } else {
        Err(format!("Discord refused the handshake: {reply}"))
    }
}

/// Shows `activity` for this process on the user's profile, or clears it when
/// `None`. Sent in the name of our own process id, as the protocol requires.
fn set_activity<S: Read + Write>(stream: &mut S, activity: Option<&Value>) -> io::Result<()> {
    let nonce = uuid::Uuid::new_v4().to_string();
    write_frame(
        stream,
        OP_FRAME,
        &json!({
            "cmd": "SET_ACTIVITY",
            "args": { "pid": std::process::id(), "activity": activity },
            "nonce": nonce,
        }),
    )?;
    let _ = read_reply(stream)?;
    Ok(())
}

// ---------- The pipe ----------

enum Stream {
    #[cfg(windows)]
    Pipe(std::fs::File),
    #[cfg(unix)]
    Unix(std::os::unix::net::UnixStream),
}

impl Stream {
    fn open(path: &Path) -> io::Result<Self> {
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            // SECURITY_IDENTIFICATION: whoever is on the other end may look at
            // our token but never act as us.
            const SECURITY_IDENTIFICATION: u32 = 0x0001_0000;
            Ok(Self::Pipe(
                std::fs::OpenOptions::new()
                    .read(true)
                    .write(true)
                    .security_qos_flags(SECURITY_IDENTIFICATION)
                    .open(path)?,
            ))
        }
        #[cfg(unix)]
        {
            let s = std::os::unix::net::UnixStream::connect(path)?;
            s.set_read_timeout(Some(IO_TIMEOUT))?;
            s.set_write_timeout(Some(IO_TIMEOUT))?;
            Ok(Self::Unix(s))
        }
    }

    /// Waits up to `IO_TIMEOUT` for bytes to become readable on Windows so a
    /// misbehaving peer can never hang a synchronous `ReadFile` forever.
    #[cfg(windows)]
    fn wait_readable(&self) -> io::Result<()> {
        let Self::Pipe(file) = self;
        let deadline = Instant::now() + IO_TIMEOUT;
        loop {
            match peek_pipe(file)? {
                n if n > 0 => return Ok(()),
                _ if Instant::now() >= deadline => {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "Discord did not answer in time",
                    ));
                }
                _ => std::thread::sleep(Duration::from_millis(20)),
            }
        }
    }

    /// Non-blocking liveness probe (also answers any unsolicited PING frames).
    fn is_alive(&mut self) -> bool {
        #[cfg(windows)]
        {
            let Self::Pipe(file) = self;
            match peek_pipe(file) {
                Ok(0) => true,
                Ok(_) => {
                    // Drain any unsolicited frame (e.g. PING / CLOSE).
                    match read_frame(self) {
                        Ok((OP_PING, body)) => write_frame(self, OP_PONG, &body).is_ok(),
                        Ok((OP_CLOSE, _)) => false,
                        Ok(_) => true,
                        Err(_) => false,
                    }
                }
                Err(_) => false,
            }
        }
        #[cfg(unix)]
        {
            let frame = {
                let Self::Unix(s) = self;
                if s.set_nonblocking(true).is_err() {
                    return false;
                }
                let mut head = [0u8; 8];
                let probe = loop {
                    match s.read(&mut head) {
                        Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                        other => break other,
                    }
                };
                let _ = s.set_nonblocking(false);
                let _ = s.set_read_timeout(Some(IO_TIMEOUT));
                match probe {
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => return true,
                    Ok(0) | Err(_) => return false,
                    Ok(n) => {
                        if n < 8 && s.read_exact(&mut head[n..]).is_err() {
                            return false;
                        }
                        let op = u32::from_le_bytes([head[0], head[1], head[2], head[3]]);
                        let len = u32::from_le_bytes([head[4], head[5], head[6], head[7]]) as usize;
                        if len > MAX_FRAME {
                            return false;
                        }
                        let mut body = vec![0u8; len];
                        if s.read_exact(&mut body).is_err() {
                            return false;
                        }
                        let v = if len == 0 {
                            Value::Null
                        } else {
                            let Ok(v) = serde_json::from_slice::<Value>(&body) else {
                                return false;
                            };
                            v
                        };
                        (op, v)
                    }
                }
            };
            match frame {
                (OP_PING, body) => write_frame(self, OP_PONG, &body).is_ok(),
                (OP_CLOSE, _) => false,
                _ => true,
            }
        }
    }
}

#[cfg(windows)]
fn peek_pipe(file: &std::fs::File) -> io::Result<u32> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::System::Pipes::PeekNamedPipe;
    let mut avail: u32 = 0;
    // SAFETY: `file` is a valid open pipe handle; `avail` is a valid out-pointer.
    let ok = unsafe {
        PeekNamedPipe(
            file.as_raw_handle(),
            std::ptr::null_mut(),
            0,
            std::ptr::null_mut(),
            &mut avail,
            std::ptr::null_mut(),
        )
    };
    if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(avail)
    }
}

impl Read for Stream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        #[cfg(windows)]
        {
            self.wait_readable()?;
            let Self::Pipe(file) = self;
            file.read(buf)
        }
        #[cfg(unix)]
        {
            let Self::Unix(s) = self;
            s.read(buf)
        }
    }
}

impl Write for Stream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        #[cfg(windows)]
        {
            let Self::Pipe(file) = self;
            file.write(buf)
        }
        #[cfg(unix)]
        {
            let Self::Unix(s) = self;
            s.write(buf)
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        #[cfg(windows)]
        {
            let Self::Pipe(file) = self;
            file.flush()
        }
        #[cfg(unix)]
        {
            let Self::Unix(s) = self;
            s.flush()
        }
    }
}

/// A connected Discord client. Dropping it closes the pipe, and Discord forgets
/// the activity with it.
struct Connection {
    stream: Stream,
}

impl Connection {
    /// Handshakes with the first Discord client that answers.
    fn open(client_id: &str) -> Result<Self, String> {
        let mut last = "Discord is not running".to_owned();
        for path in pipes() {
            let mut stream = match Stream::open(&path) {
                Ok(stream) => stream,
                Err(e) => {
                    last = e.to_string();
                    continue;
                }
            };
            if let Err(e) = handshake(&mut stream, client_id) {
                last = e;
                continue;
            }
            return Ok(Self { stream });
        }
        Err(last)
    }

    fn activity(&mut self, activity: Option<&Value>) -> io::Result<()> {
        set_activity(&mut self.stream, activity)
    }

    fn is_alive(&mut self) -> bool {
        self.stream.is_alive()
    }
}

// ---------- What to show ----------

/// Discord's limits: at most `LIMIT` characters, none of them control ones.
fn clip(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_control())
        .take(LIMIT)
        .collect()
}

/// `"fabric"` → `"Fabric"`.
fn titled(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

/// A line a plugin reworded; `None` keeps the launcher's own text.
pub type Text = Option<String>;
/// Per running instance overrides set by plugins.
#[derive(Clone, Default)]
pub struct Override {
    pub details: Text,
    pub state: Text,
    pub large_image: Text,
}
pub(crate) type Overrides = std::collections::BTreeMap<String, Override>;

/// The game (or launcher menu when `discord_idle` is on) to show right now.
/// The newest running game wins; `None` when the setting is off or nothing runs.
fn wanted(core: &Core) -> Option<(String, Value)> {
    let settings = core.settings().ok()?;
    if !settings.discord {
        return None;
    }
    let Some((id, began)) = core.game_running.sessions().pop() else {
        if !settings.discord_idle {
            return None;
        }
        let mut activity = json!({
            "details": "В меню",
            "state": "Lane",
            "timestamps": { "start": core.started_unix },
            "assets": { "large_image": ART, "large_text": "Lane" },
        });
        if let Some(url) = site_url() {
            activity["buttons"] = json!([{ "label": "Download Lane", "url": url }]);
        }
        return Some(("_idle".into(), activity));
    };
    let all: instances::InstanceStore = store::load(&core.path("instances.json")).ok()?;
    let inst = all.instances.iter().find(|i| i.id == id)?;
    let mut own = format!(
        "Minecraft {}{}",
        inst.version,
        match inst.loader.as_str() {
            "" | "vanilla" => String::new(),
            other => format!(
                " · {}",
                titled(crate::modrinth::loader_name(other).unwrap_or(other))
            ),
        }
    );
    if let Some(meta) = core.game_running.session_meta(&id) {
        if let Some(srv) = meta
            .server
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            if settings.discord_hide_server {
                own.push_str(" · Мультиплеер");
            } else {
                own.push_str(" · ");
                own.push_str(srv);
            }
        } else if let Some(w) = meta
            .world
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            own.push_str(" · ");
            own.push_str(w);
        }
    }
    let ov = core
        .discord_text
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&id)
        .cloned()
        .unwrap_or_default();
    let custom_art = ov
        .large_image
        .as_deref()
        .filter(|u| is_https_url(u))
        .or_else(|| is_https_url(&inst.icon_url).then_some(inst.icon_url.as_str()));
    let assets = if let Some(img) = custom_art {
        json!({
            "large_image": img,
            "large_text": clip(&inst.name),
            "small_image": ART,
            "small_text": "Lane",
        })
    } else {
        json!({
            "large_image": ART,
            "large_text": "Lane",
        })
    };
    let mut activity = json!({
        "details": clip(ov.details.as_deref().unwrap_or(&inst.name)),
        "state": clip(ov.state.as_deref().unwrap_or(&own)),
        "timestamps": { "start": began },
        "assets": assets,
    });
    if let Some(url) = site_url() {
        activity["buttons"] = json!([{ "label": "Download Lane", "url": url }]);
    }
    Some((id, activity))
}

/// Forgets the reworded texts of games that are no longer running.
fn prune(core: &Core) {
    let (running, _) = core.game_running.list();
    core.discord_text
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .retain(|id, _| running.contains(id));
}

// ---------- The worker ----------

/// Keeps Discord in step with what should be shown. Everything blocking —
/// opening the pipe, writing — happens here, never on a core thread.
fn run(core: Weak<Core>, rx: mpsc::Receiver<()>) {
    let mut connection: Option<Connection> = None;
    // What Discord was last told, so an unchanged game is not sent again.
    let mut shown: Option<Value> = None;
    let mut retry_at = Instant::now();
    loop {
        let Some(this) = core.upgrade() else {
            return; // the launcher is gone; the pipe closes with this thread
        };
        prune(&this);
        let want = wanted(&this);
        drop(this);
        if let Some((_, activity)) = &want {
            if let Some(open) = connection.as_mut() {
                if !open.is_alive() {
                    connection = None;
                    shown = None;
                }
            }
            if connection.is_none() && Instant::now() >= retry_at {
                retry_at = Instant::now() + RETRY;
                if let Some(open) = client_id().and_then(|id| Connection::open(&id).ok()) {
                    connection = Some(open);
                    shown = None;
                }
            }
            if let Some(open) = connection.as_mut() {
                if shown.as_ref() != Some(activity) {
                    match open.activity(Some(activity)) {
                        Ok(()) => shown = Some(activity.clone()),
                        // The pipe broke; the retry timer brings it back.
                        Err(_) => {
                            connection = None;
                            shown = None;
                        }
                    }
                }
            }
        } else if let Some(open) = connection.as_mut() {
            // Nothing to show: clear once and drop the pipe so Discord forgets it cleanly.
            if shown.take().is_some() {
                let _ = open.activity(None);
            }
            connection = None;
        }
        if want.is_some() && connection.is_none() {
            if client_id().is_none() {
                // No Discord application id configured: park without waking every 10s.
                if rx.recv().is_err() {
                    return;
                }
            } else {
                // A missing Discord: look again on the retry timer.
                match rx.recv_timeout(RETRY) {
                    Ok(()) | Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(mpsc::RecvTimeoutError::Disconnected) => return,
                }
            }
        } else if want.is_some() {
            // Connected during a game: check pipe liveness periodically in case Discord restarts.
            match rx.recv_timeout(LIVENESS) {
                Ok(()) | Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
            }
        } else {
            // Idle: block without a timer, zero wake-ups.
            if rx.recv().is_err() {
                return;
            }
        }
    }
}

/// How the core wakes the worker.
#[derive(Default)]
pub(crate) struct Worker {
    /// The worker's inbox; `None` until the worker is first needed.
    tx: Mutex<Option<Sender<()>>>,
}

impl Worker {
    /// Tells the worker that something it shows may have changed. It starts
    /// the worker the first time the setting is on; with the setting off and
    /// no worker yet there is nothing to tell.
    pub(crate) fn wake(&self, core: &Weak<Core>) {
        let on = client_id().is_some()
            && core
                .upgrade()
                .is_some_and(|c| c.settings().map(|s| s.discord).unwrap_or(false));
        let mut tx = self.tx.lock().unwrap_or_else(|e| e.into_inner());
        if tx.is_none() && on {
            let (sender, rx) = mpsc::channel();
            let spawned = std::thread::Builder::new()
                .name("lane-discord".into())
                .spawn({
                    let core = Weak::clone(core);
                    move || run(core, rx)
                })
                .is_ok();
            if spawned {
                *tx = Some(sender);
            }
        }
        if let Some(tx) = tx.as_ref() {
            let _ = tx.send(());
        }
    }
}

// ---------- Actions ----------

fn args<T: serde::de::DeserializeOwned>(v: Value) -> Result<T, CoreError> {
    let v = if v.is_null() { json!({}) } else { v };
    serde_json::from_value(v).map_err(|e| CoreError::BadArgs(e.to_string()))
}

/// The running game named, else the only one running; an error when not running or ambiguous.
fn target(core: &Core, named: Option<String>) -> Result<String, CoreError> {
    if let Some(id) = named {
        if !core.game_running.is_running(&id) {
            return Err(CoreError::msg("Эта сборка сейчас не запущена"));
        }
        return Ok(id);
    }
    let mut running: Vec<String> = core
        .game_running
        .sessions()
        .into_iter()
        .map(|(id, _)| id)
        .collect();
    match running.len() {
        1 => Ok(running.remove(0)),
        0 => Err(CoreError::msg("Сначала запустите игру")),
        _ => Err(CoreError::msg(
            "Запущено несколько игр: укажите сборку в аргументе instance",
        )),
    }
}

/// One optional line: at most `LIMIT` characters, no control characters.
fn line(v: Option<Value>) -> Result<Text, CoreError> {
    match v {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => {
            let clean = clip(&s);
            Ok((!clean.is_empty()).then_some(clean))
        }
        Some(_) => Err(CoreError::BadArgs(
            "details и state должны быть строками".into(),
        )),
    }
}

pub(crate) fn register(r: &mut ActionRegistry) {
    // What the Settings screen needs to know before switching it on.
    r.register("discord.status", P::Internal, false, |c, _| async move {
        let s = c.settings().ok();
        Ok(json!({
            "enabled": s.as_ref().is_some_and(|s| s.discord),
            "idle": s.as_ref().is_some_and(|s| s.discord_idle),
            "hide_server": s.as_ref().is_some_and(|s| s.discord_hide_server),
            "configured": client_id().is_some(),
        }))
    });
    // A plugin rewords the profile line of a running game, within the
    // `rich_presence` right the user approved for it.
    r.register("discord.set", P::RichPresence, false, |c, a| async move {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct A {
            instance: Option<String>,
            details: Option<Value>,
            state: Option<Value>,
            large_image: Option<Value>,
        }
        let A {
            instance,
            details,
            state,
            large_image,
        } = args(a)?;
        let id = target(&c, instance)?;
        let (details, state) = (line(details)?, line(state)?);
        let large_image = match large_image {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) if is_https_url(&s) => Some(s.trim().to_owned()),
            Some(_) => {
                return Err(CoreError::BadArgs(
                    "large_image должен быть https:// URL".into(),
                ));
            }
        };
        if details.is_none() && state.is_none() && large_image.is_none() {
            return Err(CoreError::BadArgs(
                "Нужно хотя бы что-то одно: details, state или large_image".into(),
            ));
        }
        c.discord_text
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(
                id,
                Override {
                    details,
                    state,
                    large_image,
                },
            );
        c.discord_kick();
        Ok(json!({ "ok": true }))
    });
    // Back to the launcher's own text.
    r.register("discord.clear", P::RichPresence, false, |c, a| async move {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct A {
            instance: Option<String>,
        }
        let A { instance } = args(a)?;
        let id = target(&c, instance)?;
        c.discord_text
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&id);
        c.discord_kick();
        Ok(json!({ "ok": true }))
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use std::net::{TcpListener, TcpStream};

    #[test]
    fn frames_carry_8byte_opcode_len_header_and_refuse_oversize() {
        let mut bytes = Vec::new();
        write_frame(
            &mut bytes,
            OP_HANDSHAKE,
            &json!({ "v": 1, "client_id": "42" }),
        )
        .unwrap();
        assert_eq!(
            u32::from_le_bytes(bytes[0..4].try_into().unwrap()),
            OP_HANDSHAKE
        );
        assert_eq!(
            u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize,
            bytes.len() - 8
        );
        let (op, body) = read_frame(&mut Cursor::new(&bytes)).unwrap();
        assert_eq!(op, OP_HANDSHAKE);
        assert_eq!(body["client_id"], "42");

        let mut big = Vec::new();
        big.extend_from_slice(&OP_FRAME.to_le_bytes());
        big.extend_from_slice(&((MAX_FRAME as u32) + 1).to_le_bytes());
        assert!(read_frame(&mut Cursor::new(&big)).is_err());
    }

    #[test]
    fn pipes_follow_the_platform_convention() {
        let pipes = pipes();
        if cfg!(windows) {
            assert_eq!(pipes.len(), 10);
            let first = pipes[0].to_string_lossy().replace('\\', "/");
            assert!(first.ends_with("pipe/discord-ipc-0"), "{first}");
        } else if cfg!(target_os = "linux") {
            assert_eq!(pipes.len(), 30);
            assert!(pipes[0].to_string_lossy().ends_with("/discord-ipc-0"));
            assert!(pipes
                .iter()
                .any(|p| p.to_string_lossy().contains("com.discordapp.Discord")));
            assert!(pipes
                .iter()
                .any(|p| p.to_string_lossy().contains("snap.discord")));
        } else {
            assert_eq!(pipes.len(), 10);
            assert!(pipes[0].to_string_lossy().ends_with("/discord-ipc-0"));
            assert!(pipes[9].to_string_lossy().ends_with("discord-ipc-9"));
        }
    }

    #[test]
    fn lines_are_clipped_and_cleaned() {
        assert_eq!(clip("a\nb\tc"), "abc");
        assert_eq!(clip(&"я".repeat(500)).chars().count(), LIMIT);
        assert_eq!(titled("fabric"), "Fabric");
        assert_eq!(titled(""), "");
    }

    /// A fake Discord client on the other end of a socket: validates exact 8-byte
    /// opcodes, answers the handshake and `SET_ACTIVITY`, and returns what arrived.
    fn fake_discord(reply: Value) -> (TcpStream, std::thread::JoinHandle<Value>) {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let client = TcpStream::connect(server.local_addr().unwrap()).unwrap();
        client
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let peer = std::thread::spawn(move || {
            let (mut discord, _) = server.accept().unwrap();
            discord
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let (op0, hello) = read_frame(&mut discord).unwrap();
            assert_eq!(op0, OP_HANDSHAKE);
            write_frame(&mut discord, OP_FRAME, &reply).unwrap();
            // Send a PING before the first activity reply to test PONG handling.
            let (op1, first) = read_frame(&mut discord).unwrap();
            assert_eq!(op1, OP_FRAME);
            write_frame(&mut discord, OP_PING, &json!({ "ping": 1 })).unwrap();
            let (op_pong, pong) = read_frame(&mut discord).unwrap();
            assert_eq!(op_pong, OP_PONG);
            assert_eq!(pong["ping"], 1);
            write_frame(
                &mut discord,
                OP_FRAME,
                &json!({ "cmd": "SET_ACTIVITY", "nonce": first["nonce"] }),
            )
            .unwrap();
            let (op2, second) = read_frame(&mut discord).unwrap();
            assert_eq!(op2, OP_FRAME);
            write_frame(
                &mut discord,
                OP_FRAME,
                &json!({ "cmd": "SET_ACTIVITY", "nonce": second["nonce"] }),
            )
            .unwrap();
            json!({ "hello": hello, "first": first, "second": second })
        });
        (client, peer)
    }

    #[test]
    fn speaks_the_protocol() {
        let (mut client, peer) =
            fake_discord(json!({ "cmd": "DISPATCH", "evt": "READY", "data": { "v": 1 } }));
        assert_eq!(handshake(&mut client, "42"), Ok(()));
        set_activity(
            &mut client,
            Some(&json!({ "details": "Pack", "state": "Minecraft 1.21" })),
        )
        .unwrap();
        set_activity(&mut client, None).unwrap();
        drop(client);
        let seen = peer.join().unwrap();
        assert_eq!(seen["hello"], json!({ "v": 1, "client_id": "42" }));
        assert_eq!(seen["first"]["cmd"], "SET_ACTIVITY");
        assert_eq!(seen["first"]["args"]["pid"], std::process::id());
        assert_eq!(seen["first"]["args"]["activity"]["details"], "Pack");
        assert!(seen["first"]["nonce"].is_string());
        assert!(
            seen["second"]["args"]["activity"].is_null(),
            "clearing sends an empty activity"
        );
    }

    #[test]
    fn a_stranger_on_the_pipe_is_refused() {
        let (mut client, peer) = fake_discord(json!({ "cmd": "DISPATCH", "evt": "ERROR" }));
        assert!(handshake(&mut client, "42").is_err());
        drop(client);
        assert!(peer.join().is_err(), "nothing follows a refused handshake");
    }

    /// A game that stays up until killed, on this platform.
    #[cfg(windows)]
    fn sleeper() -> std::process::Child {
        use std::os::windows::process::CommandExt;
        std::process::Command::new("cmd")
            .args(["/C", "ping -n 60 127.0.0.1 > nul"])
            .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
            .spawn()
            .unwrap()
    }

    /// A game that stays up until killed, on this platform.
    #[cfg(not(windows))]
    fn sleeper() -> std::process::Child {
        std::process::Command::new("sleep")
            .arg("60")
            .spawn()
            .unwrap()
    }

    /// What Discord is told follows the setting, the game and a plugin's text.
    #[test]
    fn the_activity_follows_the_setting_the_game_and_the_plugin() {
        let dir = std::env::temp_dir().join(format!("lane-discord-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("instances.json"),
            r#"{"instances":[{"id":"i1","name":"My Pack","version":"1.21.4","loader":"fabric","created_at":0}]}"#,
        )
        .unwrap();
        let core = Core::new(dir.clone(), Instant::now(), false).unwrap();
        core.game_running.started("i1", sleeper());
        // Off by default: nothing is shown while a game runs.
        assert!(wanted(&core).is_none());

        let mut on = core.settings().unwrap().as_ref().clone();
        on.discord = true;
        core.save_settings(&on).unwrap();
        let (id, activity) = wanted(&core).unwrap();
        assert_eq!(id, "i1");
        assert_eq!(activity["details"], "My Pack");
        assert_eq!(activity["state"], "Minecraft 1.21.4 · Fabric");
        let start_ts = activity["timestamps"]["start"].as_u64().unwrap();
        assert!(start_ts > 1_700_000_000);
        assert_eq!(activity["assets"]["large_image"], ART);
        assert_eq!(activity["assets"]["large_text"], "Lane");
        assert!(activity["assets"].get("small_image").is_none());
        // Timestamp stays stable across calls (no ±1s jitter breaking dedup).
        assert_eq!(wanted(&core).unwrap().1["timestamps"]["start"], start_ts);

        // An instance with a public https:// icon URL shows it large with Lane as small corner badge.
        std::fs::write(
            dir.join("instances.json"),
            r#"{"instances":[{"id":"i1","name":"My Pack","version":"1.21.4","loader":"fabric","created_at":0,"icon_url":"https://cdn.modrinth.com/data/abc/icon.png"}]}"#,
        )
        .unwrap();
        let (_, with_icon) = wanted(&core).unwrap();
        assert_eq!(
            with_icon["assets"]["large_image"],
            "https://cdn.modrinth.com/data/abc/icon.png"
        );
        assert_eq!(with_icon["assets"]["large_text"], "My Pack");
        assert_eq!(with_icon["assets"]["small_image"], ART);
        assert_eq!(with_icon["assets"]["small_text"], "Lane");

        // Quick Play server context respects privacy setting.
        core.game_running.set_meta(
            "i1",
            crate::game::running::SessionMeta {
                world: None,
                server: Some("play.example.org".into()),
            },
        );
        assert_eq!(
            wanted(&core).unwrap().1["state"],
            "Minecraft 1.21.4 · Fabric · play.example.org"
        );
        on.discord_hide_server = true;
        core.save_settings(&on).unwrap();
        assert_eq!(
            wanted(&core).unwrap().1["state"],
            "Minecraft 1.21.4 · Fabric · Мультиплеер"
        );
        core.game_running
            .set_meta("i1", crate::game::running::SessionMeta::default());

        // Non-running instance is rejected by target().
        assert!(target(&core, Some("nope".into())).is_err());

        // A plugin's text wins for that game, the rest of the line stays...
        core.discord_text.lock().unwrap().insert(
            "i1".into(),
            Override {
                details: Some("Grinding\nthe farm".into()),
                state: None,
                large_image: Some("https://example.org/pack.png".into()),
            },
        );
        let (_, activity) = wanted(&core).unwrap();
        assert_eq!(activity["details"], "Grindingthe farm");
        assert_eq!(activity["state"], "Minecraft 1.21.4 · Fabric");
        assert_eq!(
            activity["assets"]["large_image"],
            "https://example.org/pack.png"
        );
        assert_eq!(activity["assets"]["small_image"], ART);
        // ...and is forgotten once the game is gone.
        assert!(core.game_running.stop("i1"));
        prune(&core);
        assert!(core.discord_text.lock().unwrap().is_empty());
        assert!(wanted(&core).is_none());

        // Idle menu presence shows when `discord_idle` is enabled.
        on.discord_idle = true;
        core.save_settings(&on).unwrap();
        let (idle_id, idle_act) = wanted(&core).unwrap();
        assert_eq!(idle_id, "_idle");
        assert_eq!(idle_act["details"], "В меню");
        assert_eq!(idle_act["assets"]["large_image"], ART);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
