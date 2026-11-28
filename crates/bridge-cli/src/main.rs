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
    /// ScreenCast portal → PipeWire (feature `gstreamer`; after S2).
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
        SourceKind::Test | SourceKind::Portal => {
            let kind = if args.source == SourceKind::Test {
                bridge_encoder::gst::Capture::TestPattern
            } else {
                bridge_encoder::gst::Capture::Portal
            };
            Ok(Box::new(bridge_encoder::gst::GstSource::new(
                kind,
                w,
                h,
                args.fps,
                args.bitrate_kbps,
                &args.encoder,
            )?))
        }
        #[cfg(not(feature = "gstreamer"))]
        SourceKind::Test | SourceKind::Portal => {
            anyhow::bail!("this build has no live sources; rebuild with `--features gstreamer`")
        }
    }
}
