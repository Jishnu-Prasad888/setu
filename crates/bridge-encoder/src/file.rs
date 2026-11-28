//! Replay a pre-encoded H.264 Annex-B file in a loop at a fixed frame rate.
//!
//! Lets the transport, Android decoder and metrics be tested without a live
//! encoder. Generate a suitable file with, for example:
//!
//! ```sh
//! gst-launch-1.0 videotestsrc num-buffers=600 pattern=ball ! \
//!   video/x-raw,width=1920,height=1080,framerate=60/1 ! timeoverlay ! \
//!   videoconvert ! video/x-raw,format=I420 ! openh264enc gop-size=60 ! \
//!   h264parse config-interval=-1 ! video/x-h264,stream-format=byte-stream,alignment=au ! \
//!   filesink location=test.h264
//! ```

use crate::{
    AuSink, EncodedAu, KeyframeHandle, SourceError, SourceInfo, VideoSource, annexb, monotonic_us,
};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

pub struct FileSource {
    aus: Arc<Vec<(Vec<u8>, bool)>>,
    info: SourceInfo,
    force_key: Arc<AtomicBool>,
    running: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl FileSource {
    pub fn open(path: &Path, width: u32, height: u32, fps: u32) -> Result<Self, SourceError> {
        let data = std::fs::read(path)?;
        let aus: Vec<(Vec<u8>, bool)> = annexb::split_access_units(&data)
            .into_iter()
            .map(|au| {
                let k = annexb::is_keyframe(&au);
                (au, k)
            })
            .collect();
        if aus.is_empty() {
            return Err(SourceError::Invalid("no H.264 access units found".into()));
        }
        if !aus[0].1 {
            return Err(SourceError::Invalid(
                "file must start with an IDR access unit".into(),
            ));
        }
        let bytes: usize = aus.iter().map(|(a, _)| a.len()).sum();
        let bitrate_kbps = (bytes as u64 * 8 * fps as u64 / aus.len() as u64 / 1000) as u32;
        Ok(FileSource {
            aus: Arc::new(aus),
            info: SourceInfo {
                encoder: format!("file:{}", path.display()),
                width,
                height,
                fps,
                bitrate_kbps,
            },
            force_key: Arc::new(AtomicBool::new(false)),
            running: Arc::new(AtomicBool::new(false)),
            thread: None,
        })
    }

    pub fn access_units(&self) -> usize {
        self.aus.len()
    }
}

impl VideoSource for FileSource {
    fn info(&self) -> SourceInfo {
        self.info.clone()
    }

    fn start(&mut self, sink: AuSink) -> Result<(), SourceError> {
        self.running.store(true, Ordering::SeqCst);
        let (aus, running, force_key) = (
            self.aus.clone(),
            self.running.clone(),
            self.force_key.clone(),
        );
        let period = Duration::from_secs_f64(1.0 / self.info.fps.max(1) as f64);
        self.thread = Some(
            std::thread::Builder::new()
                .name("setu-file-source".into())
                .spawn(move || {
                    let mut i = 0usize;
                    let mut next = Instant::now();
                    while running.load(Ordering::SeqCst) {
                        if force_key.swap(false, Ordering::SeqCst) {
                            // Jump forward to the next IDR (wrapping to 0).
                            i = (i..aus.len()).find(|&j| aus[j].1).unwrap_or(0);
                        }
                        let (au, key) = &aus[i];
                        sink(EncodedAu {
                            data: au.clone(),
                            keyframe: *key,
                            capture_ts_us: monotonic_us(),
                            encode_latency_us: None,
                        });
                        i = (i + 1) % aus.len();
                        // Looping back to frame 0 is fine: frame 0 is an IDR.
                        next += period;
                        let now = Instant::now();
                        if next > now {
                            std::thread::sleep(next - now);
                        } else {
                            next = now; // don't burst to catch up
                        }
                    }
                })?,
        );
        Ok(())
    }

    fn keyframe_handle(&self) -> KeyframeHandle {
        let f = self.force_key.clone();
        Arc::new(move || f.store(true, Ordering::SeqCst))
    }

    fn stop(&mut self) {
        self.running.store(false, Ordering::SeqCst);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for FileSource {
    fn drop(&mut self) {
        self.stop();
    }
}
