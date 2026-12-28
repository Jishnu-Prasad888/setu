//! The computer's sound on the tablet too.
//!
//! What the default output plays is recorded from its monitor (`parec`) and
//! sent as raw PCM. The two sets of speakers are rarely in step, so there is
//! one adjustment, in milliseconds, read again while running:
//!
//! * above zero, the computer's speakers are delayed: a temporary output
//!   ("Setu (synced speakers)", `pw-loopback`) becomes the default and passes
//!   the sound to the real one late, while the tablet records it on time;
//! * below zero, the tablet is delayed here before sending.
//!
//! The sound is sent at full level. How loud it is on the tablet is the
//! tablet's media volume, kept in step with a file here: see [`VolumeSync`].
//!
//! The temporary output lives in a child process that dies with setu, so it
//! never outlasts it, however setu ends.

use anyhow::{Context, Result, anyhow, bail};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Mutex;
use std::time::Duration;
use tokio::io::AsyncReadExt;
use tokio::process::{Child, Command};
use tokio::sync::mpsc;
use tracing::{info, warn};

/// S16LE, two channels.
pub const RATE: u32 = 48_000;
const BYTES_PER_MS: usize = RATE as usize / 1000 * 4;
/// 10 ms of sound per frame.
pub const CHUNK: usize = 10 * BYTES_PER_MS;
/// Largest adjustment, either way.
pub const MAX_OFFSET_MS: i32 = 500;
/// Frames waiting to be sent; newer ones are dropped beyond this.
const BACKLOG: usize = 50;
const SINK: &str = "setu_sync";

/// Where a sound setting is kept, shared with the tray.
pub fn setting_file(name: &str) -> Option<PathBuf> {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .map(|c| c.join("setu").join(name))
}

const OFFSET: &str = "audio-offset-ms";
const VOLUME: &str = "audio-volume";

fn parse_offset(text: &str) -> i32 {
    text.trim()
        .parse::<i32>()
        .unwrap_or(0)
        .clamp(-MAX_OFFSET_MS, MAX_OFFSET_MS)
}

fn parse_volume(text: &str) -> u8 {
    text.trim().parse::<u32>().map_or(100, |v| v.min(100) as u8)
}

fn read_volume() -> u8 {
    setting_file(VOLUME)
        .and_then(|p| std::fs::read_to_string(p).ok())
        .map_or(100, |t| parse_volume(&t))
}

/// Keeps the tablet's volume and the setting file in step: what is set here
/// goes to the tablet, what is changed on the tablet is written here.
pub struct VolumeSync(Mutex<u8>);

impl VolumeSync {
    pub fn new() -> Self {
        VolumeSync(Mutex::new(read_volume()))
    }

    /// The level to send to the tablet, if it was changed on this computer.
    pub fn changed(&self) -> Option<u8> {
        let mut known = self.0.lock().unwrap();
        let now = read_volume();
        (now != std::mem::replace(&mut *known, now)).then_some(now)
    }

    /// The tablet says where its volume is.
    pub fn tablet_reports(&self, percent: u32) {
        let mut known = self.0.lock().unwrap();
        *known = percent.min(100) as u8;
        if let Err(e) = write_volume(*known) {
            warn!("could not save the tablet's volume: {e:#}");
        }
    }
}

fn read_offset() -> i32 {
    setting_file(OFFSET)
        .and_then(|p| std::fs::read_to_string(p).ok())
        .map_or(0, |t| parse_offset(&t))
}

pub fn write_offset(ms: i32) -> Result<()> {
    write_setting(OFFSET, ms)
}

pub fn write_volume(percent: u8) -> Result<()> {
    write_setting(VOLUME, i32::from(percent))
}

fn write_setting(name: &str, value: i32) -> Result<()> {
    let file = setting_file(name).context("no config directory")?;
    std::fs::create_dir_all(file.parent().expect("file has a parent"))?;
    // Replaced in one step: the slider window may be reading it.
    let new = file.with_extension("new");
    std::fs::write(&new, format!("{value}\n"))?;
    std::fs::rename(new, file)?;
    Ok(())
}

/// Holds sound back by a fixed number of bytes, filling with silence first.
struct DelayLine(VecDeque<u8>);

impl DelayLine {
    fn new(bytes: usize) -> Self {
        DelayLine(std::iter::repeat_n(0, bytes).collect())
    }

    fn process(&mut self, chunk: &[u8]) -> Vec<u8> {
        self.0.extend(chunk);
        self.0.drain(..chunk.len()).collect()
    }
}

/// The running capture. Sound arrives on the receiver returned by [`start`];
/// dropping this stops it and gives the computer its own output back.
pub struct Feed(tokio::task::JoinHandle<()>);

impl Drop for Feed {
    fn drop(&mut self) {
        self.0.abort();
    }
}

pub fn start() -> (mpsc::Receiver<Vec<u8>>, Feed) {
    let (tx, rx) = mpsc::channel(BACKLOG);
    let task = tokio::spawn(async move {
        if let Err(e) = run(tx).await {
            warn!("sound on the tablet stopped: {e:#}");
        }
    });
    (rx, Feed(task))
}

