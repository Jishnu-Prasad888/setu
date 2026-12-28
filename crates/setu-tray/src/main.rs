//! `setu-tray`: a panel tray icon for setu. Right-click for Start, Stop and
//! live stats. It controls the `setu` binary (`setu start` / `setu stop`)
//! and reads `$XDG_RUNTIME_DIR/setu/status.json`, which setu rewrites every
//! second; it never touches the stream itself.
//!
//! It also adds "Setu" to the app launcher. That entry runs `setu-tray
//! --show`, which says in a notification where Setu went. Only one tray runs
//! at a time.

mod tether;

use ksni::menu::{CheckmarkItem, MenuItem, RadioGroup, RadioItem, StandardItem, SubMenu};
use ksni::{Category, Status, Tray, TrayMethods};
use serde_json::Value;
use std::collections::HashMap;
use std::os::fd::AsRawFd;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU8, AtomicU32, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Pid of the `setu start` this tray launched most recently; while it is
/// alive and has no status file yet, the tray shows "starting".
static START_PID: AtomicU32 = AtomicU32::new(0);

/// Pid of the latest `setu stop`; while it is alive the tray shows "stopping".
static STOP_PID: AtomicU32 = AtomicU32::new(0);

/// A click the refresh loop hasn't seen yet. The menu shows its result at
/// once, so the loop has to know what is on screen.
static CLICKED: AtomicU8 = AtomicU8::new(0);
const CLICKED_START: u8 = 1;
const CLICKED_STOP: u8 = 2;

/// Pid of the volume window, so that only one is opened.
static VOLUME_PID: AtomicU32 = AtomicU32::new(0);
const VOLUME_WINDOW: &str = include_str!("volume.py");

/// Pid of `setu align`, so that only one is opened.
static ALIGN_PID: AtomicU32 = AtomicU32::new(0);

/// Sound sync choices in ms: above 0 delays the computer's speakers, below 0
/// the tablet (see `setu audio-sync`).
const OFFSETS: [i32; 11] = [-250, -200, -150, -100, -50, 0, 50, 100, 150, 200, 250];

/// A streaming status older than this means setu stopped updating it.
const STALE_MS: u64 = 4_000;

#[derive(Clone, Debug, Default, PartialEq)]
enum State {
    #[default]
    Stopped,
    /// Creating the tablet screen / choosing the screen to share.
    Starting,
    /// Running, no tablet connected yet.
    Waiting,
    Streaming(Box<Live>),
    /// Streaming, but setu hasn't reported for a few seconds.
    Stalled,
    /// Shutting down and removing the tablet screen.
    Stopping,
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Live {
    device: String,
    source_fps: f64,
    sent_fps: f64,
    sent_mbps: f64,
    encode_ms: Option<f64>,
    queue_depth: u64,
    queue_max: u64,
    dropped: u64,
    forced_idr: u64,
    rx_fps: Option<f64>,
    decode_fps: Option<f64>,
    decode_ms: Option<f64>,
    latency_ms: Option<f64>,
    client_dropped: Option<u64>,
}

struct SetuTray {
    state: State,
    /// The login autostart entry exists.
    autostart: bool,
    /// Start setu with the tablet working as a touchscreen.
    touch: bool,
    /// Start setu with the computer's sound playing on the tablet too.
    audio: bool,
    /// The sound sync setting; setu follows it while running.
    offset: i32,
    /// How loud the tablet plays, 0 to 100.
    volume: u8,
    /// Switch USB tethering on for tablets the user said yes to.
    tether: bool,
    /// Set when the last Start/Stop could not be launched.
    notice: Option<String>,
}

impl SetuTray {
    fn running(&self) -> bool {
        !matches!(self.state, State::Stopped)
    }
}

impl Tray for SetuTray {
    const MENU_ON_ACTIVATE: bool = true;

    fn id(&self) -> String {
        "setu-tray".into()
    }

    fn category(&self) -> Category {
        Category::ApplicationStatus
    }

    fn title(&self) -> String {
        format!("Setu: {}", headline(&self.state))
    }

    fn icon_name(&self) -> String {
        "video-display-symbolic".into()
    }

    fn status(&self) -> Status {
        Status::Active
    }

