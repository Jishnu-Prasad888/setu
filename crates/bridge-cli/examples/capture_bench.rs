//! Dev tool: how many frames per second does each capture pipeline get?
//!
//!   XDG_STATE_HOME=/tmp/x cargo run --release --features gstreamer --example capture_bench [secs]
//!
//! Opens a ScreenCast session (picker on the first run, then the remembered
//! choice), and for each variant runs `gst-launch-1.0` on it with the
//! portal's PipeWire fd as fd 3, reporting the average fps at the end of the
//! chain. Put something that redraws at 60 fps on the captured screen
//! (capture is damage-driven). Set XDG_STATE_HOME to keep setu's own saved
//! choice untouched.

use std::os::fd::RawFd;
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};

const ENC: &str = "vah264lpenc b-frames=0 key-int-max=60 rate-control=vbr bitrate=20000 target-usage=7 \
                   ! h264parse ! video/x-h264,stream-format=byte-stream,alignment=au";
const SINK: &str = "fpsdisplaysink video-sink=fakesink text-overlay=false sync=false signal-fps-measurements=false";

fn variants() -> Vec<(&'static str, String)> {
    let src = "pipewiresrc fd=3 path={node} always-copy=false keepalive-time=100 do-timestamp=true";
    vec![
        ("raw, system memory", format!("{src} ! {SINK}")),
        (
            "setu today: shm → videorate → videoscale → videoconvert → VA",
            format!(
                "{src} ! videorate drop-only=true max-rate=60 ! videoscale \
                 ! queue leaky=downstream max-size-buffers=1 max-size-bytes=0 max-size-time=0 \
                 ! videoconvert ! video/x-raw,format=NV12 ! {ENC} ! {SINK}"
            ),
        ),
        (
            "raw, DMA-BUF",
            format!("{src} ! video/x-raw(memory:DMABuf),format=DMA_DRM ! {SINK}"),
        ),
        (
            "DMA-BUF → vapostproc → VA (zero copy)",
            format!(
                "{src} ! video/x-raw(memory:DMABuf),format=DMA_DRM \
                 ! queue leaky=downstream max-size-buffers=1 max-size-bytes=0 max-size-time=0 \
                 ! vapostproc ! video/x-raw(memory:VAMemory),format=NV12 ! {ENC} ! {SINK}"
            ),
        ),
    ]
}

fn run(fd: RawFd, node: u32, pipeline: &str, secs: u64) -> (Option<f64>, String) {
    let desc = pipeline.replace("{node}", &node.to_string());
    let mut cmd = Command::new("timeout");
    cmd.args(["-s", "INT", &secs.to_string(), "gst-launch-1.0", "-v", "-e"])
        .args(desc.split_whitespace())
        .stdin(Stdio::null())
        .stderr(Stdio::piped())
        .stdout(Stdio::piped());
    // SAFETY: dup2 is async-signal-safe; fd 3 in the child is the portal fd.
    unsafe {
        cmd.pre_exec(move || {
            if libc::dup2(fd, 3) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let out = cmd.output().expect("gst-launch-1.0");
    let text =
        String::from_utf8_lossy(&out.stdout).to_string() + &String::from_utf8_lossy(&out.stderr);
    let avg = text
        .lines()
        .filter_map(|l| l.split("average: ").nth(1))
        .filter_map(|v| v.trim().trim_end_matches('"').parse::<f64>().ok())
        .next_back();
    let caps = text
        .lines()
        .find(|l| l.contains("pipewiresrc0.GstPad:src: caps"))
        .map(|l| l.split("caps = ").nth(1).unwrap_or(l).to_string())
        .unwrap_or_else(|| {
            text.lines()
                .filter(|l| l.contains("ERROR") || l.contains("WARNING"))
                .take(2)
                .collect::<Vec<_>>()
                .join(" / ")
        });
    (avg, caps)
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let secs: u64 = std::env::args()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(10);
    // BENCH_VARIANTS=0,1 runs only those variants.
    let only: Option<Vec<usize>> = std::env::var("BENCH_VARIANTS")
        .ok()
        .map(|v| v.split(',').filter_map(|x| x.trim().parse().ok()).collect());
    for (i, (name, pipeline)) in variants().into_iter().enumerate() {
        if only.as_ref().is_some_and(|o| !o.contains(&i)) {
            continue;
        }
        // The saved choice if there is one, else the picker.
        let cap = bridge_capture::portal::open_monitor(true, false).await?;
        if i == 0 {
            println!("captured screen: {:?} at {:?}", cap.size, cap.position);
        }
        let (fd, node) = (cap.fd(), cap.node_id);
        // The stream's node can take a moment to appear ("target not found").
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        let (avg, caps) =
            tokio::task::spawn_blocking(move || run(fd, node, &pipeline, secs)).await?;
        match avg {
            Some(f) => println!("{f:6.1} fps  {name}\n           {caps}"),
            None => println!("  failed    {name}\n           {caps}"),
        }
        cap.close().await;
    }
    Ok(())
}
