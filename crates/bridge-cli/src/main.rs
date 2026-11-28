//! `setu` — Milestone 1 host CLI.

mod dev_client;
mod doctor;
mod host;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand, ValueEnum};
use std::net::SocketAddr;
use std::path::PathBuf;

#[derive(Parser)]
#[command(
    name = "setu",
    version,
    about = "Linux → Android display bridge (M1 prototype)"
)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Report detected session, compositor, encoders, network and virtual-output state.
    Doctor,
    /// Serve one Android client with an H.264 stream.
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

#[derive(clap::Args, Debug)]
pub struct StreamArgs {
    /// Address to listen on, e.g. the USB-tethering interface IP. 0.0.0.0 is refused unless --allow-any-interface.
    #[arg(long)]
    listen: SocketAddr,
    /// Listen on all interfaces even though M1 has no authentication.
    #[arg(long)]
    allow_any_interface: bool,
    #[arg(long, value_enum, default_value = "file")]
    source: SourceKind,
    /// H.264 Annex-B file for `--source file`.
    #[arg(long)]
    file: Option<PathBuf>,
    /// Output size, WIDTHxHEIGHT.
    #[arg(long, default_value = "1920x1080", value_parser = parse_size)]
    size: (u32, u32),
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
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();
    match Cli::parse().cmd {
        Cmd::Doctor => doctor::run(),
        Cmd::DevClient { connect, seconds } => dev_client::run(connect, seconds).await,
        Cmd::Stream(args) => {
            #[cfg(feature = "gstreamer")]
            if args.source == SourceKind::Portal {
                // The portal session must outlive every pipeline built on it.
                let cap = bridge_capture::portal::open_monitor(!args.choose_again).await?;
                if let Some((pw, ph)) = cap.size {
                    let (w, h) = args.size;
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
                    args.size.0,
                    args.size.1,
                    args.fps,
                    args.bitrate_kbps,
                    &args.encoder,
                )?);
                let r = host::serve(args, source).await;
                cap.close().await;
                return r;
            }
            let source = make_source(&args)?;
            host::serve(args, source).await
        }
    }
}

fn make_source(args: &StreamArgs) -> Result<Box<dyn bridge_encoder::VideoSource>> {
    let (w, h) = args.size;
    match args.source {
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