    fn tool_tip(&self) -> ksni::ToolTip {
        ksni::ToolTip {
            title: format!("Setu: {}", headline(&self.state)),
            description: match &self.state {
                State::Streaming(l) => format!("{:.0} fps, {:.1} Mb/s", l.sent_fps, l.sent_mbps),
                _ => String::new(),
            },
            ..Default::default()
        }
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        let mut m: Vec<MenuItem<Self>> = vec![label(headline(&self.state))];
        if let Some(n) = &self.notice {
            m.push(label(n.clone()));
        }
        m.push(MenuItem::Separator);
        m.push(
            StandardItem {
                label: "Start".into(),
                icon_name: "media-playback-start-symbolic".into(),
                enabled: !self.running(),
                activate: Box::new(|t: &mut Self| match launch(&start_args(t.touch, t.audio)) {
                    Ok(pid) => {
                        START_PID.store(pid, Ordering::SeqCst);
                        CLICKED.store(CLICKED_START, Ordering::SeqCst);
                        t.notice = None;
                        t.state = State::Starting;
                    }
                    Err(e) => t.notice = Some(e),
                }),
                ..Default::default()
            }
            .into(),
        );
        m.push(
            StandardItem {
                label: "Stop".into(),
                icon_name: "media-playback-stop-symbolic".into(),
                enabled: self.running(),
                activate: Box::new(|t: &mut Self| match launch(&["stop"]) {
                    Ok(pid) => {
                        STOP_PID.store(pid, Ordering::SeqCst);
                        CLICKED.store(CLICKED_STOP, Ordering::SeqCst);
                        t.notice = None;
                        t.state = State::Stopping;
                    }
                    Err(e) => t.notice = Some(e),
                }),
                ..Default::default()
            }
            .into(),
        );
        m.push(
            SubMenu {
                label: "Stats".into(),
                icon_name: "utilities-system-monitor-symbolic".into(),
                submenu: stats_items(&self.state),
                ..Default::default()
            }
            .into(),
        );
        m.push(
            StandardItem {
                label: "Line up screens…".into(),
                icon_name: "video-display-symbolic".into(),
                // The tablet has to show its line.
                enabled: matches!(self.state, State::Streaming(_)),
                activate: Box::new(|t: &mut Self| t.notice = open_align().err()),
                ..Default::default()
            }
            .into(),
        );
        m.push(MenuItem::Separator);
        m.push(
            CheckmarkItem {
                // It only takes effect at Start; say so while setu runs.
                label: if self.running() {
                    "Use tablet touchscreen (from next Start)".into()
                } else {
                    "Use tablet touchscreen".into()
                },
                checked: self.touch,
                activate: Box::new(|t: &mut Self| {
                    match set_touch(!t.touch) {
                        Ok(()) => t.notice = None,
                        Err(e) => t.notice = Some(format!("touch setting: {e}")),
                    }
                    t.touch = touch_enabled();
                }),
                ..Default::default()
            }
            .into(),
        );
        m.push(
            CheckmarkItem {
                label: if self.running() {
                    "Play sound on the tablet too (from next Start)".into()
                } else {
                    "Play sound on the tablet too".into()
                },
                checked: self.audio,
                activate: Box::new(|t: &mut Self| {
                    match set_audio(!t.audio) {
                        Ok(()) => t.notice = None,
                        Err(e) => t.notice = Some(format!("sound setting: {e}")),
                    }
                    t.audio = audio_enabled();
                }),
                ..Default::default()
            }
            .into(),
        );
        m.push(
            StandardItem {
                label: volume_label(self.volume),
                icon_name: "audio-volume-high-symbolic".into(),
                enabled: self.audio,
                activate: Box::new(|t: &mut Self| t.notice = open_volume_window().err()),
                ..Default::default()
            }
            .into(),
        );
        m.push(
            SubMenu {
                label: "Sound sync".into(),
                enabled: self.audio,
                submenu: vec![
                    RadioGroup {
                        selected: nearest_offset(self.offset),
                        select: Box::new(|t: &mut Self, i| {
                            match write_offset(OFFSETS[i]) {
                                Ok(()) => t.notice = None,
                                Err(e) => t.notice = Some(format!("sound sync: {e}")),
                            }
                            t.offset = read_offset();
                        }),
                        options: OFFSETS
                            .iter()
                            .map(|&ms| RadioItem {
                                label: offset_label(ms),
                                ..Default::default()
                            })
                            .collect(),
                    }
                    .into(),
                ],
                ..Default::default()
            }
            .into(),
        );
        m.push(MenuItem::Separator);
        m.push(
            CheckmarkItem {
                label: "Turn on tethering when a tablet is plugged in".into(),
                checked: self.tether,
                activate: Box::new(|t: &mut Self| {
                    match config_dir().map(|c| tether::set_enabled(&c, !t.tether)) {
                        Some(Ok(())) => {
                            t.notice = None;
                            t.tether = !t.tether;
                        }
                        Some(Err(e)) => t.notice = Some(format!("tethering setting: {e}")),
                        None => t.notice = Some("no config directory".into()),
                    }
                }),
                ..Default::default()
            }
            .into(),
        );
        m.push(
            StandardItem {
                label: "Forget tablets (ask again)".into(),
                enabled: self.tether,
                activate: Box::new(|t: &mut Self| {
                    if let Some(Err(e)) = config_dir().map(|c| tether::forget(&c)) {
                        t.notice = Some(format!("tethering setting: {e}"));
                    }
                }),
                ..Default::default()
            }
            .into(),
        );
        m.push(MenuItem::Separator);
        m.push(
            CheckmarkItem {
                label: "Start tray at login".into(),
                checked: self.autostart,
                activate: Box::new(|t: &mut Self| {
                    match set_autostart(!t.autostart) {
                        Ok(()) => t.notice = None,
                        Err(e) => t.notice = Some(format!("autostart: {e}")),
                    }
                    t.autostart = autostart_enabled();
                }),
                ..Default::default()
            }
            .into(),
        );
        m.push(
            StandardItem {
                label: "Quit tray (leaves Setu running)".into(),
                icon_name: "application-exit-symbolic".into(),
                activate: Box::new(|_| std::process::exit(0)),
                ..Default::default()
            }
            .into(),
        );
        m
    }
}

fn label(text: String) -> MenuItem<SetuTray> {
    StandardItem {
        label: text,
        enabled: false,
        ..Default::default()
    }
    .into()
}

fn headline(s: &State) -> String {
    match s {
        State::Stopped => "stopped".into(),
        State::Starting => "starting…".into(),
        State::Waiting => "waiting for the tablet".into(),
        State::Streaming(l) if l.device.is_empty() => format!("streaming, {:.0} fps", l.sent_fps),
        State::Streaming(l) => format!("streaming to {}, {:.0} fps", l.device, l.sent_fps),
        State::Stalled => "no updates from setu".into(),
        State::Stopping => "stopping…".into(),
    }
}

fn ms(v: Option<f64>) -> String {
    v.map(|x| format!("{x:.1} ms"))
        .unwrap_or_else(|| "n/a".into())
}

fn fps(v: Option<f64>) -> String {
    v.map(|x| format!("{x:.0} fps"))
        .unwrap_or_else(|| "n/a".into())
}

fn stats_items(s: &State) -> Vec<MenuItem<SetuTray>> {
    let State::Streaming(l) = s else {
        return vec![label("Not streaming".into())];
    };
    vec![
        label(format!("Captured: {:.0} fps", l.source_fps)),
        label(format!(
            "Sent: {:.0} fps, {:.1} Mb/s",
            l.sent_fps, l.sent_mbps
        )),
        label(format!("Encode: {}", ms(l.encode_ms))),
        label(format!(
            "Queue: {}/{}, dropped {}, forced keyframes {}",
            l.queue_depth, l.queue_max, l.dropped, l.forced_idr
        )),
        MenuItem::Separator,
        label(format!("Tablet received: {}", fps(l.rx_fps))),
        label(format!("Tablet decoded: {}", fps(l.decode_fps))),
        label(format!("Decode: {}", ms(l.decode_ms))),
        label(format!("Capture to screen: {}", ms(l.latency_ms))),
        label(format!(
            "Tablet dropped: {}",
            l.client_dropped.map_or("n/a".into(), |d| d.to_string())
        )),
    ]
}

/// Where `setu` lives: next to this binary, else on PATH.
fn setu_binary() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("setu")))
        .filter(|p| p.exists())
        .unwrap_or_else(|| "setu".into())
}

