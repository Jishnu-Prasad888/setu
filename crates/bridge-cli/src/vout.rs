//! The tablet's virtual display: create it (vkms, root via the embedded
//! helper script), lay it out next to the laptop screen, and remove it again.
//!
//! The helper (scripts/setu-vkms.sh) is compiled into the binary and run
//! with `sudo` (terminal) or `pkexec` (no terminal). It only touches
//! configfs and the in-tree vkms module; nothing persists across a reboot.
//! `setu start` keeps it running in `hold` mode, so cleanup needs no second
//! password and still happens if setu crashes.

#![cfg_attr(not(feature = "gstreamer"), allow(dead_code))]

use crate::align::{self, Placement};
use crate::cosmic::{self, Output};
use anyhow::{Context, Result, bail};
use std::io::{BufRead, BufReader, IsTerminal, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::time::{Duration, Instant};

const HELPER: &str = include_str!("../../../scripts/setu-vkms.sh");
const DEVICE: &str = "/sys/kernel/config/vkms/setu0";

#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum Side {
    Right,
    Left,
    Above,
    Below,
}

impl Side {
    pub fn name(self) -> &'static str {
        match self {
            Side::Right => "right",
            Side::Left => "left",
            Side::Above => "above",
            Side::Below => "below",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        [Side::Right, Side::Left, Side::Above, Side::Below]
            .into_iter()
            .find(|s| s.name() == name)
    }

    /// As in "the tablet is ... your screens".
    pub fn phrase(self) -> &'static str {
        match self {
            Side::Right => "to the right of",
            Side::Left => "to the left of",
            Side::Above => "above",
            Side::Below => "below",
        }
    }

    /// The screen edge the mouse leaves over to reach the tablet.
    pub fn edge(self) -> &'static str {
        match self {
            Side::Right => "right",
            Side::Left => "left",
            Side::Above => "top",
            Side::Below => "bottom",
        }
    }
}

/// True if our vkms device exists (readable without root).
pub fn device_exists() -> bool {
    std::path::Path::new(DEVICE).exists()
}

/// `sudo` in a terminal, `pkexec` otherwise. The script travels as an
/// argument (`bash -c`), which leaves the helper's stdin free.
fn root_command(action: &str) -> Command {
    let mut c = if std::io::stdin().is_terminal() {
        let mut c = Command::new("sudo");
        c.arg("--prompt=[setu] password for %u (to add the tablet display): ")
            .arg("bash");
        c
    } else {
        let mut c = Command::new("pkexec");
        c.arg("/usr/bin/bash");
        c
    };
    c.args(["-c", HELPER, "setu-vkms", action]);
    c
}

