//! Host side of one M1 session: handshake, video pump, control handling,
//! metrics. Sessions are served one at a time (single client in M1).

use crate::StreamArgs;
use crate::audio;
use crate::status;
use crate::tether;
use anyhow::{Context, Result, anyhow, bail};
use bridge_encoder::{AuSink, EncodedAu, VideoSource, monotonic_us};
use bridge_protocol::control::control_message::Msg;
use bridge_protocol::control::{
    AudioVolume, ClientCapabilities, ClientStats, Codec, Hello, Pong, Role, SessionStop,
    TouchEvent, VideoConfig,
};
use bridge_protocol::{Channel, Frame, flags};
use bridge_transport::tcp::{Listener, TcpReader, TcpWriter};
use bridge_transport::{Offer, TransportError, VideoQueue};
use std::io::Write;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
use tracing::{info, warn};

/// Q3 depth (docs/VIDEO_PIPELINE.md).
const VIDEO_QUEUE_DEPTH: usize = 3;
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
const CLIENT_SILENCE: Duration = Duration::from_secs(3);
/// Every source sends frames continuously (the PipeWire capture re-sends the
/// last frame every 100 ms on a still screen), so this long without one
/// means capture or encoding has stalled.
const VIDEO_STALL: Duration = Duration::from_secs(2);
/// Pipeline restarts in a row, with no frame in between, before giving up.
const MAX_PIPELINE_RESTARTS: u32 = 2;

/// Video stopped and restarting the pipeline didn't bring it back. Returned
/// by [`serve`]; the caller may reopen the screen share and serve again.
#[derive(Debug)]
pub struct CaptureLost;

impl std::fmt::Display for CaptureLost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("screen capture stopped and restarting it did not help")
    }
}

impl std::error::Error for CaptureLost {}

/// Where the tablet's touches go. `None` lifts every finger still down.
pub type TouchSink = Arc<dyn Fn(Option<TouchEvent>) + Send + Sync>;

/// Chooses the stream size for a client's screen (width, height), e.g. by
/// switching the virtual display to its best matching mode. `None` keeps
/// the current size.
pub type Fit = dyn Fn(u32, u32) -> Option<(u32, u32)> + Send + Sync;