/// Run `setu <args>` detached (its own session, so quitting the tray
/// doesn't take it down). Output goes to `$XDG_STATE_HOME/setu/tray.log`.
/// stdin is not a terminal, so setu asks for the admin password with a
/// graphical prompt (pkexec).
fn launch(args: &[&str]) -> Result<u32, String> {
    spawn(Command::new(setu_binary()).args(args))
        .map_err(|e| format!("could not run setu {}: {e}", args.join(" ")))
}

/// Where the tablet is, relative to the other screens (`setu align`).
fn open_align() -> Result<(), String> {
    if !pid_alive(u64::from(ALIGN_PID.load(Ordering::SeqCst))) {
        ALIGN_PID.store(launch(&["align"])?, Ordering::SeqCst);
    }
    Ok(())
}

/// The slider window; setu follows what it writes while playing.
fn open_volume_window() -> Result<(), String> {
    if pid_alive(u64::from(VOLUME_PID.load(Ordering::SeqCst))) {
        return Ok(());
    }
    let file = config_dir()
        .ok_or("no config directory")?
        .join("setu")
        .join("audio-volume");
    // -I: nothing in the current folder or environment is imported.
    let pid = spawn(
        Command::new("python3")
            .args(["-I", "-c", VOLUME_WINDOW])
            .arg(file),
    )
    .map_err(|e| format!("volume window needs python3: {e}"))?;
    VOLUME_PID.store(pid, Ordering::SeqCst);
    Ok(())
}

