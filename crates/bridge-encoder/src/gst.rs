//! Live capture → H.264 via GStreamer (feature `gstreamer`).
//!
//! Pipeline (buffer ids refer to docs/VIDEO_PIPELINE.md):
//!
//! ```text
//! <capture> ! queue[Q1 leaky=downstream, 1 buffer] ! <upload/convert> ! <encoder name=enc>
//!   ! h264parse config-interval=-1 ! byte-stream/au ! appsink[Q2 max-buffers=2 drop sync=false]
//! ```
//!
//! Encoders are chosen at runtime by trial encode (ADR 0006, S3). The legacy
//! `nvh264enc` is registered on the dev host but fails, so registry presence
//! alone is not enough.
//!
//! Timestamps: the pipeline clock is GStreamer's system clock
//! (CLOCK_MONOTONIC), so `base_time + PTS` is the capture time on the same
//! clock as [`crate::monotonic_us`].

use crate::{
    AuSink, EncodedAu, KeyframeHandle, SourceError, SourceInfo, VideoSource, annexb, monotonic_us,
};
use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_app as gst_app;
use gstreamer_video as gst_video;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use tracing::{info, warn};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Capture {
    /// `videotestsrc` with a clock overlay (glass-to-glass measurements).
    TestPattern,
    /// A PipeWire stream from the ScreenCast portal (`bridge_capture::portal`).
    /// `fd` must stay open while the source runs; `pipewiresrc` dups it.
    PipeWire { fd: i32, node: u32 },
}

/// One candidate encoder: element name, how to get frames into it, and
/// low-latency properties. `{fps}` and `{kbps}`/`{bps}` are substituted.
struct Candidate {
    element: &'static str,
    convert: &'static str,
    props: &'static str,
}

/// Preference order from S3. Rate control avoids CBR filler: vaapih264enc's
/// CBR padded 64% of the stream with zeros (S3).
const CANDIDATES: &[Candidate] = &[
    Candidate {
        element: "vah264lpenc",
        // Not vapostproc: from system memory it capped the live 1080p
        // pipeline at ~45 fps (M1 test). Revisit for DMA-BUF capture (S2).
        convert: "videoconvert ! video/x-raw,format=NV12",
        props: "b-frames=0 key-int-max={fps} rate-control=vbr bitrate={kbps} target-usage=7",
    },
    Candidate {
        element: "vah264enc",
        // Not vapostproc: from system memory it capped the live 1080p
        // pipeline at ~45 fps (M1 test). Revisit for DMA-BUF capture (S2).
        convert: "videoconvert ! video/x-raw,format=NV12",
        props: "b-frames=0 key-int-max={fps} rate-control=vbr bitrate={kbps} target-usage=7",
    },
    Candidate {
        element: "vaapih264enc",
        convert: "videoconvert ! video/x-raw,format=NV12",
        props: "max-bframes=0 keyframe-period={fps} rate-control=vbr bitrate={kbps}",
    },
    Candidate {
        element: "nvcudah264enc",
        convert: "videoconvert ! video/x-raw,format=NV12",
        props: "b-frames=0 gop-size={fps} zero-reorder-delay=true tune=ultra-low-latency rate-control=vbr bitrate={kbps}",
    },
    Candidate {
        element: "openh264enc",
        convert: "videoconvert ! video/x-raw,format=I420",
        props: "gop-size={fps} complexity=low bitrate={bps}",
    },
];

fn encoder_fragment(c: &Candidate, fps: u32, kbps: u32) -> String {
    let props = c
        .props
        .replace("{fps}", &fps.to_string())
        .replace("{kbps}", &kbps.to_string())
        .replace("{bps}", &(kbps as u64 * 1000).to_string());
    format!("{} ! {} name=enc {}", c.convert, c.element, props)
}

