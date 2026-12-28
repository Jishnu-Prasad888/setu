//! `setu start`: the guided "tablet as a second screen" flow.
//!
//!  1. Create the tablet display (vkms) and place it next to the laptop
//!     screen at the stream size.
//!  2. Ask the user to pick it in the screen-share dialog (checked: picking
//!     another screen asks again).
//!  3. Tell the user what to do on the tablet, then stream until Ctrl+C or
//!     `setu stop`.
//!  4. Remove the tablet display and restore the laptop screen to 0,0.

use crate::align;
use crate::cosmic::Output;
use crate::status;
use crate::vout::{self, Side};
use crate::{StreamArgs, host};
use anyhow::{Result, bail};
use bridge_capture::CaptureError;
use bridge_capture::portal::{self, PortalCapture};
use bridge_capture::touch::{Phase, Touch, TouchInjector};
use bridge_protocol::control::touch_event::Phase as WirePhase;
use std::time::{Duration, Instant};

/// Reopen the screen share at most this often in a row before giving up.
const MAX_REOPENS: u32 = 3;
/// A reopen this long after the previous one starts a new count.
const REOPEN_WINDOW: Duration = Duration::from_secs(300);
use tokio::signal::unix::{SignalKind, signal};

#[derive(clap::Args, Debug)]
pub struct StartArgs {
    /// Which side of your screens the tablet sits on [default: where `setu
    /// align` put it, else right]. Giving a side forgets what `align` set.
    #[arg(long, value_enum)]
    side: Option<Side>,
    /// Display scale of the tablet screen (1.5 = 150%).
    #[arg(long, default_value_t = 1.5)]
    scale: f64,
    /// Switch the tablet screen to the mode that best fits each device's
    /// screen as it connects, instead of a fixed --size (default 1920x1080).
    #[arg(long, conflicts_with = "size")]
    fit: bool,
    #[command(flatten)]
    stream: StreamArgs,
}

pub async fn run(mut a: StartArgs) -> Result<()> {
    status::set_mode("start");
    // 1920x1080 unless --size; with --fit, start there and switch to the
    // best match for each device's screen when it connects.
    let auto_size = a.fit;
    a.stream.size.get_or_insert((1920, 1080));
    a.stream.source = Some(crate::SourceKind::Portal);
    if let Some(pid) = crate::running_start_pids().first() {
        bail!("setu start is already running (pid {pid}). Use that one, or run `setu stop` first.");
    }
    let (w, h) = a.stream.size();
    if a.side.is_some() {
        align::forget()?;
    }
    let side = a.side.unwrap_or(Side::Right);
    let scale = a.scale;
    let _status = status::Guard;
    status::write_state("starting");
    if !(0.5..=4.0).contains(&scale) {
        bail!("--scale must be between 0.5 and 4");
    }
    if auto_size {
        println!(
            "Setu: adding the tablet as a second screen, {} your screens.",
            vout::side_in_use(side).phrase()
        );
    } else {
        println!(
            "Setu: adding the tablet as a second screen ({w}x{h} at {:.0}%), {} your screens.",
            scale * 100.0,
            vout::side_in_use(side).phrase()
        );
    }
    println!("  Creating a screen needs admin rights; you may be asked for your password once.");
    let (hold, virt) =
        tokio::task::spawn_blocking(move || vout::bring_up(w, h, scale, side)).await??;
    println!("  ✓ {} is ready.", virt.name);

    let mut term = signal(SignalKind::terminate())?;
    let outcome = tokio::select! {
        r = session(&a, &virt, auto_size) => r,
        _ = tokio::signal::ctrl_c() => Ok(()),
        _ = term.recv() => Ok(()),
    };

    println!("\nRemoving the tablet screen…");
    tokio::task::spawn_blocking(move || hold.release()).await??;
    println!("Done: your laptop screen is back to normal.");
    outcome
}