/// Start a program detached, with its output in the tray's log.
fn spawn(cmd: &mut Command) -> std::io::Result<u32> {
    let log = log_path()
        .and_then(|p| {
            std::fs::create_dir_all(p.parent()?).ok()?;
            std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(p)
                .ok()
        })
        .map(Stdio::from)
        .unwrap_or_else(Stdio::null);
    let log2 = log_clone(&log);
    cmd.stdin(Stdio::null()).stdout(log).stderr(log2);
    // SAFETY: setsid is async-signal-safe and only detaches the child.
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    cmd.spawn().map(|mut child| {
        let pid = child.id();
        // Reap it in the background so it never lingers as a zombie.
        std::thread::spawn(move || {
            let _ = child.wait();
        });
        pid
    })
}

fn log_path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state")))?;
    Some(base.join("setu").join("tray.log"))
}

/// A second handle to the same log, for stderr.
fn log_clone(s: &Stdio) -> Stdio {
    // Stdio has no clone; reopen the file instead.
    let _ = s;
    log_path()
        .and_then(|p| std::fs::OpenOptions::new().append(true).open(p).ok())
        .map(Stdio::from)
        .unwrap_or_else(Stdio::null)
}

/// `$XDG_CONFIG_HOME` (default `~/.config`).
fn config_dir() -> Option<PathBuf> {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
}

fn autostart_file(config: &std::path::Path) -> PathBuf {
    config.join("autostart").join("setu-tray.desktop")
}

fn desktop_entry(exec: &str) -> String {
    format!(
        "[Desktop Entry]\nType=Application\nName=Setu tray\n\
         Comment=Tray icon to start, stop and monitor Setu\n\
         Exec={exec}\nIcon=video-display\nTerminal=false\n\
         X-GNOME-Autostart-enabled=true\n"
    )
}

/// True if the autostart entry exists and isn't switched off with `Hidden=true`.
fn autostart_on(config: &std::path::Path) -> bool {
    std::fs::read_to_string(autostart_file(config)).is_ok_and(|t| {
        !t.lines()
            .any(|l| l.trim().eq_ignore_ascii_case("Hidden=true"))
    })
}

fn write_autostart(config: &std::path::Path, on: bool, exec: &str) -> std::io::Result<()> {
    let file = autostart_file(config);
    if on {
        std::fs::create_dir_all(file.parent().expect("file has a parent"))?;
        std::fs::write(&file, desktop_entry(exec))
    } else {
        match std::fs::remove_file(&file) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }
}

fn autostart_enabled() -> bool {
    config_dir().is_some_and(|c| autostart_on(&c))
}

/// The tray's own path for the `Exec` key. Paths with spaces or quoting
/// characters would need escaping, so those are refused.
fn exec_line() -> Option<String> {
    let exe = std::env::current_exe().ok()?;
    let s = exe.to_str()?;
    if s.chars()
        .any(|c| c.is_whitespace() || matches!(c, '"' | '\\' | '%'))
    {
        return None;
    }
    Some(s.to_string())
}

fn set_autostart(on: bool) -> Result<(), String> {
    let config = config_dir().ok_or("no config directory")?;
    let exec = if on {
        exec_line().ok_or("the tray's path has spaces or special characters")?
    } else {
        String::new()
    };
    write_autostart(&config, on, &exec).map_err(|e| e.to_string())
}

/// Exists while touch is switched off, so that it is on by default.
fn touch_off_file(config: &std::path::Path) -> PathBuf {
    config.join("setu").join("tray-touch-off")
}

fn touch_on(config: &std::path::Path) -> bool {
    !touch_off_file(config).exists()
}

fn write_touch(config: &std::path::Path, on: bool) -> std::io::Result<()> {
    let file = touch_off_file(config);
    if on {
        match std::fs::remove_file(&file) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    } else {
        std::fs::create_dir_all(file.parent().expect("file has a parent"))?;
        std::fs::write(&file, b"")
    }
}

fn touch_enabled() -> bool {
    config_dir().is_none_or(|c| touch_on(&c))
}

fn set_touch(on: bool) -> Result<(), String> {
    let config = config_dir().ok_or("no config directory")?;
    write_touch(&config, on).map_err(|e| e.to_string())
}

/// Exists while sound on the tablet is switched on; it is off by default.
fn audio_on_file(config: &std::path::Path) -> PathBuf {
    config.join("setu").join("tray-audio-on")
}