/// Run a short encode to EOS and check that the encoder honours a
/// mid-stream keyframe request (the drop-recovery path depends on it).
/// Returns the error text on failure.
fn trial_encode(fragment: &str, w: u32, h: u32, fps: u32) -> Result<(), String> {
    const FRAMES: u64 = 20;
    const FORCE_AT: u64 = 10; // well inside the GOP (key-int = fps >= 20)
    let desc = format!(
        "videotestsrc num-buffers={FRAMES} ! video/x-raw,width={w},height={h},framerate={fps}/1 ! {fragment} \
         ! h264parse name=parse ! video/x-h264,stream-format=byte-stream,alignment=au ! fakesink sync=false"
    );
    let p = gst::parse::launch(&desc)
        .map_err(|e| e.to_string())?
        .downcast::<gst::Pipeline>()
        .map_err(|_| "not a pipeline".to_string())?;
    let enc = p.by_name("enc").ok_or("no encoder")?;
    let parse = p.by_name("parse").ok_or("no parser")?;

    let seen_in = Arc::new(std::sync::atomic::AtomicU64::new(0));
    enc.static_pad("sink")
        .unwrap()
        .add_probe(gst::PadProbeType::BUFFER, {
            let seen_in = seen_in.clone();
            move |pad, _| {
                if seen_in.fetch_add(1, Ordering::SeqCst) == FORCE_AT {
                    pad.send_event(
                        gst_video::DownstreamForceKeyUnitEvent::builder()
                            .all_headers(true)
                            .build(),
                    );
                }
                gst::PadProbeReturn::Ok
            }
        });
    let idr_frames: Arc<Mutex<Vec<u64>>> = Arc::default();
    parse
        .static_pad("src")
        .unwrap()
        .add_probe(gst::PadProbeType::BUFFER, {
            let (idr_frames, n) = (
                idr_frames.clone(),
                Arc::new(std::sync::atomic::AtomicU64::new(0)),
            );
            move |_, info| {
                let i = n.fetch_add(1, Ordering::SeqCst);
                if let Some(b) = info.buffer()
                    && let Ok(m) = b.map_readable()
                    && annexb::is_keyframe(m.as_slice())
                {
                    idr_frames.lock().unwrap().push(i);
                }
                gst::PadProbeReturn::Ok
            }
        });

    p.set_state(gst::State::Playing)
        .map_err(|e| e.to_string())?;
    let bus = p.bus().expect("pipeline has a bus");
    let r = match bus.timed_pop_filtered(
        gst::ClockTime::from_seconds(5),
        &[gst::MessageType::Eos, gst::MessageType::Error],
    ) {
        Some(m) => match m.view() {
            gst::MessageView::Eos(_) => Ok(()),
            gst::MessageView::Error(e) => Err(e.error().to_string()),
            _ => unreachable!(),
        },
        None => Err("timed out".into()),
    };
    let _ = p.set_state(gst::State::Null);
    r?;
    let idrs = idr_frames.lock().unwrap().clone();
    if idrs.first() != Some(&0) {
        return Err(format!(
            "stream does not start with an IDR (IDRs at {idrs:?})"
        ));
    }
    if !idrs.iter().any(|&i| i >= FORCE_AT) {
        return Err(format!(
            "ignored a keyframe request at frame {FORCE_AT} (IDRs at {idrs:?})"
        ));
    }
    Ok(())
}

/// Pick an encoder: `choice` is "auto" or an element name.
pub fn select_encoder(
    choice: &str,
    w: u32,
    h: u32,
    fps: u32,
    kbps: u32,
) -> Result<String, SourceError> {
    let mut tried = vec![];
    for c in CANDIDATES
        .iter()
        .filter(|c| choice == "auto" || c.element == choice)
    {
        if gst::ElementFactory::find(c.element).is_none() {
            tried.push(format!("{}: not installed", c.element));
            continue;
        }
        let frag = encoder_fragment(c, fps, kbps);
        match trial_encode(&frag, w, h, fps) {
            Ok(()) => {
                info!("using the {} H.264 encoder", c.element);
                return Ok(frag);
            }
            Err(e) => {
                tracing::debug!(encoder = c.element, "skipping encoder: {e}");
                tried.push(format!("{}: {e}", c.element));
            }
        }
    }
    if tried.is_empty() {
        tried.push(format!("unknown encoder '{choice}'"));
    }
    Err(SourceError::NoEncoder(tried.join("; ")))
}

#[derive(Clone, Copy)]
struct Entered {
    pts_ns: Option<u64>,
    capture_ts_us: u64,
    at_us: u64,
}

