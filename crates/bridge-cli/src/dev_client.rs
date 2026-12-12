//! `setu dev-client`: a headless stand-in for the Android app.
//!
//! Speaks the client side of the M1 protocol (Hello, ClientCapabilities,
//! Ping, KeyframeRequest), checks the stream's invariants, and reports
//! receive rate and capture→receive latency. Does not decode video.
//! For development and CI only.

use anyhow::{Result, bail, ensure};
use bridge_encoder::{annexb, monotonic_us};
use bridge_protocol::control::control_message::Msg;
use bridge_protocol::control::{
    AudioVolume, ClientCapabilities, Codec, DecoderInfo, Hello, KeyframeRequest, Ping, Role,
};
use bridge_protocol::{Channel, Frame};
use std::net::SocketAddr;
use std::time::{Duration, Instant};
use tracing::info;

pub async fn run(addr: SocketAddr, seconds: u64) -> Result<()> {
    let (mut r, mut w, _) = bridge_transport::tcp::connect(addr).await?;
    let mut seq = 0u32;
    let mut ctrl = |m: Msg| {
        seq += 1;
        Frame::control(seq, monotonic_us(), m)
    };
    w.write_frame(&ctrl(Msg::Hello(Hello {
        proto_version: 1,
        role: Role::Client as i32,
        device_id: "dev-client".into(),
        software: "setu-dev-client".into(),
    })))
    .await?;
    w.write_frame(&ctrl(Msg::ClientCapabilities(ClientCapabilities {
        decoders: vec![DecoderInfo {
            codec: Codec::H264 as i32,
            name: "none (dev-client does not decode)".into(),
            hardware: true,
            low_latency: true,
            max_width: 4096,
            max_height: 2160,
            profiles: vec![],
        }],
        display_width: 1920,
        display_height: 1080,
        display_refresh_millihz: 60_000,
        density_dpi: 160,
        audio: true,
    })))
    .await?;

    let start = Instant::now();
    let end = start + Duration::from_secs(seconds);
    let mut next_ping = start;
    let mut sent_key_req = false;
    let (mut frames, mut keyframes, mut bytes) = (0u64, 0u64, 0u64);
    let mut last_seq: Option<u32> = None;
    let mut gaps = 0u64;
    let (mut sound_bytes, mut peak) = (0u64, 0u16);
    let mut best_rtt = u64::MAX;
    let mut offset: i64 = 0; // host - client
    let mut lat_ms: Vec<f64> = vec![];
    let mut got_config = false;

    while Instant::now() < end {
        if Instant::now() >= next_ping {
            w.write_frame(&ctrl(Msg::Ping(Ping {
                t0_us: monotonic_us(),
            })))
            .await?;
            next_ping += Duration::from_millis(250);
        }
        let f = match tokio::time::timeout(Duration::from_millis(250), r.read_frame()).await {
            Ok(f) => f?,
            Err(_) => continue,
        };
        match f.header.channel {
            Channel::Control => match f.decode_control()? {
                Msg::VideoConfig(c) => {
                    info!(?c, "video config");
                    got_config = true;
                    // Stand in for a tablet whose volume is at 40%.
                    if c.audio_volume {
                        w.write_frame(&ctrl(Msg::AudioVolume(AudioVolume { percent: 40 })))
                            .await?;
                    }
                }
                Msg::AudioVolume(v) => println!("told to set volume {}", v.percent),
                Msg::Hello(h) => info!(software = %h.software, "host hello"),
                Msg::Pong(p) => {
                    let t2 = monotonic_us();
                    let rtt = t2.saturating_sub(p.t0_us);
                    if rtt < best_rtt {
                        best_rtt = rtt;
                        offset = p.t1_us as i64 - ((p.t0_us + t2) / 2) as i64;
                    }
                }
                Msg::SessionStop(s) => {
                    info!("host stopped: {}", s.reason);
                    break;
                }
                other => info!(?other, "control"),
            },
            Channel::Video => {
                ensure!(got_config, "video before VideoConfig");
                let key = f.header.flags & bridge_protocol::flags::KEYFRAME != 0;
                if frames == 0 {
                    ensure!(key, "first video frame is not a keyframe");
                }
                ensure!(
                    key == annexb::is_keyframe(&f.payload),
                    "KEYFRAME flag disagrees with the bitstream"
                );
                if let Some(s) = last_seq
                    && f.header.seq != s.wrapping_add(1)
                {
                    gaps += 1;
                }
                last_seq = Some(f.header.seq);
                frames += 1;
                keyframes += key as u64;
                bytes += f.payload.len() as u64;
                if best_rtt != u64::MAX {
                    let host_now = monotonic_us() as i64 + offset;
                    lat_ms.push((host_now - f.header.capture_ts_us as i64) as f64 / 1000.0);
                }
                // Exercise the keyframe-request path once, mid-GOP (not on a 1 s boundary).
                if !sent_key_req && start.elapsed() > Duration::from_millis(1500) {
                    w.write_frame(&ctrl(Msg::KeyframeRequest(KeyframeRequest {})))
                        .await?;
                    sent_key_req = true;
                }
            }
            Channel::Audio => {
                sound_bytes += f.payload.len() as u64;
                for s in f.payload.as_chunks::<2>().0 {
                    peak = peak.max(i16::from_le_bytes(*s).unsigned_abs());
                }
            }
            other => bail!("unexpected channel {other:?}"),
        }
    }
    let secs = start.elapsed().as_secs_f64();
    lat_ms.sort_by(f64::total_cmp);
    let p = |q: f64| {
        lat_ms
            .get(((lat_ms.len().saturating_sub(1)) as f64 * q) as usize)
            .copied()
            .unwrap_or(f64::NAN)
    };
    println!(
        "frames {frames} ({:.1} fps), keyframes {keyframes}, seq gaps {gaps}, {:.2} Mb/s, best RTT {:.2} ms, capture→rx p50 {:.2} ms p95 {:.2} ms max {:.2} ms",
        frames as f64 / secs,
        bytes as f64 * 8.0 / secs / 1e6,
        best_rtt as f64 / 1000.0,
        p(0.5),
        p(0.95),
        p(1.0),
    );
    if sound_bytes > 0 {
        println!(
            "sound {:.2} s, peak {peak}",
            sound_bytes as f64 / (f64::from(crate::audio::RATE) * 4.0)
        );
    }
    ensure!(frames > 0, "no video received");
    Ok(())
}