fn audio_on(config: &std::path::Path) -> bool {
    audio_on_file(config).exists()
}

fn write_audio(config: &std::path::Path, on: bool) -> std::io::Result<()> {
    let file = audio_on_file(config);
    if on {
        std::fs::create_dir_all(file.parent().expect("file has a parent"))?;
        std::fs::write(&file, b"")
    } else {
        match std::fs::remove_file(&file) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }
}

fn audio_enabled() -> bool {
    config_dir().is_some_and(|c| audio_on(&c))
}

fn set_audio(on: bool) -> Result<(), String> {
    let config = config_dir().ok_or("no config directory")?;
    write_audio(&config, on).map_err(|e| e.to_string())
}

/// Written by the volume window (and `setu audio-volume`).
fn read_volume() -> u8 {
    config_dir()
        .and_then(|c| std::fs::read_to_string(c.join("setu").join("audio-volume")).ok())
        .and_then(|t| t.trim().parse::<u8>().ok())
        .map_or(100, |v| v.min(100))
}

fn volume_label(percent: u8) -> String {
    format!("Tablet volume: {percent}%…")
}

/// Shared with setu, which reads it every second while playing sound.
fn read_offset() -> i32 {
    config_dir()
        .and_then(|c| std::fs::read_to_string(c.join("setu").join("audio-offset-ms")).ok())
        .and_then(|t| t.trim().parse().ok())
        .unwrap_or(0)
}

fn write_offset(ms: i32) -> Result<(), String> {
    let dir = config_dir().ok_or("no config directory")?.join("setu");
    std::fs::create_dir_all(&dir)
        .and_then(|()| std::fs::write(dir.join("audio-offset-ms"), format!("{ms}\n")))
        .map_err(|e| e.to_string())
}

/// The menu entry to mark for a value that may have been typed by hand.
fn nearest_offset(ms: i32) -> usize {
    (0..OFFSETS.len())
        .min_by_key(|&i| OFFSETS[i].abs_diff(ms))
        .unwrap_or(0)
}

fn offset_label(ms: i32) -> String {
    match ms {
        0 => "No adjustment".into(),
        1.. => format!("Computer speakers {ms} ms later"),
        _ => format!("Tablet {} ms later", -ms),
    }
}

fn start_args(touch: bool, audio: bool) -> Vec<&'static str> {
    let mut args = vec!["start"];
    if !touch {
        args.push("--no-touch");
    }
    if audio {
        args.push("--audio");
    }
    args
}

/// The first run turns login autostart on once. Switching it off in the
/// menu sticks, because the marker file is never removed.
fn first_run_autostart() {
    let Some(marker) = log_path().map(|p| p.with_file_name("tray-first-run")) else {
        return;
    };
    if marker.exists() {
        return;
    }
    if let Some(dir) = marker.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if std::fs::write(&marker, b"").is_ok() && !autostart_enabled() {
        let _ = set_autostart(true);
    }
}

fn status_path() -> Option<PathBuf> {
    Some(
        std::env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)?
            .join("setu")
            .join("status.json"),
    )
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Current state from the status file; a missing file or a dead pid means
/// setu isn't running.
fn read_state() -> State {
    let Some(text) = status_path().and_then(|p| std::fs::read_to_string(p).ok()) else {
        return State::Stopped;
    };
    parse_state(&text, now_ms(), pid_alive)
}

fn pid_alive(pid: u64) -> bool {
    pid != 0 && std::path::Path::new(&format!("/proc/{pid}")).exists()
}

fn parse_state(text: &str, now: u64, pid_alive: impl Fn(u64) -> bool) -> State {
    let Ok(v) = serde_json::from_str::<Value>(text) else {
        return State::Stopped;
    };
    if !v["pid"].as_u64().is_some_and(&pid_alive) {
        return State::Stopped;
    }
    match v["state"].as_str() {
        Some("starting") => State::Starting,
        Some("waiting") => State::Waiting,
        Some("streaming") => {
            if now.saturating_sub(v["ts_ms"].as_u64().unwrap_or(0)) > STALE_MS {
                return State::Stalled;
            }
            let s = &v["stats"];
            let c = &s["client"];
            State::Streaming(Box::new(Live {
                device: v["device"].as_str().unwrap_or("").to_string(),
                source_fps: s["source_fps"].as_f64().unwrap_or(0.0),
                sent_fps: s["sent_fps"].as_f64().unwrap_or(0.0),
                sent_mbps: s["sent_mbps"].as_f64().unwrap_or(0.0),
                encode_ms: s["encode_ms_p50"].as_f64(),
                queue_depth: s["queue"]["depth"].as_u64().unwrap_or(0),
                queue_max: s["queue"]["max_depth_seen"].as_u64().unwrap_or(0),
                dropped: s["queue"]["dropped"].as_u64().unwrap_or(0),
                forced_idr: s["keyframes_forced"].as_u64().unwrap_or(0),
                rx_fps: c["receive_fps"].as_f64(),
                decode_fps: c["decode_fps"].as_f64(),
                decode_ms: c["decode_ms_p50"].as_f64(),
                latency_ms: c["capture_to_rx_ms_p50"].as_f64(),
                client_dropped: c["dropped"].as_u64(),
            }))
        }
        _ => State::Stopped,
    }
}