/// One-shot helper action (used by `setu stop` for a leftover display).
fn helper(action: &str) -> Result<()> {
    let out = root_command(action)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .context("starting sudo/pkexec")?;
    if !out.status.success() {
        bail!(
            "could not {action} the tablet display: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(())
}

/// The root helper in `hold` mode: it created the display and removes it as
/// soon as its stdin closes, i.e. when this handle is released or setu
/// exits in any way. One password prompt per `setu start`.
pub struct Hold {
    child: Child,
    to: Option<ChildStdin>,
    from: BufReader<ChildStdout>,
    /// Physical outputs' positions before we added ours.
    layout: Vec<(String, i32, i32)>,
}

impl Hold {
    pub fn acquire() -> Result<Self> {
        let mut child = root_command("hold")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .context("starting sudo/pkexec")?;
        let to = child.stdin.take();
        let from = BufReader::new(child.stdout.take().context("helper stdout")?);
        let mut h = Hold {
            child,
            to,
            from,
            layout: vec![],
        };
        h.expect("READY")
            .context("could not create the tablet display (password refused?)")?;
        Ok(h)
    }

    fn expect(&mut self, word: &str) -> Result<()> {
        let mut line = String::new();
        loop {
            line.clear();
            if self.from.read_line(&mut line)? == 0 {
                bail!("the display helper exited");
            }
            if line.trim() == word {
                return Ok(());
            }
        }
    }

    fn replug(&mut self) -> Result<()> {
        let to = self.to.as_mut().context("helper closed")?;
        to.write_all(b"replug\n")?;
        to.flush()?;
        self.expect("DONE")
    }

    /// Remove the display (no password: the helper already runs as root)
    /// and put the other screens back where they were.
    pub fn release(mut self) -> Result<()> {
        drop(self.to.take());
        let _ = self.child.wait();
        std::thread::sleep(Duration::from_millis(500));
        restore_layout(&self.layout)
    }
}

pub fn find_virtual() -> Result<Option<Output>> {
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

/// Physical (non-virtual) enabled outputs.
pub fn physical() -> Result<Vec<Output>> {
    Ok(cosmic::list()?
        .into_iter()
        .filter(|o| o.enabled && !o.is_virtual())
        .collect())
}

/// Create the virtual display (or adopt a leftover one) at `w`x`h` and
/// `scale` beside the existing screens. The returned [`Hold`] removes it again.
pub fn bring_up(w: u32, h: u32, scale: f64, side: Side) -> Result<(Hold, Output)> {
    let layout: Vec<_> = physical()?
        .into_iter()
        .map(|o| (o.name, o.x, o.y))
        .collect();
    let mut hold = Hold::acquire()?;
    hold.layout = layout;
    let mut out = wait_for_virtual(Duration::from_secs(8))?;
    if out.is_none() {
        // cosmic-comp occasionally misses the hotplug (S1); re-plug once.
        hold.replug()?;
        out = wait_for_virtual(Duration::from_secs(8))?;
    }
    let virt = out.context(
        "the compositor did not pick up the tablet display; try `setu stop` and `setu start` again",
    )?;
    if !virt.enabled {
        let _ = Command::new("cosmic-randr")
            .args(["enable", &virt.name])
            .status();
    }
    apply(&virt, w, h, scale, side)?;
    let virt = find_virtual()?.unwrap_or(virt);
    Ok((hold, virt))
}

/// The remembered placement (`setu align`), if its screen is connected.
fn remembered(screens: &[Output]) -> Option<(Placement, &Output)> {
    let p = align::load()?;
    let screen = screens.iter().find(|o| o.name == p.screen)?;
    Some((p, screen))
}

/// The side the tablet goes on: the remembered one, else `side`.
pub fn side_in_use(side: Side) -> Side {
    physical()
        .ok()
        .and_then(|s| remembered(&s).map(|(p, _)| p.side))
        .unwrap_or(side)
}

/// Set the virtual display to `w`x`h` at `scale` and place it where `setu
/// align` put it, else beside the outermost screen on `side`, lined up with
/// that screen's top or left edge.
pub fn apply(virt: &Output, w: u32, h: u32, scale: f64, side: Side) -> Result<()> {
    let screens = physical()?;
    let logical = |v: u32| (f64::from(v) / scale).round() as i32;
    let size = (logical(w), logical(h));
    let (x, y) = remembered(&screens)
        .and_then(|(p, screen)| p.position(screen, size))
        // Another screen may have been connected there since.
        .filter(|&pos| align::covered(&screens, pos, size).is_none())
        .unwrap_or_else(|| beside(&screens, size, side));
    cosmic::set_mode(virt, w, h, scale, x, y)?;
    // Let the compositor (and the PipeWire stream) pick up the new mode.
    std::thread::sleep(Duration::from_millis(500));
    Ok(())
}

/// Beside the outermost screen on `side`, lined up with its top or left edge.
fn beside(screens: &[Output], (tw, th): (i32, i32), side: Side) -> (i32, i32) {
    let right = |o: &Output| o.x + o.logical_size().map_or(0, |s| s.0);
    let bottom = |o: &Output| o.y + o.logical_size().map_or(0, |s| s.1);
    let at = match side {
        Side::Right => screens
            .iter()
            .max_by_key(|o| right(o))
            .map(|o| (right(o), o.y)),
        Side::Left => screens.iter().min_by_key(|o| o.x).map(|o| (o.x - tw, o.y)),
        Side::Above => screens.iter().min_by_key(|o| o.y).map(|o| (o.x, o.y - th)),
        Side::Below => screens
            .iter()
            .max_by_key(|o| bottom(o))
            .map(|o| (o.x, bottom(o))),
    };
    at.unwrap_or((0, 0))
}

/// Pixel budget when fitting automatically (about 1920x1200): sharp on
/// phones and tablets while keeping 60 fps encode/decode comfortably fast.
/// `--size` overrides it.
pub const AUTO_MAX_PIXELS: u64 = 2_400_000;

/// Largest mode of `modes` whose shape best matches a `dw`x`dh` screen,
/// no bigger than that screen or `max_pixels`.
pub fn best_mode(
    modes: &[(u32, u32, u32)],
    dw: u32,
    dh: u32,
    max_pixels: u64,
) -> Option<(u32, u32)> {
    let target = (f64::from(dw) / f64::from(dh)).ln();
    let mut sizes: Vec<(u32, u32)> = modes.iter().map(|m| (m.0, m.1)).collect();
    sizes.sort_unstable();
    sizes.dedup();
    let within_budget = |&(w, h): &(u32, u32)| u64::from(w) * u64::from(h) <= max_pixels;
    let mut cands: Vec<_> = sizes
        .iter()
        .copied()
        .filter(within_budget)
        .filter(|&(w, h)| w <= dw && h <= dh)
        .collect();
    if cands.is_empty() {
        // e.g. a portrait phone and only landscape modes: match shape only.
        cands = sizes.into_iter().filter(within_budget).collect();
    }
    // Shape first (in 1% steps of aspect ratio), then the largest.
    cands.into_iter().min_by_key(|&(w, h)| {
        let err = ((f64::from(w) / f64::from(h)).ln() - target).abs();
        (
            (err * 100.0).round() as u64,
            std::cmp::Reverse(u64::from(w) * u64::from(h)),
        )
    })
}

/// Remove a leftover display (asks for the password); the screens are then
/// shifted back so the layout starts at 0,0.
pub fn tear_down() -> Result<()> {
    if device_exists() {
        helper("down")?;
        std::thread::sleep(Duration::from_millis(500));
    }
    restore_layout(&[])
}

/// Put the physical screens back at their saved positions; without a saved
/// layout, shift them so the top-left corner is 0,0 again.
fn restore_layout(saved: &[(String, i32, i32)]) -> Result<()> {
    let now = physical()?;
    let target: Vec<(String, i32, i32)> = if saved.is_empty() {
        let (mx, my) = (
            now.iter().map(|o| o.x).min().unwrap_or(0),
            now.iter().map(|o| o.y).min().unwrap_or(0),
        );
        now.iter()
            .map(|o| (o.name.clone(), o.x - mx, o.y - my))
            .collect()
    } else {
        saved.to_vec()
    };
    for (name, x, y) in target {
        if now.iter().any(|o| o.name == name && (o.x, o.y) != (x, y)) {
            cosmic::set_position(&name, x, y)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    // The usual no-EDID vkms list (subset), refresh in mHz.
    const MODES: &[(u32, u32, u32)] = &[
        (4096, 2160, 60000),
        (2560, 1600, 59987),
        (1920, 1440, 60000),
        (1920, 1200, 59950),
        (1920, 1080, 60000),
        (1680, 1050, 59954),
        (1600, 1200, 60000),
        (1280, 800, 59910),
        (1280, 720, 60000),
        (1024, 768, 60000),
    ];

    #[test]
    fn fits_screen_shape_within_budget() {
        let b = AUTO_MAX_PIXELS;
        assert_eq!(best_mode(MODES, 2560, 1600, b), Some((1920, 1200))); // 16:10 tablet
        assert_eq!(best_mode(MODES, 2560, 1600, 5_000_000), Some((2560, 1600)));
        assert_eq!(best_mode(MODES, 1920, 1080, b), Some((1920, 1080))); // 16:9
        assert_eq!(best_mode(MODES, 2048, 1536, b), Some((1600, 1200))); // 4:3
        assert_eq!(best_mode(MODES, 1280, 800, b), Some((1280, 800))); // never above the screen
    }

    #[test]
    fn portrait_screen_still_gets_a_mode() {
        // Only landscape modes exist; fall back to the closest shape.
        assert!(best_mode(MODES, 1080, 2400, AUTO_MAX_PIXELS).is_some());
    }
}