/// Record until the receiver goes away, restarting when the adjustment or
/// the chosen output changes.
async fn run(tx: mpsc::Sender<Vec<u8>>) -> Result<()> {
    loop {
        let offset = read_offset();
        let output = default_sink().await?;
        let relay = match offset {
            1.. => Some(Relay::start(&output, offset.unsigned_abs()).await?),
            _ => None,
        };
        let playing_to = if relay.is_some() { SINK } else { &output };
        let mut recorder = child(
            "parec",
            &[
                &format!("--device={playing_to}.monitor"),
                "--format=s16le",
                &format!("--rate={RATE}"),
                "--channels=2",
                "--latency-msec=20",
                "--client-name=setu",
            ],
            Stdio::piped(),
        )?;
        let mut sound = recorder.stdout.take().context("no sound from parec")?;
        match offset {
            0 => info!("sound is playing on the tablet too"),
            1.. => info!("sound is playing on the tablet too; computer speakers {offset} ms later"),
            _ => info!(
                "sound is playing on the tablet too; tablet {} ms later",
                -offset
            ),
        }
        let mut delay =
            (offset < 0).then(|| DelayLine::new(offset.unsigned_abs() as usize * BYTES_PER_MS));
        let mut buf = Vec::with_capacity(2 * CHUNK);
        let mut check = tokio::time::interval(Duration::from_secs(1));
        loop {
            tokio::select! {
                // `read_buf` loses nothing if the other branch wins.
                n = sound.read_buf(&mut buf) => {
                    if n? == 0 {
                        bail!("parec stopped");
                    }
                    while buf.len() >= CHUNK {
                        let mut chunk: Vec<u8> = buf.drain(..CHUNK).collect();
                        if let Some(d) = delay.as_mut() {
                            chunk = d.process(&chunk);
                        }
                        // Behind (slow link): drop rather than build up delay.
                        if let Err(mpsc::error::TrySendError::Closed(_)) = tx.try_send(chunk) {
                            return Ok(());
                        }
                    }
                }
                _ = check.tick() => {
                    if read_offset() != offset || default_sink().await? != playing_to {
                        break;
                    }
                }
                _ = tx.closed() => return Ok(()),
            }
        }
        // Dropping `relay` restores the output before the next round.
    }
}

/// The temporary output that plays to the real one late.
struct Relay {
    _loopback: Child,
    /// The output to give back.
    real: String,
}

impl Relay {
    async fn start(real: &str, delay_ms: u32) -> Result<Relay> {
        if real == SINK {
            bail!("another setu is already delaying the speakers");
        }
        let loopback = child(
            "pw-loopback",
            &[
                "--delay",
                &format!("{:.3}", f64::from(delay_ms) / 1000.0),
                "-P",
                real,
                "--capture-props",
                &format!(
                    "{{ media.class=Audio/Sink node.name={SINK} \
                     node.description=\"Setu (synced speakers)\" }}"
                ),
            ],
            Stdio::null(),
        )?;
        let relay = Relay {
            _loopback: loopback,
            real: real.to_string(),
        };
        for _ in 0..40 {
            tokio::time::sleep(Duration::from_millis(50)).await;
            if pactl(&["list", "short", "sinks"]).await?.contains(SINK) {
                pactl(&["set-default-sink", SINK]).await?;
                return Ok(relay);
            }
        }
        Err(anyhow!("the delayed output did not appear"))
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        let run = |args: &[&str]| std::process::Command::new("pactl").args(args).output();
        // Only if it is still ours: the user may have picked another output.
        let ours =
            run(&["get-default-sink"]).is_ok_and(|o| o.stdout.trim_ascii() == SINK.as_bytes());
        if ours {
            let _ = run(&["set-default-sink", &self.real]);
        }
    }
}

/// A helper process that ends with setu, even if setu is killed.
fn child(program: &str, args: &[&str], stdout: Stdio) -> Result<Child> {
    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(stdout)
        .stderr(Stdio::null())
        .kill_on_drop(true);
    // SAFETY: prctl is async-signal-safe and only affects the child.
    unsafe {
        cmd.pre_exec(|| {
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
            Ok(())
        });
    }
    cmd.spawn()
        .with_context(|| format!("could not run {program} (is it installed?)"))
}

async fn pactl(args: &[&str]) -> Result<String> {
    let out = Command::new("pactl")
        .args(args)
        .output()
        .await
        .context("could not run pactl (install pulseaudio-utils)")?;
    if !out.status.success() {
        bail!("pactl {} failed", args.join(" "));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

async fn default_sink() -> Result<String> {
    pactl(&["get-default-sink"]).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delay_line_holds_sound_back() {
        let mut d = DelayLine::new(3);
        assert_eq!(d.process(&[1, 2]), [0, 0]);
        assert_eq!(d.process(&[3, 4]), [0, 1]);
        assert_eq!(d.process(&[5, 6]), [2, 3]);
        assert_eq!(DelayLine::new(0).process(&[9, 8]), [9, 8]);
    }

    #[test]
    fn volume_is_parsed_and_bounded() {
        assert_eq!(parse_volume("42\n"), 42);
        assert_eq!(parse_volume("900"), 100);
        assert_eq!(parse_volume("loud"), 100);
    }

    #[test]
    fn offset_is_parsed_and_bounded() {
        assert_eq!(parse_offset("120\n"), 120);
        assert_eq!(parse_offset("-200"), -200);
        assert_eq!(parse_offset("9999"), MAX_OFFSET_MS);
        assert_eq!(parse_offset("nonsense"), 0);
        assert_eq!(CHUNK, 1920);
    }
}