/// `$XDG_DATA_HOME` (default `~/.local/share`).
fn data_dir() -> Option<PathBuf> {
    std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
}

fn launcher_entry(exec: &str) -> String {
    format!(
        "[Desktop Entry]\nType=Application\nName=Setu\n\
         Comment=Use your tablet as a second screen\n\
         Exec={exec} --show\nIcon=video-display\nTerminal=false\n\
         Categories=Utility;\nKeywords=tablet;display;monitor;screen;touch;\n"
    )
}

/// Put "Setu" in the app launcher. An entry whose program still exists is
/// left alone, so a build run from elsewhere doesn't take it over.
fn write_launcher(data: &std::path::Path, exec: &str) -> std::io::Result<()> {
    let file = data.join("applications").join("setu.desktop");
    let current = std::fs::read_to_string(&file).unwrap_or_default();
    let works = current
        .lines()
        .find_map(|l| l.strip_prefix("Exec="))
        .and_then(|l| l.split_whitespace().next())
        .is_some_and(|p| std::path::Path::new(p).exists());
    if works {
        return Ok(());
    }
    std::fs::create_dir_all(file.parent().expect("file has a parent"))?;
    std::fs::write(&file, launcher_entry(exec))
}

/// Held for as long as this tray runs; `None` if another one holds it.
fn single_instance(path: &std::path::Path) -> Option<std::fs::File> {
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path)
        .ok()?;
    // SAFETY: flock on a descriptor we own; released when it is closed.
    let taken = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0;
    taken.then_some(file)
}

async fn notify(title: &str, body: &str) {
    let send = async {
        let bus = zbus::Connection::session().await?;
        bus.call_method(
            Some("org.freedesktop.Notifications"),
            "/org/freedesktop/Notifications",
            Some("org.freedesktop.Notifications"),
            "Notify",
            &(
                "Setu",
                0u32,
                "video-display",
                title,
                body,
                Vec::<&str>::new(),
                HashMap::<&str, zbus::zvariant::Value>::new(),
                8000i32,
            ),
        )
        .await?;
        zbus::Result::Ok(())
    };
    if let Err(e) = send.await {
        eprintln!("setu-tray: could not show a notification: {e}");
    }
}

