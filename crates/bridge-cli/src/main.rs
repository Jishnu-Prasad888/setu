//! `setu` — Milestone 1 host CLI.

mod align;
mod audio;
mod cosmic;
mod dev_client;
mod doctor;
mod host;
#[cfg(feature = "gstreamer")]
mod start;
mod status;
mod tether;
mod vout;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand, ValueEnum};
use std::net::SocketAddr;
use std::path::PathBuf;

#[derive(Parser)]
#[command(
    name = "setu",
    version,
    about = "Linux → Android display bridge",
    long_about = "Linux → Android display bridge.\n\n\
        `setu start` adds the tablet as a second screen and streams it; `setu stop` (or Ctrl+C) \
        removes it again. `setu` alone mirrors a screen you pick.",
    args_conflicts_with_subcommands = true
)]
struct Cli {
    #[command(subcommand)]
    cmd: Option<Cmd>,
    /// Options for the default action (same as `setu stream`).
    #[command(flatten)]
    stream: StreamArgs,
}

#[derive(Subcommand)]
enum Cmd {
    /// Add the tablet as a second screen and stream it (Ctrl+C or `setu stop` to end).
    #[cfg(feature = "gstreamer")]
    Start(start::StartArgs),
    /// Stop `setu start` and remove the tablet screen; the laptop screen goes back to 0,0.
    Stop,
    /// Place the tablet screen where the tablet really is, so the mouse crosses
    /// over in a straight line. Run it while the tablet shows its picture.
    Align,
    /// Line up the two sets of speakers when using `--audio`, also while
    /// running: above 0 delays the computer's, below 0 the tablet's.
    AudioSync {
        /// Milliseconds, -500 to 500.
        #[arg(allow_negative_numbers = true, value_parser = clap::value_parser!(i32).range(-500..=500))]
        ms: i32,
    },
    /// Set the tablet's media volume while it is connected with `--audio`.
    AudioVolume {
        /// Percent, 0 to 100.
        #[arg(value_parser = clap::value_parser!(u8).range(..=100))]
        percent: u8,
    },
    /// Report detected session, compositor, encoders, network and virtual-output state.
    Doctor,
    /// Share the screen with the tablet (the default when no command is given).
    Stream(StreamArgs),
    /// Headless stand-in for the Android app (development/CI only).
    DevClient {
        #[arg(long)]
        connect: SocketAddr,
        #[arg(long, default_value_t = 5)]
        seconds: u64,
    },
}

#[derive(Clone, Copy, ValueEnum, PartialEq, Eq, Debug)]
pub enum SourceKind {
    /// Replay a pre-encoded Annex-B file (`--file`).
    File,
    /// Live GStreamer test pattern with a clock overlay (feature `gstreamer`).
    Test,
    /// A monitor chosen in the ScreenCast portal dialog, via PipeWire (feature `gstreamer`).
    Portal,
}

#[derive(clap::Args, Debug, Clone)]
pub struct StreamArgs {
    /// Listen on this exact address instead of finding the USB-tethering link
    /// automatically (e.g. a Wi-Fi IP). 0.0.0.0 is refused unless --allow-any-interface.
    #[arg(long)]
    listen: Option<SocketAddr>,
    /// TCP port when the address is found automatically.
    #[arg(long, default_value_t = 7878)]
    port: u16,
    /// Listen on all interfaces even though M1 has no authentication.
    #[arg(long)]
    allow_any_interface: bool,
    /// What to stream. Default: `portal` (your screen) in builds with live
    /// sources, otherwise `file`.
    #[arg(long, value_enum)]
    source: Option<SourceKind>,
    /// H.264 Annex-B file for `--source file`.
    #[arg(long)]
    file: Option<PathBuf>,
    /// Stream size, WIDTHxHEIGHT [default: 1920x1080; `start --fit`: fit the connected device's screen].
    #[arg(long, value_parser = parse_size)]
    size: Option<(u32, u32)>,
    #[arg(long, default_value_t = 60)]
    fps: u32,
    /// Target bitrate (live encoders only).
    #[arg(long, default_value_t = 20_000)]
    bitrate_kbps: u32,
    /// Encoder: auto, or a GStreamer element name (live sources only).
    #[arg(long, default_value = "auto")]
    encoder: String,
    /// Append per-second metrics as JSON lines to this file.
    #[arg(long)]
    metrics: Option<PathBuf>,
    /// Stop after this many seconds (soak tests).
    #[arg(long)]
    duration_secs: Option<u64>,
    /// `--source portal`: ignore the remembered monitor and show the picker again.
    #[arg(long)]
    choose_again: bool,
    /// Don't let the tablet's touchscreen control this computer.
    #[arg(long)]
    no_touch: bool,
    /// Allow touch with `--listen` too. There is no authentication yet, so
    /// anyone who can reach that address could then control this computer.
    #[arg(long, conflicts_with = "no_touch")]
    allow_remote_touch: bool,
    /// Play this computer's sound on the tablet too.
    #[arg(long)]
    audio: bool,
}

impl StreamArgs {
    pub fn size(&self) -> (u32, u32) {
        self.size.unwrap_or((1920, 1080))
    }

    /// Touch is on over the USB-tethering link unless switched off.
    #[cfg(feature = "gstreamer")]
    pub fn touch(&self) -> bool {
        !self.no_touch && (self.listen.is_none() || self.allow_remote_touch)
    }
}

