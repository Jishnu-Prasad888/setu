//! `setu start`: the guided "tablet as a second screen" flow.
//!
//!  1. Create the tablet display (vkms) and place it next to the laptop
//!     screen at the stream size.
//!  2. Ask the user to pick it in the screen-share dialog (checked: picking
//!     another screen asks again).
//!  3. Tell the user what to do on the tablet, then stream until Ctrl+C or
//!     `setu stop`.
//!  4. Remove the tablet display and restore the laptop screen to 0,0.

use crate::cosmic::Output;
use crate::vout::{self, Side};
use crate::{StreamArgs, host};
use anyhow::{Result, bail};
use bridge_capture::CaptureError;
use bridge_capture::portal::{self, PortalCapture};
use std::time::Duration;
use tokio::signal::unix::{SignalKind, signal};

#[derive(clap::Args, Debug)]
pub struct StartArgs {
    /// Which side of the laptop screen the tablet sits on.
    #[arg(long, value_enum, default_value = "right")]
    side: Side,
    #[command(flatten)]
    stream: StreamArgs,
}

enum Ended {
    /// Ctrl+C or normal end: this process cleans up.
    Here,
    /// `setu stop` sent SIGTERM; it removes the display in its own terminal.
    ByStop,
}

pub async fn run(mut a: StartArgs) -> Result<()> {
    a.stream.size.get_or_insert((1920, 1200));
    a.stream.source = Some(crate::SourceKind::Portal);
    let _ = std::fs::write(crate::pid_file(), std::process::id().to_string());

    let mut term = signal(SignalKind::terminate())?;
    let outcome = tokio::select! {
        r = session(&a) => r.map(|()| Ended::Here),
        _ = tokio::signal::ctrl_c() => Ok(Ended::Here),
        _ = term.recv() => Ok(Ended::ByStop),
    };
    let _ = std::fs::remove_file(crate::pid_file());

    if matches!(outcome, Ok(Ended::ByStop)) {
        return Ok(());
    }
    if vout::device_exists() {
        println!("\nRemoving the tablet screen…");
        tokio::task::spawn_blocking(vout::tear_down).await??;
        println!("Done: your laptop screen is back to normal.");
    }
    outcome.map(|_| ())
}

async fn session(a: &StartArgs) -> Result<()> {
    let (w, h) = a.stream.size();
    let side = a.side;
    println!("Setu: adding the tablet as a second screen ({w}x{h}, {side:?} of this one).");
    if !vout::device_exists() {
        println!("  You may be asked for your password: creating a screen needs admin rights.");
    }
    let virt = tokio::task::spawn_blocking(move || vout::bring_up(w, h, side)).await??;
    println!("  ✓ {} is ready.", virt.name);

    tokio::time::sleep(Duration::from_secs(2)).await;
    let cap = pick_screen(&virt).await?;
    println!("  ✓ Sharing {}.", virt.name);

    let source = Box::new(bridge_encoder::gst::GstSource::new(
        bridge_encoder::gst::Capture::PipeWire {
            fd: cap.fd(),
            node: cap.node_id,
        },
        w,
        h,
        a.stream.fps,
        a.stream.bitrate_kbps,
        &a.stream.encoder,
    )?);

    println!();
    println!("Now on the tablet:");
    println!("  1. Connect it to this computer with the USB cable.");
    println!("  2. Turn on USB tethering (Settings → Connections → Mobile Hotspot and Tethering).");
    println!("  3. Open the Setu app. It connects by itself.");
    println!();
    println!(
        "Move the mouse off the {} edge of this screen to reach the tablet.",
        match side {
            Side::Right => "right",
            Side::Left => "left",
        }
    );
    println!("Press Ctrl+C here (or run `setu stop`) to finish and remove the tablet screen.\n");

    let r = host::serve(a.stream.clone(), source).await;
    cap.close().await;
    r
}

/// Ask for the tablet screen in the portal dialog; re-ask on cancel or a
/// different screen. The first try reuses the remembered choice.
async fn pick_screen(virt: &Output) -> Result<PortalCapture> {
    for attempt in 0..4 {
        let reuse = attempt == 0;
        if reuse {
            println!(
                "  If a screen-share window opens, select \"{}\" and click Share.",
                virt.name
            );
        } else {
            println!(
                "  → In the screen-share window, select \"{}\" and click Share.",
                virt.name
            );
        }
        match portal::open_monitor(reuse).await {
            Ok(cap) if is_screen(&cap, virt) => return Ok(cap),
            Ok(cap) => {
                println!(
                    "  ✗ That is a different screen; Setu needs \"{}\".",
                    virt.name
                );
                cap.close().await;
            }
            Err(CaptureError::Cancelled) => println!("  ✗ No screen was selected."),
            Err(e) => return Err(e.into()),
        }
    }
    bail!("no screen selected; run `setu start` again when ready")
}

fn is_screen(cap: &PortalCapture, virt: &Output) -> bool {
    match (cap.position, virt.logical_size(), cap.size) {
        (Some(p), _, _) => p == (virt.x, virt.y),
        (None, Some(vs), Some(cs)) => vs == cs,
        _ => true, // portal reported nothing to check against
    }
}