/// What to show, given what the status file says.
///
/// `launched`: the `setu start` this tray ran is still alive. `ran`: it has
/// been up, so no status now means it is on its way out, not on its way in.
/// `stop_running`: a Stop click is still being carried out.
fn resolve(file: State, launched: bool, ran: bool, stop_running: bool) -> State {
    match file {
        _ if stop_running => State::Stopping,
        State::Stopped if launched && ran => State::Stopping,
        State::Stopped if launched => State::Starting,
        other => other,
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let show = match args.as_slice() {
        [] => false,
        [a] if a == "--show" => true,
        _ => {
            println!(
                "setu-tray: panel icon for setu.\n\n\
                 --show  also say in a notification where the icon is"
            );
            return;
        }
    };
    let lock_dir = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    let Some(_lock) = single_instance(&lock_dir.join("setu-tray.lock")) else {
        if show {
            notify(
                "Setu lives in the tray",
                "It's already running: click its icon in the top bar to start or stop it.",
            )
            .await;
        }
        return;
    };
    if let (Some(data), Some(exec)) = (data_dir(), exec_line())
        && let Err(e) = write_launcher(&data, &exec)
    {
        eprintln!("setu-tray: could not add Setu to the app launcher: {e}");
    }
    first_run_autostart();
    // At login the panel's tray service may not be up yet: keep trying.
    let mut attempt = 0;
    let handle = loop {
        let tray = SetuTray {
            state: read_state(),
            autostart: autostart_enabled(),
            touch: touch_enabled(),
            audio: audio_enabled(),
            offset: read_offset(),
            volume: read_volume(),
            tether: config_dir().is_some_and(|c| tether::enabled(&c)),
            notice: None,
        };
        match tray.spawn().await {
            Ok(h) => break h,
            Err(e) if attempt < 30 => {
                attempt += 1;
                eprintln!("setu-tray: waiting for the panel's tray ({e})");
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
            Err(e) => {
                eprintln!("setu-tray: could not create the tray icon: {e}");
                std::process::exit(1);
            }
        }
    };
    if let Some(config) = config_dir() {
        // Its own thread: adb and the question both block.
        let runtime = tokio::runtime::Handle::current();
        std::thread::spawn(move || {
            tether::watch(config, |problem| {
                runtime.spawn(async move { notify("Setu", &problem).await });
            });
        });
    }
    if show {
        notify(
            "Setu lives in the tray",
            "Click its icon in the top bar, then choose Start.",
        )
        .await;
    }
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    // What the tray currently shows; D-Bus is only touched when it changes.
    let mut shown = State::Stopped;
    let mut shown_autostart = autostart_enabled();
    let mut shown_offset = read_offset();
    let mut shown_volume = read_volume();
    // The launched `setu start` that has been seen up and running.
    let mut ran_pid = 0;
    loop {
        tick.tick().await;
        match CLICKED.swap(0, Ordering::SeqCst) {
            CLICKED_START => shown = State::Starting,
            CLICKED_STOP => shown = State::Stopping,
            _ => {}
        }
        // After a Start click there is no status file until setu gets going
        // (password prompt, screen picker), and none either while it removes
        // the tablet screen on the way out.
        let file = read_state();
        let start_pid = START_PID.load(Ordering::SeqCst);
        if matches!(file, State::Waiting | State::Streaming(_) | State::Stalled) {
            ran_pid = start_pid;
        }
        let new = resolve(
            file,
            pid_alive(u64::from(start_pid)),
            ran_pid == start_pid,
            pid_alive(u64::from(STOP_PID.load(Ordering::SeqCst))),
        );
        let failed_start = shown == State::Starting && new == State::Stopped;
        let autostart = autostart_enabled();
        if autostart != shown_autostart {
            shown_autostart = autostart;
            let _ = handle
                .update(move |t: &mut SetuTray| t.autostart = autostart)
                .await;
        }
        // `setu audio-sync` can change it from a terminal.
        let offset = read_offset();
        if offset != shown_offset {
            shown_offset = offset;
            let _ = handle
                .update(move |t: &mut SetuTray| t.offset = offset)
                .await;
        }
        // Changed by the slider window.
        let volume = read_volume();
        if volume != shown_volume {
            shown_volume = volume;
            let _ = handle
                .update(move |t: &mut SetuTray| t.volume = volume)
                .await;
        }
        if new == shown && !failed_start {
            continue;
        }
        shown = new.clone();
        let _ = handle
            .update(move |t: &mut SetuTray| {
                t.state = new;
                t.notice = failed_start
                    .then(|| "setu start ended; see ~/.local/state/setu/tray.log".to_string());
            })
            .await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STREAMING: &str = r#"{"pid":42,"ts_ms":10000,"mode":"start","state":"streaming","device":"Tab S7",
        "stats":{"source_fps":46.0,"sent_fps":45.0,"sent_mbps":4.8,"encode_ms_p50":3.3,
        "keyframes_forced":1,"queue":{"depth":0,"max_depth_seen":1,"dropped":2},
        "client":{"receive_fps":44.0,"decode_fps":43.0,"decode_ms_p50":18.9,"capture_to_rx_ms_p50":15.2,"dropped":0}}}"#;

    #[test]
    fn dead_pid_or_garbage_is_stopped() {
        assert_eq!(parse_state(STREAMING, 10_500, |_| false), State::Stopped);
        assert_eq!(parse_state("not json", 0, |_| true), State::Stopped);
        assert_eq!(parse_state("{}", 0, |_| true), State::Stopped);
    }

    #[test]
    fn simple_states() {
        let w = r#"{"pid":1,"ts_ms":0,"state":"waiting"}"#;
        assert_eq!(parse_state(w, 99_999, |_| true), State::Waiting);
        let s = r#"{"pid":1,"ts_ms":0,"state":"starting"}"#;
        assert_eq!(parse_state(s, 99_999, |_| true), State::Starting);
    }

    #[test]
    fn streaming_parses_stats_and_goes_stale() {
        let State::Streaming(l) = parse_state(STREAMING, 10_500, |p| p == 42) else {
            panic!("expected streaming");
        };
        assert_eq!(l.device, "Tab S7");
        assert_eq!(l.sent_fps, 45.0);
        assert_eq!(l.queue_max, 1);
        assert_eq!(l.dropped, 2);
        assert_eq!(l.latency_ms, Some(15.2));
        assert_eq!(parse_state(STREAMING, 20_000, |_| true), State::Stalled);
    }

    fn temp_config(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("setu-tray-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn autostart_can_be_enabled_and_disabled() {
        let c = temp_config("toggle");
        assert!(!autostart_on(&c));
        write_autostart(&c, true, "/home/u/.local/bin/setu-tray").unwrap();
        assert!(autostart_on(&c));
        let text = std::fs::read_to_string(autostart_file(&c)).unwrap();
        assert!(text.contains("Exec=/home/u/.local/bin/setu-tray\n"));
        assert!(text.starts_with("[Desktop Entry]\n"));
        write_autostart(&c, false, "").unwrap();
        assert!(!autostart_on(&c));
        write_autostart(&c, false, "").unwrap(); // already off: not an error
        let _ = std::fs::remove_dir_all(&c);
    }

    #[test]
    fn hidden_entry_counts_as_off() {
        let c = temp_config("hidden");
        write_autostart(&c, true, "/x/setu-tray").unwrap();
        let f = autostart_file(&c);
        let t = std::fs::read_to_string(&f).unwrap();
        std::fs::write(&f, format!("{t}Hidden=true\n")).unwrap();
        assert!(!autostart_on(&c));
        let _ = std::fs::remove_dir_all(&c);
    }

    #[test]
    fn touch_is_on_until_switched_off() {
        let c = temp_config("touch");
        assert!(touch_on(&c));
        write_touch(&c, true).unwrap(); // already on: not an error
        write_touch(&c, false).unwrap();
        assert!(!touch_on(&c));
        write_touch(&c, true).unwrap();
        assert!(touch_on(&c));
        assert_eq!(start_args(true, false), ["start"]);
        assert_eq!(start_args(false, true), ["start", "--no-touch", "--audio"]);
        let _ = std::fs::remove_dir_all(&c);
    }

    #[test]
    fn launcher_entry_is_kept_while_its_program_exists() {
        let d = temp_config("launcher");
        let entry = || std::fs::read_to_string(d.join("applications/setu.desktop")).unwrap();
        write_launcher(&d, "/bin/sh").unwrap();
        assert!(entry().contains("Name=Setu\n"));
        assert!(entry().contains("Exec=/bin/sh --show\n"));
        write_launcher(&d, "/somewhere/else").unwrap();
        assert!(entry().contains("Exec=/bin/sh --show\n"));
        std::fs::write(
            d.join("applications/setu.desktop"),
            launcher_entry("/gone/setu-tray"),
        )
        .unwrap();
        write_launcher(&d, "/bin/sh").unwrap();
        assert!(entry().contains("Exec=/bin/sh --show\n"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn only_one_tray_at_a_time() {
        let path = temp_config("lock").with_extension("lock");
        let first = single_instance(&path);
        assert!(first.is_some());
        assert!(single_instance(&path).is_none());
        drop(first);
        assert!(single_instance(&path).is_some());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn sound_is_off_until_switched_on() {
        let c = temp_config("audio");
        assert!(!audio_on(&c));
        write_audio(&c, true).unwrap();
        assert!(audio_on(&c));
        write_audio(&c, false).unwrap();
        assert!(!audio_on(&c));
        assert_eq!(OFFSETS[nearest_offset(0)], 0);
        assert_eq!(OFFSETS[nearest_offset(-130)], -150);
        assert_eq!(OFFSETS[nearest_offset(999)], 250);
        assert_eq!(offset_label(-50), "Tablet 50 ms later");
        assert_eq!(volume_label(60), "Tablet volume: 60%…");
        let _ = std::fs::remove_dir_all(&c);
    }

    #[test]
    fn stopping_is_not_shown_as_starting() {
        use State::*;
        assert_eq!(resolve(Stopped, true, false, false), Starting);
        // It was up and its status is gone, but the process is still cleaning up.
        assert_eq!(resolve(Stopped, true, true, false), Stopping);
        // Stop clicked: whatever the file still says.
        assert_eq!(resolve(Waiting, true, true, true), Stopping);
        assert_eq!(resolve(Stopped, true, false, true), Stopping);
        assert_eq!(resolve(Stopped, false, true, false), Stopped);
        assert_eq!(resolve(Waiting, false, false, false), Waiting);
    }

    #[test]
    fn menu_enables_start_or_stop() {
        let mut t = SetuTray {
            state: State::Stopped,
            autostart: false,
            touch: true,
            audio: false,
            offset: 0,
            volume: 100,
            tether: true,
            notice: None,
        };
        assert!(!t.running());
        t.state = State::Waiting;
        assert!(t.running());
        assert!(stats_items(&State::Waiting).len() == 1);
    }
}
