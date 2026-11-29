//! Encoded-video sources for the bridge.
//!
//! A [`VideoSource`] produces H.264 Annex-B access units and pushes them to a
//! sink callback on its own thread. Implementations:
//! - [`file::FileSource`]: replays a pre-encoded `.h264` file at a fixed rate
//!   (transport/decoder testing without a live encoder).
//! - `gst::GstSource` (feature `gstreamer`): live capture → H.264 encode via
//!   a runtime-probed GStreamer encoder (ADR 0006).
//!
//! Timestamps use CLOCK_MONOTONIC in µs ([`monotonic_us`]), the same clock
//! as GStreamer's system clock, so capture times from either path compare
//! directly with the Ping/Pong clock sync.

pub mod annexb;
pub mod file;
#[cfg(feature = "gstreamer")]
pub mod gst;
pub mod sps;

use std::sync::Arc;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum SourceError {
    #[error("i/o: {0}")]
    Io(#[from] std::io::Error),
    #[error("invalid input: {0}")]
    Invalid(String),
    #[error("no usable H.264 encoder: {0}")]
    NoEncoder(String),
    #[error("pipeline: {0}")]
    Pipeline(String),
}

/// One encoded access unit (one frame).
#[derive(Debug, Clone)]
pub struct EncodedAu {
    pub data: Vec<u8>,
    pub keyframe: bool,
    /// Capture time, CLOCK_MONOTONIC µs.
    pub capture_ts_us: u64,
    /// Encoder input → output time, if the source can measure it.
    pub encode_latency_us: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceInfo {
    pub encoder: String,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub bitrate_kbps: u32,
}

pub type AuSink = Arc<dyn Fn(EncodedAu) + Send + Sync>;

/// Cheap, thread-safe "send an IDR as soon as possible" trigger.
pub type KeyframeHandle = Arc<dyn Fn() + Send + Sync>;

pub trait VideoSource: Send {
    fn info(&self) -> SourceInfo;
    /// Start producing; `sink` is called from a source-owned thread.
    fn start(&mut self, sink: AuSink) -> Result<(), SourceError>;
    /// A trigger that requests an IDR. Valid across start/stop cycles and
    /// callable from any thread (including from inside the sink).
    fn keyframe_handle(&self) -> KeyframeHandle;
    fn stop(&mut self);
    /// Change the output size for the next `start`. Returns false if this
    /// source has a fixed size (e.g. a pre-encoded file).
    fn set_size(&mut self, _width: u32, _height: u32) -> bool {
        false
    }
}

/// CLOCK_MONOTONIC in microseconds.
pub fn monotonic_us() -> u64 {
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: valid pointer to a timespec; CLOCK_MONOTONIC always exists on Linux.
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) };
    ts.tv_sec as u64 * 1_000_000 + ts.tv_nsec as u64 / 1_000
}