/// Match an encoder output to the frame that produced it (see `start`).
fn take_entry(q: &mut VecDeque<Entered>, out_pts_ns: Option<u64>) -> Option<Entered> {
    if let Some(p) = out_pts_ns
        && let Some(i) = q.iter().position(|e| e.pts_ns == Some(p))
    {
        // Older entries were dropped inside the encoder.
        q.drain(..i);
        return q.pop_front();
    }
    q.pop_front()
}

pub struct GstSource {
    capture: Capture,
    info: SourceInfo,
    encoder_fragment: String,
    force_key: Arc<AtomicBool>,
    running: Arc<AtomicBool>,
    pipeline: Option<gst::Pipeline>,
    bus_thread: Option<JoinHandle<()>>,
    /// A pipeline had to be abandoned. pipewiresrc shares one connection (and
    /// its lock) between all elements with the same fd, so another pipeline
    /// on this fd would block forever in `start`.
    jammed: bool,
}

impl GstSource {
    pub fn new(
        capture: Capture,
        w: u32,
        h: u32,
        fps: u32,
        kbps: u32,
        encoder: &str,
    ) -> Result<Self, SourceError> {
        gst::init().map_err(|e| SourceError::Pipeline(e.to_string()))?;
        let frag = select_encoder(encoder, w, h, fps, kbps)?;
        let element = CANDIDATES
            .iter()
            .find(|c| frag.contains(&format!(" {} name=enc", c.element)))
            .map(|c| c.element)
            .unwrap_or("?");
        Ok(GstSource {
            capture,
            info: SourceInfo {
                encoder: element.to_string(),
                width: w,
                height: h,
                fps,
                bitrate_kbps: kbps,
            },
            encoder_fragment: frag,
            force_key: Arc::new(AtomicBool::new(false)),
            running: Arc::new(AtomicBool::new(false)),
            pipeline: None,
            bus_thread: None,
            jammed: false,
        })
    }

    fn capture_fragment(&self) -> String {
        let SourceInfo {
            width: w,
            height: h,
            fps,
            ..
        } = self.info;
        match self.capture {
            Capture::TestPattern => format!(
                "videotestsrc is-live=true pattern=ball ! video/x-raw,width={w},height={h},framerate={fps}/1 \
                 ! clockoverlay time-format=\"%H:%M:%S\" font-desc=\"Sans 40\" halignment=center valignment=top \
                 ! timeoverlay font-desc=\"Sans 40\" halignment=center valignment=bottom"
            ),
            // Frames arrive on damage only. keepalive-time re-sends the last
            // frame on a static screen so keyframe requests are answered
            // within 100 ms. min-buffers: cosmic-screencast offers 4 buffers
            // by default (range 1-32), and this pipeline can hold 4 at once
            // (keepalive's last frame, videorate's previous frame, the leaky
            // queue, the encoder input). With none left to fill, the stream
            // stalled for good with no error (2026-12-07); ask for 8.
            // always-copy: without it, keepalive deadlocks pipewiresrc (1.6.8).
            // Its thread drops the previous frame holding the loop lock and
            // wants the pool lock, while our encoder thread, releasing another
            // frame, holds the pool lock and wants the loop lock (2026-12-22;
            // happens when frames arrive faster than they are encoded).
            // Copied frames are given back at once, on pipewiresrc's own
            // thread. videorate caps a 144 Hz monitor at the stream
            // fps (drop only, never duplicates). videoscale letterboxes the monitor into the
            // stream size (normally identical: the virtual output's mode is
            // set to the stream size).
            Capture::PipeWire { fd, node } => format!(
                "pipewiresrc fd={fd} path={node} always-copy=true keepalive-time=100 min-buffers=8 do-timestamp=true \
                 ! videorate drop-only=true max-rate={fps} \
                 ! videoscale ! video/x-raw,width={w},height={h},pixel-aspect-ratio=1/1"
            ),
        }
    }
}

impl VideoSource for GstSource {
    fn info(&self) -> SourceInfo {
        self.info.clone()
    }

    fn set_size(&mut self, width: u32, height: u32) -> bool {
        // The encoder fragment is size-independent; capture caps follow info.
        self.info.width = width;
        self.info.height = height;
        true
    }