async fn session(a: &StartArgs, virt: &Output, auto_size: bool) -> Result<()> {
    let (w, h) = a.stream.size();
    let side = a.side.unwrap_or(Side::Right);
    let scale = a.scale;
    tokio::time::sleep(Duration::from_secs(2)).await;
    let want_touch = a.stream.touch();
    let mut cap = pick_screen(virt, a.stream.choose_again, want_touch).await?;
    println!("  ✓ Sharing {}.", virt.name);
    let make_source = |cap: &PortalCapture| -> Result<Box<bridge_encoder::gst::GstSource>> {
        Ok(Box::new(bridge_encoder::gst::GstSource::new(
            bridge_encoder::gst::Capture::PipeWire {
                fd: cap.fd(),
                node: cap.node_id,
            },
            w,
            h,
            a.stream.fps,
            a.stream.bitrate_kbps,
            &a.stream.encoder,
        )?))
    };

    println!();
    println!("Now on the tablet:");
    println!("  1. Connect it to this computer with the USB cable.");
    println!("  2. Turn on USB tethering in its settings (usually Network or Connections →");
    println!("     Hotspot & tethering; the Setu app has a button that opens it).");
    println!("  3. Open the Setu app. It connects by itself.");
    println!();
    println!(
        "Move the mouse off the {} edge of your screens to reach the tablet.",
        vout::side_in_use(side).edge()
    );
    println!("If it doesn't cross in a straight line, run `setu align`.");
    println!("Press Ctrl+C here (or run `setu stop`) to finish and remove the tablet screen.\n");

    let (mut reopens, mut last_reopen) = (0u32, Instant::now());
    loop {
        let source = match make_source(&cap) {
            Ok(s) => s,
            Err(e) => {
                cap.close().await;
                return Err(e);
            }
        };
        let injector = cap.touch();
        if injector.is_some() {
            println!("  ✓ Touch is on: the tablet's screen works as a touchscreen.");
        }
        // Match the virtual display to each device's screen as it connects.
        let fit_virt = virt.clone();
        let fit = move |dw: u32, dh: u32| -> Option<(u32, u32)> {
            let (w, h) = vout::best_mode(&fit_virt.modes, dw, dh, vout::AUTO_MAX_PIXELS)?;
            match vout::apply(&fit_virt, w, h, scale, side) {
                Ok(()) => Some((w, h)),
                Err(e) => {
                    tracing::warn!("could not resize the tablet screen: {e:#}");
                    None
                }
            }
        };
        let fit_ref: Option<&host::Fit> = if auto_size { Some(&fit) } else { None };
        let touch = injector.map(touch_sink);
        let r = host::serve(a.stream.clone(), source, fit_ref, touch).await;
        let Err(e) = r else {
            cap.close().await;
            return Ok(());
        };
        if e.downcast_ref::<host::CaptureLost>().is_none() {
            cap.close().await;
            return Err(e);
        }
        cap.abandon().await;
        // The compositor's stream is stuck; a new screen-share session
        // (the remembered choice, so usually no dialog) gets a fresh one.
        if last_reopen.elapsed() > REOPEN_WINDOW {
            reopens = 0;
        }
        reopens += 1;
        last_reopen = Instant::now();
        if reopens > MAX_REOPENS {
            bail!("{e}; gave up after reopening the screen share {MAX_REOPENS} times");
        }
        tracing::warn!("{e}; reopening the screen share ({reopens}/{MAX_REOPENS})");
        cap = pick_screen(virt, false, want_touch).await?;
        println!(
            "  ✓ Sharing {} again; the tablet reconnects by itself.",
            virt.name
        );
    }
}

/// Ask for the tablet screen in the portal dialog; re-ask on cancel or a
/// different screen. The first try reuses the remembered choice.
async fn pick_screen(virt: &Output, choose_again: bool, touch: bool) -> Result<PortalCapture> {
    for attempt in 0..4 {
        let reuse = attempt == 0 && !choose_again;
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
        match portal::open_monitor(reuse, touch).await {
            Ok(cap) if is_screen(&cap, &now(virt)) => return Ok(cap),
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

/// Hand the tablet's touch events to the compositor.
pub fn touch_sink(injector: TouchInjector) -> host::TouchSink {
    std::sync::Arc::new(move |ev| {
        let Some(ev) = ev else {
            injector.release_all();
            return;
        };
        let phase = match ev.phase() {
            WirePhase::Down => Phase::Down,
            WirePhase::Move => Phase::Move,
            // A cancelled finger is lifted; there is no "cancel" to send.
            WirePhase::Up | WirePhase::Cancel => Phase::Up,
            WirePhase::Unspecified => return,
        };
        injector.send(Touch {
            phase,
            slot: ev.slot,
            x: f64::from(ev.x),
            y: f64::from(ev.y),
        });
    })
}

/// `virt` as it is now: `setu align` or the display settings may have moved it.
fn now(virt: &Output) -> Output {
    let found = vout::find_virtual().ok().flatten();
    found.unwrap_or_else(|| virt.clone())
}

fn is_screen(cap: &PortalCapture, virt: &Output) -> bool {
    match (cap.position, virt.logical_size(), cap.size) {
        (Some(p), _, _) => p == (virt.x, virt.y),
        (None, Some(vs), Some(cs)) => vs == cs,
        _ => true, // portal reported nothing to check against
    }
}
