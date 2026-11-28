//! The tablet's virtual display: create it (vkms, root via the embedded
//! helper script), lay it out next to the laptop screen, and remove it again.
//!
//! The helper (scripts/setu-vkms.sh) is compiled into the binary and run
//! with `sudo` (terminal) or `pkexec` (no terminal). It only touches
//! configfs and the in-tree vkms module; nothing persists across a reboot.

#![cfg_attr(not(feature = "gstreamer"), allow(dead_code))]

use crate::cosmic::{self, Output};
use anyhow::{Context, Result, bail};
use std::io::{IsTerminal, Write};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const HELPER: &str = include_str!("../../../scripts/setu-vkms.sh");
const DEVICE: &str = "/sys/kernel/config/vkms/setu0";

#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum Side {
    Right,
    Left,
}

/// True if our vkms device exists (readable without root).
pub fn device_exists() -> bool {
    std::path::Path::new(DEVICE).exists()
}

fn helper(action: &str) -> Result<()> {
    let mut cmd = if std::io::stdin().is_terminal() {
        let mut c = Command::new("sudo");
        c.args([
            "--prompt=[setu] password for %u (to add/remove the tablet display): ",
            "bash",
            "-s",
            "--",
            action,
        ]);
        c
    } else {
        let mut c = Command::new("pkexec");
        c.args(["/usr/bin/bash", "-s", "--", action]);
        c
    };
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("starting sudo/pkexec")?;
    child
        .stdin
        .take()
        .context("helper stdin")?
        .write_all(HELPER.as_bytes())?;
    let out = child.wait_with_output()?;
    if !out.status.success() {
        bail!(
            "could not {action} the tablet display: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(())
}

fn find_virtual() -> Result<Option<Output>> {
    Ok(cosmic::list()?.into_iter().find(Output::is_virtual))
}

fn wait_for_virtual(timeout: Duration) -> Result<Option<Output>> {
    let until = Instant::now() + timeout;
    loop {
        if let Some(o) = find_virtual()? {
            return Ok(Some(o));
        }
        if Instant::now() >= until {
            return Ok(None);
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

/// Create the virtual display if needed, and place it at `w`x`h` beside the
/// laptop screen. Returns the configured output.
pub fn bring_up(w: u32, h: u32, side: Side) -> Result<Output> {
    if !device_exists() {
        helper("up")?;
    }
    let mut out = wait_for_virtual(Duration::from_secs(8))?;
    if out.is_none() {
        // cosmic-comp occasionally misses the hotplug (S1); re-plug once.
        helper("replug")?;
        out = wait_for_virtual(Duration::from_secs(8))?;
    }
    let virt = out.context(
        "the compositor did not pick up the tablet display; try `setu stop` and `setu start` again",
    )?;

    let primary = cosmic::list()?
        .into_iter()
        .filter(|o| o.enabled && !o.is_virtual())
        .min_by_key(|o| (o.x, o.y))
        .context("no laptop/monitor output found")?;
    let (pw, _) = primary.logical_size().unwrap_or((1920, 1080));
    let (x, y) = match side {
        Side::Right => (primary.x + pw, primary.y),
        Side::Left => (primary.x - w as i32, primary.y),
    };
    if !virt.enabled {
        let _ = Command::new("cosmic-randr")
            .args(["enable", &virt.name])
            .status();
    }
    cosmic::set_mode(&virt, w, h, x, y)?;
    if side == Side::Left {
        // Keep the laptop screen's origin where it was.
        let _ = cosmic::set_position(&primary.name, primary.x, primary.y);
    }
    // Let the compositor apply the layout before reading it back.
    std::thread::sleep(Duration::from_millis(500));
    Ok(find_virtual()?.unwrap_or(virt))
}

/// Remove the virtual display and put the laptop screen back at 0,0.
pub fn tear_down() -> Result<()> {
    if device_exists() {
        helper("down")?;
    }
    std::thread::sleep(Duration::from_millis(500));
    if let Ok(outs) = cosmic::list()
        && let Some(p) = outs.iter().find(|o| o.enabled && !o.is_virtual())
        && (p.x, p.y) != (0, 0)
    {
        cosmic::set_position(&p.name, 0, 0)?;
    }
    Ok(())
}