pub async fn serve(
    args: StreamArgs,
    mut source: Box<dyn VideoSource>,
    fit: Option<&Fit>,
    touch: Option<TouchSink>,
) -> Result<()> {
    let deadline = args
        .duration_secs
        .map(|s| Instant::now() + Duration::from_secs(s));
    let _status = status::Guard;
    loop {
        status::write_state("waiting");
        // Where to listen: an explicit --listen, or the USB-tethering link
        // (waits until the tablet is plugged in with tethering on).
        let (addr, link) = match args.listen {
            Some(a) => {
                let link = tether::ipv4_links()
                    .into_iter()
                    .find(|l| std::net::IpAddr::V4(l.addr) == a.ip());
                (a, link)
            }
            None => {
                let link = tokio::select! {
                    l = tether::wait_for_tether() => l,
                    _ = tokio::signal::ctrl_c() => { info!("interrupted"); return Ok(()); }
                    _ = sleep_until_opt(deadline) => { info!("duration reached"); return Ok(()); }
                };
                if tether::keep_internet_off(&link) {
                    // NetworkManager re-applies the link; look at it again.
                    tokio::time::sleep(Duration::from_secs(1)).await;
                    continue;
                }
                (SocketAddr::new(link.addr.into(), args.port), Some(link))
            }
        };
        let listener = match Listener::bind(addr, args.allow_any_interface).await {
            Ok(l) => l,
            Err(bridge_transport::TransportError::Io(e))
                if e.kind() == std::io::ErrorKind::AddrInUse =>
            {
                bail!(
                    "port {} is already in use on {} — another setu is probably running \
                     (stop it, or run `setu stop`)",
                    addr.port(),
                    addr.ip()
                );
            }
            Err(e) if args.listen.is_none() => {
                // The link went away between detection and bind; start over.
                warn!("could not listen on {addr}: {e}");
                tokio::time::sleep(Duration::from_secs(1)).await;
                continue;
            }
            Err(e) => return Err(e.into()),
        };
        match &link {
            Some(l) => info!(
                "ready on {} via {} — open Setu on the tablet; it connects automatically",
                listener.local_addr()?,
                l.iface
            ),
            None => info!(
                "listening on {} — enter this address in the app",
                listener.local_addr()?
            ),
        }
        let _beacon = link
            .clone()
            .map(|l| AbortOnDrop(tokio::spawn(tether::beacon(l, addr.port()))));

        // Serve clients until the link changes (unplug, new DHCP address).
        let mut check = tokio::time::interval(Duration::from_secs(2));
        let peer = link.as_ref().and_then(tether::peer_of);
        if let Some(p) = peer {
            info!("tablet at {p}; connecting to it as soon as the Setu app is open");
        }
        loop {
            let dial = async {
                match peer {
                    Some(p) => dial_tablet(SocketAddr::new(p.into(), addr.port())).await,
                    None => std::future::pending().await,
                }
            };
            let accepted = tokio::select! {
                r = listener.accept() => r?,
                t = dial => t,
                _ = check.tick(), if args.listen.is_none() => {
                    if link.as_ref().is_some_and(|l| !tether::still_up(l)) {
                        info!("tablet link went away");
                        break;
                    }
                    continue;
                }
                _ = tokio::signal::ctrl_c() => { info!("interrupted"); return Ok(()); }
                _ = sleep_until_opt(deadline) => { info!("duration reached"); return Ok(()); }
            };
            let (reader, writer, tinfo) = accepted;
            tracing::debug!(peer = %tinfo.peer, "connection");
            let session = run_session(
                &args,
                source.as_mut(),
                fit,
                touch.clone(),
                reader,
                writer,
                deadline,
            )
            .await;
            // However it ended, no finger may stay down.
            if let Some(t) = &touch {
                t(None);
            }
            match session {
                Ok(End::Interrupted) => return Ok(()),
                Ok(End::Deadline) => {
                    info!("duration reached");
                    return Ok(());
                }
                Ok(End::ClientLeft(why)) => info!("session ended: {why}"),
                Ok(End::CaptureLost) => return Err(CaptureLost.into()),
                Err(e) => warn!("session failed: {e:#}"),
            }
            if link.as_ref().is_some_and(|l| !tether::still_up(l)) {
                info!("tablet link went away");
                break;
            }
            info!("waiting for the tablet to reconnect");
            status::write_state("waiting");
        }
    }
}

