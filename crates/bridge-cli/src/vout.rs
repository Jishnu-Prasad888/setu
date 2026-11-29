//! The tablet's virtual display: create it (vkms, root via the embedded
//! helper script), lay it out next to the laptop screen, and remove it again.
//!
//! The helper (scripts/setu-vkms.sh) is compiled into the binary and run
//! with `sudo` (terminal) or `pkexec` (no terminal). It only touches
//! configfs and the in-tree vkms module; nothing persists across a reboot.
//! `setu start` keeps it running in `hold` mode, so cleanup needs no second
//! password and still happens if setu crashes.

#![cfg_attr(not(feature = "gstreamer"), allow(dead_code))]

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
        let mut h = Hold { child, to, from };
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
    /// and put the laptop screen back at 0,0.
    pub fn release(mut self) -> Result<()> {
        drop(self.to.take());
        let _ = self.child.wait();
        restore_primary()
    }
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

/// Create the virtual display (or adopt a leftover one) and place it at
/// `w`x`h` beside the laptop screen.
pub fn bring_up(w: u32, h: u32, side: Side) -> Result<(Hold, Output)> {
    let mut hold = Hold::acquire()?;
    let mut out = wait_for_virtual(Duration::from_secs(8))?;
    if out.is_none() {
        // cosmic-comp occasionally misses the hotplug (S1); re-plug once.
        hold.replug()?;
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
    let virt = find_virtual()?.unwrap_or(virt);
    Ok((hold, virt))
}

/// Remove a leftover display (asks for the password) and restore the layout.
pub fn tear_down() -> Result<()> {
    if device_exists() {
        helper("down")?;
    }
    restore_primary()
}

fn restore_primary() -> Result<()> {
    std::thread::sleep(Duration::from_millis(500));
    if let Ok(outs) = cosmic::list()
        && let Some(p) = outs.iter().find(|o| o.enabled && !o.is_virtual())
        && (p.x, p.y) != (0, 0)
    {
        cosmic::set_position(&p.name, 0, 0)?;
    }
    Ok(())
}
