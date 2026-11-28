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
    AuSink, EncodedAu, KeyframeHandle, SourceError, SourceInfo, VideoSource, monotonic_us,
};
use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_app as gst_app;
use gstreamer_video as gst_video;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use tracing::{info, warn};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Capture {
    /// `videotestsrc` with a clock overlay (glass-to-glass measurements).
    TestPattern,
    /// ScreenCast portal → PipeWire. Lands with spike S2.
    Portal,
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
        convert: "vapostproc ! video/x-raw(memory:VAMemory),format=NV12",
        props: "b-frames=0 key-int-max={fps} rate-control=vbr bitrate={kbps} target-usage=7",
    },
    Candidate {
        element: "vah264enc",
        convert: "vapostproc ! video/x-raw(memory:VAMemory),format=NV12",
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

/// Run a short encode to EOS. Returns the error text on failure.
fn trial_encode(fragment: &str, w: u32, h: u32, fps: u32) -> Result<(), String> {
    let desc = format!(
        "videotestsrc num-buffers=10 ! video/x-raw,width={w},height={h},framerate={fps}/1 ! {fragment} \
         ! h264parse ! fakesink sync=false"
    );
    let p = gst::parse::launch(&desc).map_err(|e| e.to_string())?;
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
    r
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
                info!(encoder = c.element, "trial encode ok");
                return Ok(frag);
            }
            Err(e) => {
                warn!(encoder = c.element, "trial encode failed: {e}");
                tried.push(format!("{}: {e}", c.element));
            }
        }
    }
    if tried.is_empty() {
        tried.push(format!("unknown encoder '{choice}'"));
    }
    Err(SourceError::NoEncoder(tried.join("; ")))
}

pub struct GstSource {
    capture: Capture,
    info: SourceInfo,
    encoder_fragment: String,
    force_key: Arc<AtomicBool>,
    running: Arc<AtomicBool>,
    pipeline: Option<gst::Pipeline>,
    bus_thread: Option<JoinHandle<()>>,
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
        if capture == Capture::Portal {
            return Err(SourceError::Pipeline(
                "portal capture is not implemented yet (spike S2); use --source test or --source file".into(),
            ));
        }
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
            Capture::Portal => unreachable!("rejected in new()"),
        }
    }
}

impl VideoSource for GstSource {
    fn info(&self) -> SourceInfo {
        self.info.clone()
    }

    fn start(&mut self, sink: AuSink) -> Result<(), SourceError> {
        let perr = |e: &dyn std::fmt::Display| SourceError::Pipeline(e.to_string());
        let desc = format!(
            "{} ! queue leaky=downstream max-size-buffers=1 max-size-bytes=0 max-size-time=0 ! {} \
             ! h264parse config-interval=-1 ! video/x-h264,stream-format=byte-stream,alignment=au \
             ! appsink name=sink max-buffers=2 drop=true sync=false",
            self.capture_fragment(),
            self.encoder_fragment
        );
        info!(pipeline = %desc, "starting");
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

        // Encode latency: encoder sink-pad entry time keyed by PTS.
        let entered: Arc<Mutex<HashMap<u64, u64>>> = Arc::default();
        {
            let entered = entered.clone();
            enc.static_pad("sink").expect("encoder sink pad").add_probe(
                gst::PadProbeType::BUFFER,
                move |_, info| {
                    if let Some(pts) = info.buffer().and_then(|b| b.pts()) {
                        let mut m = entered.lock().unwrap();
                        if m.len() > 256 {
                            m.clear(); // bound: encoder may drop frames
                        }
                        m.insert(pts.nseconds(), monotonic_us());
                    }
                    gst::PadProbeReturn::Ok
                },
            );
        }

        // Keyframe requests: an upstream force-key-unit event on the
        // encoder's src pad, sent from the appsink thread when flagged.
        let enc_src = enc.static_pad("src").expect("encoder src pad");
        let force_key = self.force_key.clone();
        let pipeline_weak = pipeline.downgrade();
        appsink.set_callbacks(
            gst_app::AppSinkCallbacks::builder()
                .new_sample(move |s| {
                    if force_key.swap(false, Ordering::SeqCst) {
                        let ev = gst_video::UpstreamForceKeyUnitEvent::builder()
                            .all_headers(true)
                            .build();
                        enc_src.send_event(ev);
                    }
                    let sample = s.pull_sample().map_err(|_| gst::FlowError::Eos)?;
                    let buf = sample.buffer().ok_or(gst::FlowError::Error)?;
                    let map = buf.map_readable().map_err(|_| gst::FlowError::Error)?;
                    let pts = buf.pts();
                    let base = pipeline_weak.upgrade().and_then(|p| p.base_time());
                    let now = monotonic_us();
                    let capture_ts_us = match (base, pts) {
                        (Some(b), Some(p)) => (b + p).useconds(),
                        _ => now,
                    };
                    let encode_latency_us = pts
                        .and_then(|p| entered.lock().unwrap().remove(&p.nseconds()))
                        .map(|t| now.saturating_sub(t));
                    sink(EncodedAu {
                        data: map.as_slice().to_vec(),
                        keyframe: !buf.flags().contains(gst::BufferFlags::DELTA_UNIT),
                        capture_ts_us,
                        encode_latency_us,
                    });
                    Ok(gst::FlowSuccess::Ok)
                })
                .build(),
        );

        // Make sure the pipeline clock is the monotonic system clock.
        let clock = gst::SystemClock::obtain();
        clock.set_property("clock-type", gst::ClockType::Monotonic);
        pipeline.use_clock(Some(&clock));

        pipeline
            .set_state(gst::State::Playing)
            .map_err(|e| perr(&e))?;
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
            let _ = p.set_state(gst::State::Null);
        }
        if let Some(t) = self.bus_thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for GstSource {
    fn drop(&mut self) {
        self.stop();
    }
}