    fn start(&mut self, sink: AuSink) -> Result<(), SourceError> {
        let perr = |e: &dyn std::fmt::Display| SourceError::Pipeline(e.to_string());
        if self.jammed {
            return Err(SourceError::Pipeline(
                "the previous capture is stuck; a new screen share is needed".into(),
            ));
        }
        let desc = format!(
            "{} ! queue leaky=downstream max-size-buffers=1 max-size-bytes=0 max-size-time=0 ! {} \
             ! h264parse config-interval=-1 ! video/x-h264,stream-format=byte-stream,alignment=au \
             ! appsink name=sink max-buffers=2 drop=true sync=false",
            self.capture_fragment(),
            self.encoder_fragment
        );
        tracing::debug!(pipeline = %desc, "starting");
        let pipeline = gst::parse::launch(&desc)
            .map_err(|e| perr(&e))?
            .downcast::<gst::Pipeline>()
            .map_err(|_| SourceError::Pipeline("not a pipeline".into()))?;
        let enc = pipeline
            .by_name("enc")
            .ok_or_else(|| SourceError::Pipeline("no encoder".into()))?;
        let appsink = pipeline
            .by_name("sink")
            .and_then(|e| e.downcast::<gst_app::AppSink>().ok())
            .ok_or_else(|| SourceError::Pipeline("no appsink".into()))?;

        // Capture time and encode latency are recorded where a frame enters
        // the encoder, then matched to encoder output. Some encoders rewrite
        // timestamps (nvcudah264enc shifts PTS by exactly 1 h on GStreamer
        // 1.24), so output PTS can't be trusted. Match on PTS when it agrees,
        // otherwise take the oldest entry: with no B-frames, output order is
        // input order. Bounded to 64 entries.
        let entered: Arc<Mutex<VecDeque<Entered>>> = Arc::default();
        {
            let entered = entered.clone();
            let pipeline_weak = pipeline.downgrade();
            let force_key = self.force_key.clone();
            enc.static_pad("sink").expect("encoder sink pad").add_probe(
                gst::PadProbeType::BUFFER,
                move |pad, info| {
                    // Keyframe requests go in as a *downstream* force-key-unit
                    // event just ahead of this buffer. vah264lpenc ignored the
                    // upstream variant on its src pad (M1 test); all four
                    // encoders honour this one. The pad stream lock is
                    // recursive, so sending from the probe is safe.
                    if force_key.swap(false, Ordering::SeqCst) {
                        let ev = gst_video::DownstreamForceKeyUnitEvent::builder()
                            .all_headers(true)
                            .build();
                        pad.send_event(ev);
                    }
                    let now = monotonic_us();
                    let pts = info.buffer().and_then(|b| b.pts());
                    let base = pipeline_weak.upgrade().and_then(|p| p.base_time());
                    let capture_ts_us = match (base, pts) {
                        (Some(b), Some(p)) => (b + p).useconds(),
                        _ => now,
                    };
                    let mut q = entered.lock().unwrap();
                    if q.len() >= 64 {
                        q.pop_front();
                    }
                    q.push_back(Entered {
                        pts_ns: pts.map(|p| p.nseconds()),
                        capture_ts_us,
                        at_us: now,
                    });
                    gst::PadProbeReturn::Ok
                },
            );
        }

        appsink.set_callbacks(
            gst_app::AppSinkCallbacks::builder()
                .new_sample(move |s| {
                    let sample = s.pull_sample().map_err(|_| gst::FlowError::Eos)?;
                    let buf = sample.buffer().ok_or(gst::FlowError::Error)?;
                    let map = buf.map_readable().map_err(|_| gst::FlowError::Error)?;
                    let now = monotonic_us();
                    let entry = take_entry(
                        &mut entered.lock().unwrap(),
                        buf.pts().map(|p| p.nseconds()),
                    );
                    let data = map.as_slice().to_vec();
                    sink(EncodedAu {
                        // The bitstream is authoritative: vah264lpenc's buffer
                        // flags disagreed with the actual IDR NALs (M1 test).
                        keyframe: annexb::is_keyframe(&data),
                        data,
                        capture_ts_us: entry.map_or(now, |e| e.capture_ts_us),
                        encode_latency_us: entry.map(|e| now.saturating_sub(e.at_us)),
                    });
                    Ok(gst::FlowSuccess::Ok)
                })
                .build(),
        );

        // Make sure the pipeline clock is the monotonic system clock.
        let clock = gst::SystemClock::obtain();
        clock.set_property("clock-type", gst::ClockType::Monotonic);
        pipeline.use_clock(Some(&clock));

        if let Err(e) = play(&pipeline) {
            self.jammed |= !stop_pipeline(pipeline);
            return Err(e);
        }
        self.running.store(true, Ordering::SeqCst);

        let bus = pipeline.bus().expect("pipeline has a bus");
        let running = self.running.clone();
        self.bus_thread = Some(
            std::thread::Builder::new()
                .name("setu-gst-bus".into())
                .spawn(move || {
                    while running.load(Ordering::SeqCst) {
                        let Some(m) = bus.timed_pop_filtered(
                            gst::ClockTime::from_mseconds(200),
                            &[
                                gst::MessageType::Error,
                                gst::MessageType::Warning,
                                gst::MessageType::Eos,
                            ],
                        ) else {
                            continue;
                        };
                        match m.view() {
                            gst::MessageView::Error(e) => {
                                warn!(
                                    "pipeline error from {:?}: {} ({:?})",
                                    e.src().map(|s| s.path_string()),
                                    e.error(),
                                    e.debug()
                                );
                                break;
                            }
                            gst::MessageView::Warning(w) => {
                                warn!("pipeline warning: {}", w.error())
                            }
                            gst::MessageView::Eos(_) => {
                                info!("pipeline EOS");
                                break;
                            }
                            _ => {}
                        }
                    }
                })?,
        );
        self.pipeline = Some(pipeline);
        Ok(())
    }