/// Keep trying the tablet's listener (the app opens it once it hears our
/// beacon). Refused connections are cheap and expected while the app is
/// closed.
async fn dial_tablet(
    to: SocketAddr,
) -> (
    bridge_transport::tcp::TcpReader,
    bridge_transport::tcp::TcpWriter,
    bridge_transport::TransportInfo,
) {
    loop {
        if let Ok(Ok(t)) =
            tokio::time::timeout(Duration::from_secs(2), bridge_transport::tcp::connect(to)).await
        {
            return t;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

async fn sleep_until_opt(deadline: Option<Instant>) {
    match deadline {
        Some(d) => tokio::time::sleep_until(d.into()).await,
        None => std::future::pending().await,
    }
}

struct AbortOnDrop(tokio::task::JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

enum End {
    ClientLeft(String),
    /// Video stalled and pipeline restarts didn't help.
    CaptureLost,
    Interrupted,
    Deadline,
}

async fn run_session(
    args: &StreamArgs,
    source: &mut dyn VideoSource,
    fit: Option<&Fit>,
    touch: Option<TouchSink>,
    mut reader: TcpReader,
    mut writer: TcpWriter,
    deadline: Option<Instant>,
) -> Result<End> {
    // ---- handshake -------------------------------------------------------
    let (hello, caps) = tokio::time::timeout(HANDSHAKE_TIMEOUT, read_handshake(&mut reader))
        .await
        .map_err(|_| anyhow!("handshake timed out"))??;
    info!("{} connected", hello.device_id);
    status::write_state("streaming");
    tracing::debug!(software = %hello.software, "client hello");
    log_caps(&caps);

    if let Some(fit) = fit
        && caps.display_width > 0
        && caps.display_height > 0
        && let Some((w, h)) = fit(caps.display_width, caps.display_height)
        && (w, h) != (source.info().width, source.info().height)
        && source.set_size(w, h)
    {
        info!("streaming at {w}x{h} to match the tablet's screen");
    }
    let si = source.info();
    check_against_caps(&si, &caps);
    let ctrl_seq = Arc::new(AtomicU32::new(0));
    let ctrl = |msg: Msg| {
        Frame::control(
            ctrl_seq.fetch_add(1, Ordering::Relaxed),
            monotonic_us(),
            msg,
        )
    };
    writer
        .write_frame(&ctrl(Msg::Hello(Hello {
            proto_version: 1,
            role: Role::Host as i32,
            device_id: hostname(),
            software: format!("setu/{}", env!("CARGO_PKG_VERSION")),
        })))
        .await?;
    let volume = (args.audio && caps.audio).then(|| Arc::new(audio::VolumeSync::new()));
    writer
        .write_frame(&ctrl(Msg::VideoConfig(VideoConfig {
            codec: Codec::H264 as i32,
            width: si.width,
            height: si.height,
            fps: si.fps,
            bitrate_kbps: si.bitrate_kbps,
            encoder: si.encoder.clone(),
            touch: touch.is_some(),
            audio_volume: volume.is_some(),
        })))
        .await?;
    tracing::debug!(?si, "video config sent");

    // ---- video pump ------------------------------------------------------
    let queue = Arc::new(VideoQueue::new(VIDEO_QUEUE_DEPTH));
    let metrics = Arc::new(Metrics::default());
    let key = source.keyframe_handle();
    // Kept so the watchdog can restart the source with the same sink.
    let sink: AuSink = {
        let (queue, metrics, key) = (queue.clone(), metrics.clone(), key.clone());
        let video_seq = AtomicU32::new(0);
        Arc::new(move |mut au: EncodedAu| {
            metrics.on_au(&au);
            // Declare "no reordering" so decoders output immediately
            // (Exynos held ~4 frames without it; see bridge_encoder::sps).
            if au.keyframe
                && let Some(patched) = bridge_encoder::sps::ensure_no_reorder(&au.data)
            {
                au.data = patched;
            }
            let fl = if au.keyframe {
                flags::KEYFRAME | flags::CONFIG
            } else {
                0
            };
            let len = au.data.len();
            let f = Frame::new(
                Channel::Video,
                fl,
                video_seq.fetch_add(1, Ordering::Relaxed),
                au.capture_ts_us,
                au.data,
            );
            match queue.offer(f, au.keyframe) {
                Offer::Queued => metrics
                    .bytes_queued
                    .fetch_add(len as u64, Ordering::Relaxed),
                Offer::DroppedNeedKeyframe => {
                    metrics.keyframes_forced.fetch_add(1, Ordering::Relaxed);
                    key();
                    0
                }
                Offer::DroppedWaitingForKey | Offer::Closed => 0,
            };
        })
    };
    if let Err(e) = source.start(sink.clone()) {
        // Trying again on the same screen share would fail the same way.
        warn!("could not start capture: {e}");
        return Ok(End::CaptureLost);
    }

    // Sound, if asked for and the app can play it. Without it the channel
    // is closed from the start, which switches the writer's branch off.
    let (mut audio_rx, audio_feed) = if args.audio && caps.audio {
        let (rx, feed) = audio::start();
        (rx, Some(feed))
    } else {
        if args.audio {
            warn!("the app on the tablet is too old to play sound; update it");
        }
        (mpsc::channel(1).1, None)
    };

    let (ctrl_tx, mut ctrl_rx) = mpsc::channel::<Frame>(32);
    let writer_task = {
        let queue = queue.clone();
        let metrics = metrics.clone();
        tokio::spawn(async move {
            let mut audio_seq = 0u32;
            loop {
                tokio::select! {
                    biased;
                    c = ctrl_rx.recv() => match c {
                        Some(f) => writer.write_frame(&f).await?,
                        None => break,
                    },
                    // Small and steady, so it goes before video.
                    Some(pcm) = audio_rx.recv() => {
                        let f = Frame::new(Channel::Audio, 0, audio_seq, monotonic_us(), pcm);
                        audio_seq = audio_seq.wrapping_add(1);
                        writer.write_frame(&f).await?;
                    }
                    v = queue.next() => match v {
                        Some(f) => {
                            writer.write_frame(&f).await?;
                            metrics.frames_sent.fetch_add(1, Ordering::Relaxed);
                            metrics.bytes_sent.fetch_add(f.payload.len() as u64, Ordering::Relaxed);
                        }
                        None => break,
                    },
                }
            }
            let _ = writer.shutdown().await;
            Ok::<_, TransportError>(())
        })
    };

    let client_stats: Arc<Mutex<Option<ClientStats>>> = Arc::default();
    let reader_task = {
        let ctrl_tx = ctrl_tx.clone();
        let key = key.clone();
        let client_stats = client_stats.clone();
        let ctrl_seq = ctrl_seq.clone();
        let volume = volume.clone();
        tokio::spawn(async move {
            loop {
                // The client pings every 250 ms; silence means the cable was
                // pulled or the app was killed without closing the socket.
                let f = tokio::time::timeout(CLIENT_SILENCE, reader.read_frame())
                    .await
                    .map_err(|_| anyhow!("the tablet stopped responding"))??;
                if f.header.channel == Channel::Input {
                    if let Some(t) = &touch {
                        match f.decode_touch() {
                            Ok(ev) => t(Some(ev)),
                            Err(e) => tracing::debug!("bad touch event: {e}"),
                        }
                    }
                    continue;
                }
                if f.header.channel != Channel::Control {
                    continue; // telemetry from the client is not used
                }
                match f.decode_control()? {
                    Msg::Ping(p) => {
                        let pong = Frame::control(
                            ctrl_seq.fetch_add(1, Ordering::Relaxed),
                            monotonic_us(),
                            Msg::Pong(Pong {
                                t0_us: p.t0_us,
                                t1_us: monotonic_us(),
                            }),
                        );
                        // Drop the pong rather than block if the writer is backed up.
                        let _ = ctrl_tx.try_send(pong);
                    }
                    Msg::KeyframeRequest(_) => key(),
                    Msg::ClientStats(s) => *client_stats.lock().unwrap() = Some(s),
                    Msg::AudioVolume(v) => {
                        if let Some(sync) = &volume {
                            sync.tablet_reports(v.percent);
                        }
                    }
                    Msg::SessionStop(s) => return Ok::<_, anyhow::Error>(s.reason),
                    other => tracing::debug!(?other, "ignoring control message"),
                }
            }
        })
    };

    // ---- supervise -------------------------------------------------------
    let mut metrics_file = match &args.metrics {
        Some(p) => Some(
            std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(p)
                .with_context(|| format!("open {}", p.display()))?,
        ),
        None => None,
    };
    // Often enough that a slider being dragged is heard to move.
    let mut volume_tick = tokio::time::interval(Duration::from_millis(100));
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    let mut reports: u64 = 0;
    tick.tick().await;
    let mut reader_task = reader_task;
    let mut writer_task = writer_task;
    // Stall watchdog: (frame count, when it last changed, restarts since).
    let mut last_aus = metrics.aus_in.load(Ordering::Relaxed);
    let mut last_frame_at = Instant::now();
    let mut restarts: u32 = 0;
    let end = loop {
        tokio::select! {
            r = &mut reader_task => break match r {
                Ok(Ok(reason)) => End::ClientLeft(format!("client stopped: {reason}")),
                Ok(Err(e)) => End::ClientLeft(format!("{e:#}")),
                Err(e) => End::ClientLeft(format!("reader panicked: {e}")),
            },
            r = &mut writer_task => break match r {
                Ok(Ok(())) => End::ClientLeft("writer finished".into()),
                Ok(Err(e)) => End::ClientLeft(format!("send failed: {e}")),
                Err(e) => End::ClientLeft(format!("writer panicked: {e}")),
            },
            _ = tokio::signal::ctrl_c() => break End::Interrupted,
            _ = volume_tick.tick(), if volume.is_some() => {
                if let Some(percent) = volume.as_ref().and_then(|v| v.changed()) {
                    let _ = ctrl_tx.try_send(ctrl(Msg::AudioVolume(AudioVolume {
                        percent: percent.into(),
                    })));
                }
            }
            _ = tick.tick() => {
                let line = metrics.report(&queue, client_stats.lock().unwrap().as_ref(), &source_info_json(&si));
                status::write_streaming(&hello.device_id, &line);
                // Every second in debug logs; a summary every 10 s otherwise
                // (--metrics has the full per-second data).
                reports += 1;
                if reports.is_multiple_of(10) {
                    info!(target: "setu::metrics", "{}", summary(&line));
                } else {
                    tracing::debug!(target: "setu::metrics", "{}", summary(&line));
                }
                if let Some(f) = metrics_file.as_mut() {
                    writeln!(f, "{line}")?;
                }
                if deadline.is_some_and(|d| Instant::now() >= d) {
                    break End::Deadline;
                }
                let aus = metrics.aus_in.load(Ordering::Relaxed);
                if aus != last_aus {
                    if restarts > 0 {
                        info!("video is flowing again");
                    }
                    (last_aus, last_frame_at, restarts) = (aus, Instant::now(), 0);
                } else if last_frame_at.elapsed() >= VIDEO_STALL {
                    if restarts >= MAX_PIPELINE_RESTARTS {
                        warn!("still no video after {restarts} capture restarts");
                        break End::CaptureLost;
                    }
                    restarts += 1;
                    warn!(
                        "no video for {:.0} s; restarting capture ({restarts}/{MAX_PIPELINE_RESTARTS})",
                        last_frame_at.elapsed().as_secs_f64()
                    );
                    source.stop();
                    if let Err(e) = source.start(sink.clone()) {
                        warn!("could not restart capture: {e}");
                        break End::CaptureLost;
                    }
                    key();
                    last_frame_at = Instant::now();
                }
            }
        }
    };

    // ---- teardown --------------------------------------------------------
    source.stop();
    drop(audio_feed);
    if !matches!(end, End::ClientLeft(_)) {
        let reason = match end {
            End::CaptureLost => "screen capture stopped",
            _ => "host stopping",
        };
        let _ = ctrl_tx.try_send(ctrl(Msg::SessionStop(SessionStop {
            reason: reason.into(),
        })));
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    queue.close();
    drop(ctrl_tx);
    reader_task.abort();
    let _ = tokio::time::timeout(Duration::from_secs(1), writer_task).await;
    Ok(end)
}

async fn read_handshake(r: &mut TcpReader) -> Result<(Hello, ClientCapabilities)> {
    let mut hello = None;
    loop {
        let f = r.read_frame().await?;
        if f.header.channel != Channel::Control {
            bail!(
                "expected control frames during handshake, got {:?}",
                f.header.channel
            );
        }
        match f.decode_control()? {
            Msg::Hello(h) => {
                if h.proto_version != 1 {
                    bail!(
                        "client speaks protocol v{}, host speaks v1",
                        h.proto_version
                    );
                }
                if h.role != Role::Client as i32 {
                    bail!("peer did not identify as a client");
                }
                hello = Some(h);
            }
            Msg::ClientCapabilities(c) => {
                return Ok((
                    hello.ok_or_else(|| anyhow!("capabilities before hello"))?,
                    c,
                ));
            }
            other => bail!("unexpected message during handshake: {other:?}"),
        }
    }
}

fn log_caps(c: &ClientCapabilities) {
    tracing::debug!(
        "client display {}x{} @ {:.2} Hz, {} dpi",
        c.display_width,
        c.display_height,
        c.display_refresh_millihz as f64 / 1000.0,
        c.density_dpi
    );
    for d in &c.decoders {
        tracing::debug!(
            "  decoder {} hw={} low_latency={} max={}x{}",
            d.name,
            d.hardware,
            d.low_latency,
            d.max_width,
            d.max_height
        );
    }
}

fn check_against_caps(si: &bridge_encoder::SourceInfo, c: &ClientCapabilities) {
    if c.decoders.is_empty() {
        warn!("client reported no H.264 decoders");
        return;
    }
    let fits = c
        .decoders
        .iter()
        .any(|d| si.width <= d.max_width && si.height <= d.max_height);
    if !fits {
        warn!(
            "stream {}x{} exceeds every client decoder's maximum size",
            si.width, si.height
        );
    }
    if !c.decoders.iter().any(|d| d.hardware) {
        warn!("client has no hardware H.264 decoder; expect high decode latency");
    }
}

fn source_info_json(si: &bridge_encoder::SourceInfo) -> serde_json::Value {
    serde_json::json!({ "encoder": si.encoder, "w": si.width, "h": si.height, "fps": si.fps })
}

fn hostname() -> String {
    std::fs::read_to_string("/proc/sys/kernel/hostname")
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|_| "linux-host".into())
}

fn summary(v: &serde_json::Value) -> String {
    let c = &v["client"];
    format!(
        "in {:.0} fps | sent {:.0} fps {:.1} Mb/s | q depth {}/{} dropped {} forced-IDR {} | enc p50 {} | client rx {} fps dec {} fps dec p50 {} ms capture→rx p50 {} ms dropped {}",
        v["source_fps"].as_f64().unwrap_or(0.0),
        v["sent_fps"].as_f64().unwrap_or(0.0),
        v["sent_mbps"].as_f64().unwrap_or(0.0),
        v["queue"]["depth"],
        v["queue"]["max_depth_seen"],
        v["queue"]["dropped"],
        v["keyframes_forced"],
        v["encode_ms_p50"]
            .as_f64()
            .map(|x| format!("{x:.1} ms"))
            .unwrap_or_else(|| "n/a".into()),
        fmt1(&c["receive_fps"]),
        fmt1(&c["decode_fps"]),
        fmt1(&c["decode_ms_p50"]),
        fmt1(&c["capture_to_rx_ms_p50"]),
        c["dropped"],
    )
}

fn fmt1(v: &serde_json::Value) -> String {
    v.as_f64()
        .map(|x| format!("{x:.1}"))
        .unwrap_or_else(|| "-".into())
}

#[derive(Default)]
struct Metrics {
    aus_in: AtomicU64,
    frames_sent: AtomicU64,
    bytes_sent: AtomicU64,
    bytes_queued: AtomicU64,
    keyframes_forced: AtomicU64,
    encode_us: Mutex<Vec<u64>>,
    last: Mutex<Option<(Instant, u64, u64, u64)>>, // (t, aus_in, frames_sent, bytes_sent)
}

impl Metrics {
    fn on_au(&self, au: &EncodedAu) {
        self.aus_in.fetch_add(1, Ordering::Relaxed);
        if let Some(us) = au.encode_latency_us {
            let mut v = self.encode_us.lock().unwrap();
            if v.len() < 4096 {
                v.push(us);
            }
        }
    }

    fn report(
        &self,
        q: &VideoQueue,
        client: Option<&ClientStats>,
        source: &serde_json::Value,
    ) -> serde_json::Value {
        let now = Instant::now();
        let (a, f, b) = (
            self.aus_in.load(Ordering::Relaxed),
            self.frames_sent.load(Ordering::Relaxed),
            self.bytes_sent.load(Ordering::Relaxed),
        );
        let mut last = self.last.lock().unwrap();
        let (t0, a0, f0, b0) = last.unwrap_or((now - Duration::from_secs(1), 0, 0, 0));
        *last = Some((now, a, f, b));
        let dt = (now - t0).as_secs_f64().max(1e-3);
        let mut enc = std::mem::take(&mut *self.encode_us.lock().unwrap());
        enc.sort_unstable();
        let pct = |p: f64| {
            enc.get(((enc.len().saturating_sub(1)) as f64 * p) as usize)
                .map(|&u| u as f64 / 1000.0)
        };
        let qs = q.stats();
        serde_json::json!({
            "ts_us": monotonic_us(),
            "source": source,
            "source_fps": (a - a0) as f64 / dt,
            "sent_fps": (f - f0) as f64 / dt,
            "sent_mbps": (b - b0) as f64 * 8.0 / dt / 1e6,
            "encode_ms_p50": pct(0.5),
            "encode_ms_p95": pct(0.95),
            "keyframes_forced": self.keyframes_forced.load(Ordering::Relaxed),
            "queue": { "depth": qs.depth, "max_depth_seen": qs.max_depth_seen, "dropped": qs.dropped,
                       "flushed_for_keyframe": qs.flushed_for_keyframe },
            "client": client.map(|c| serde_json::json!({
                "receive_fps": c.receive_fps, "decode_fps": c.decode_fps, "dropped": c.frames_dropped,
                "decode_ms_p50": c.decode_latency_ms_p50, "decode_ms_p95": c.decode_latency_ms_p95,
                "capture_to_rx_ms_p50": c.transport_latency_ms_p50, "bytes_received": c.bytes_received,
            })),
        })
    }
}