fn parse_size(s: &str) -> Result<(u32, u32), String> {
    let (w, h) = s.split_once(['x', 'X']).ok_or("expected WIDTHxHEIGHT")?;
    let w: u32 = w.parse().map_err(|_| "bad width")?;
    let h: u32 = h.parse().map_err(|_| "bad height")?;
    if !(160..=7680).contains(&w)
        || !(120..=4320).contains(&h)
        || !w.is_multiple_of(2)
        || !h.is_multiple_of(2)
    {
        return Err("size out of range (even dimensions, 160x120..7680x4320)".into());
    }
    Ok((w, h))
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    let filter =
        tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into());
    #[cfg(feature = "gstreamer")]
    let guided = matches!(cli.cmd, Some(Cmd::Start(_)));
    #[cfg(not(feature = "gstreamer"))]
    let guided = false;
    if guided {
        // `setu start` talks to people: plain messages, no timestamps/targets.
        tracing_subscriber::fmt()
            .with_env_filter(filter)
            .without_time()
            .with_target(false)
            .with_level(false)
            .init();
    } else {
        tracing_subscriber::fmt().with_env_filter(filter).init();
    }
    match cli.cmd.unwrap_or(Cmd::Stream(cli.stream)) {
        Cmd::Doctor => doctor::run(),
        #[cfg(feature = "gstreamer")]
        Cmd::Start(a) => start::run(a).await,
        Cmd::Stop => start_stop(),
        Cmd::Align => align::run(),
        Cmd::AudioSync { ms } => audio::write_offset(ms),
        Cmd::AudioVolume { percent } => audio::write_volume(percent),
        Cmd::DevClient { connect, seconds } => dev_client::run(connect, seconds).await,
        Cmd::Stream(mut args) => {
            args.source.get_or_insert(if cfg!(feature = "gstreamer") {
                SourceKind::Portal
            } else {
                SourceKind::File
            });
            #[cfg(feature = "gstreamer")]
            if args.source == Some(SourceKind::Portal) {
                // The portal session must outlive every pipeline built on it.
                let cap =
                    bridge_capture::portal::open_monitor(!args.choose_again, args.touch()).await?;
                if let Some((pw, ph)) = cap.size {
                    let (w, h) = args.size();
                    if u64::from(w) * ph as u64 != u64::from(h) * pw as u64 {
                        tracing::warn!(
                            "captured monitor is {pw}x{ph} but the stream is {w}x{h}; the picture will be \
                             letterboxed. Set the virtual output's mode to {w}x{h} in COSMIC Settings → Displays"
                        );
                    }
                }
                let source = Box::new(bridge_encoder::gst::GstSource::new(
                    bridge_encoder::gst::Capture::PipeWire {
                        fd: cap.fd(),
                        node: cap.node_id,
                    },
                    args.size().0,
                    args.size().1,
                    args.fps,
                    args.bitrate_kbps,
                    &args.encoder,
                )?);
                let touch = cap.touch().map(start::touch_sink);
                let r = host::serve(args, source, None, touch).await;
                cap.close().await;
                return r;
            }
            let source = make_source(&args)?;
            host::serve(args, source, None, None).await
        }
    }
}

fn make_source(args: &StreamArgs) -> Result<Box<dyn bridge_encoder::VideoSource>> {
    let (w, h) = args.size();
    match args.source.unwrap_or(SourceKind::File) {
        SourceKind::File => {
            let path = args
                .file
                .as_ref()
                .context("--source file needs --file <path.h264>")?;
            let src = bridge_encoder::file::FileSource::open(path, w, h, args.fps)?;
            tracing::info!(
                access_units = src.access_units(),
                "loaded {}",
                path.display()
            );
            Ok(Box::new(src))
        }
        #[cfg(feature = "gstreamer")]
        SourceKind::Portal => unreachable!("handled in main"),
        #[cfg(feature = "gstreamer")]
        SourceKind::Test => Ok(Box::new(bridge_encoder::gst::GstSource::new(
            bridge_encoder::gst::Capture::TestPattern,
            w,
            h,
            args.fps,
            args.bitrate_kbps,
            &args.encoder,
        )?)),
        #[cfg(not(feature = "gstreamer"))]
        SourceKind::Test | SourceKind::Portal => {
            anyhow::bail!("this build has no live sources; rebuild with `--features gstreamer`")
        }
    }
}

/// `setu stop`: end a running `setu start`, then remove the tablet screen
/// here (this terminal can show the password prompt).
fn start_stop() -> Result<()> {
    let running = running_start_pids();
    for &pid in &running {
        // It removes its own screen on the way out (no password needed).
        println!("Stopping setu start (pid {pid})…");
        let _ = std::process::Command::new("kill")
            .args(["-TERM", &pid.to_string()])
            .status();
    }
    for _ in 0..150 {
        if running
            .iter()
            .all(|p| !std::path::Path::new(&format!("/proc/{p}")).exists())
        {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    if vout::device_exists() {
        // Left over (e.g. an older setu was killed): remove it here.
        println!("Removing the tablet screen…");
    }
    vout::tear_down()?;
    println!("Done: the tablet screen is gone and your laptop screen is back at 0,0.");
    Ok(())
}

/// Other `setu start` processes of this user (found via /proc, so a killed
/// or older instance is never missed).
pub fn running_start_pids() -> Vec<u32> {
    let me = std::process::id();
    let Ok(dir) = std::fs::read_dir("/proc") else {
        return vec![];
    };
    dir.filter_map(|e| e.ok()?.file_name().to_str()?.parse::<u32>().ok())
        .filter(|&pid| pid != me)
        .filter(|pid| {
            std::fs::read(format!("/proc/{pid}/cmdline")).is_ok_and(|c| {
                let argv: Vec<&[u8]> = c.split(|&b| b == 0).collect();
                argv.first().is_some_and(|a| a.ends_with(b"setu"))
                    && argv.get(1).is_some_and(|a| *a == b"start")
            })
        })
        .collect()
}