    fn keyframe_handle(&self) -> KeyframeHandle {
        let f = self.force_key.clone();
        Arc::new(move || f.store(true, Ordering::SeqCst))
    }

    fn stop(&mut self) {
        self.running.store(false, Ordering::SeqCst);
        if let Some(p) = self.pipeline.take() {
            self.jammed |= !stop_pipeline(p);
        }
        if let Some(t) = self.bus_thread.take() {
            let _ = t.join();
        }
    }
}

/// How long [`play`] waits. Capture normally starts well within a second.
const START_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

/// Set `p` to Playing, but give up after [`START_TIMEOUT`]. pipewiresrc waits
/// 30 s for a screen share that sends nothing (2026-12-22), and the caller
/// can't answer the tablet or Ctrl+C meanwhile.
fn play(p: &gst::Pipeline) -> Result<(), SourceError> {
    let (tx, rx) = std::sync::mpsc::channel();
    let p = p.clone();
    std::thread::Builder::new()
        .name("setu-gst-start".into())
        .spawn(move || {
            let _ = tx.send(p.set_state(gst::State::Playing));
        })?;
    match rx.recv_timeout(START_TIMEOUT) {
        Ok(Ok(_)) => Ok(()),
        Ok(Err(e)) => Err(SourceError::Pipeline(e.to_string())),
        Err(_) => Err(SourceError::Pipeline(format!(
            "nothing arrived from the screen share within {} s",
            START_TIMEOUT.as_secs()
        ))),
    }
}

/// How long [`stop_pipeline`] waits before abandoning a pipeline.
const STOP_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(2);

/// Set `p` to Null, but give up after [`STOP_TIMEOUT`]. A jammed PipeWire
/// stream made `set_state(Null)` block forever (2026-12-07): Ctrl+C hung,
/// and so would a watchdog restart. An abandoned pipeline stays on its own
/// thread until the process exits. Returns false if it was abandoned.
fn stop_pipeline(p: gst::Pipeline) -> bool {
    let (tx, rx) = std::sync::mpsc::channel();
    let spawned = std::thread::Builder::new()
        .name("setu-gst-stop".into())
        .spawn(move || {
            let _ = p.set_state(gst::State::Null);
            let _ = tx.send(());
        });
    if let Err(e) = spawned {
        warn!("could not stop the pipeline on its own thread: {e}");
        return false;
    }
    if rx.recv_timeout(STOP_TIMEOUT).is_err() {
        warn!(
            "capture pipeline did not stop within {} s; abandoning it",
            STOP_TIMEOUT.as_secs()
        );
        return false;
    }
    true
}

impl Drop for GstSource {
    fn drop(&mut self) {
        self.stop();
    }
}
