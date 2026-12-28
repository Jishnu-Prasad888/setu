//! `setu align`: place the tablet screen where the tablet really is, so the
//! mouse crosses between screens in a straight line. One line runs over both
//! screens and follows the mouse; the user drags it on one of them until the
//! two halves meet, and those two spots are put next to each other.
//!
//! The result is remembered for the next `setu start`. It is kept as
//! fractions of both screens, so it still fits after a change of size or scale.

#![cfg_attr(not(feature = "gstreamer"), allow(dead_code))]

use crate::cosmic::{self, Output};
use crate::vout::{self, Side};
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

const WINDOW: &str = include_str!("align.py");

#[derive(Debug, Clone, PartialEq)]
pub struct Placement {
    /// The screen the tablet sits next to.
    pub screen: String,
    pub side: Side,
    /// The spot on that screen's edge, 0 (top or left) to 1.
    along_screen: f64,
    /// The spot on the tablet's facing edge that meets it, 0 to 1.
    along_tablet: f64,
}

impl Placement {
    fn parse(text: &str) -> Option<Self> {
        let mut words = text.split_whitespace();
        let p = Placement {
            screen: words.next()?.to_string(),
            side: Side::from_name(words.next()?)?,
            along_screen: words.next()?.parse().ok()?,
            along_tablet: words.next()?.parse().ok()?,
        };
        let ok = |v: f64| (0.0..=1.0).contains(&v);
        (ok(p.along_screen) && ok(p.along_tablet)).then_some(p)
    }

    fn to_text(&self) -> String {
        format!(
            "{} {} {} {}\n",
            self.screen,
            self.side.name(),
            self.along_screen,
            self.along_tablet
        )
    }

    /// Where a tablet screen of logical size `tw`x`th` goes next to `screen`.
    pub fn position(&self, screen: &Output, (tw, th): (i32, i32)) -> Option<(i32, i32)> {
        let (sw, sh) = screen.logical_size()?;
        // The screens keep at least a little shared edge to cross at.
        let slide = |s: i32, t: i32| {
            let d = f64::from(s) * self.along_screen - f64::from(t) * self.along_tablet;
            let keep = 20.min(s).min(t);
            (d.round() as i32).clamp(keep - t, s - keep)
        };
        Some(match self.side {
            Side::Right => (screen.x + sw, screen.y + slide(sh, th)),
            Side::Left => (screen.x - tw, screen.y + slide(sh, th)),
            Side::Above => (screen.x + slide(sw, tw), screen.y - th),
            Side::Below => (screen.x + slide(sw, tw), screen.y + sh),
        })
    }
}

/// The first of `screens` that a tablet at `pos` would cover part of.
pub fn covered(screens: &[Output], (x, y): (i32, i32), (w, h): (i32, i32)) -> Option<&Output> {
    screens.iter().find(|o| {
        o.logical_size()
            .is_some_and(|(ow, oh)| x < o.x + ow && o.x < x + w && y < o.y + oh && o.y < y + h)
    })
}

fn file() -> Option<PathBuf> {
    crate::audio::setting_file("tablet-position")
}

/// The remembered placement, if any.
pub fn load() -> Option<Placement> {
    Placement::parse(&std::fs::read_to_string(file()?).ok()?)
}

fn save(file: &Path, p: &Placement) -> Result<()> {
    std::fs::create_dir_all(file.parent().context("no config directory")?)?;
    std::fs::write(file, p.to_text())?;
    Ok(())
}

/// Go back to placing the tablet by `--side` alone.
pub fn forget() -> Result<()> {
    match file().map(std::fs::remove_file) {
        Some(Err(e)) if e.kind() != std::io::ErrorKind::NotFound => {
            Err(e).context("forgetting the lined-up position")
        }
        _ => Ok(()),
    }
}

pub fn run() -> Result<()> {
    let (screens, tablet) = screens()?;
    let mut window = Window::open(&screens, &tablet)?;
    let mut moved = false;
    while let Some(p) = window.next()? {
        match place(&p)? {
            Placed::NoRoom(other) => {
                let note = format!("No room there: {other} is in the way.");
                window.answer(&json!({ "note": note }))?;
            }
            Placed::Done => {
                moved = true;
                println!(
                    "The tablet is {} {}, and `setu start` puts it there from now on.",
                    p.side.phrase(),
                    p.screen
                );
                // Let the desktop settle, then tell the window where things are.
                std::thread::sleep(std::time::Duration::from_millis(200));
                let (screens, tablet) = self::screens()?;
                window.answer(&json!({ "screens": describe(&screens, &tablet) }))?;
            }
        }
    }
    if !moved {
        println!("Nothing was changed.");
    }
    Ok(())
}

enum Placed {
    Done,
    /// This screen is in the way.
    NoRoom(String),
}

/// Move the tablet's screen and remember where it is.
fn place(p: &Placement) -> Result<Placed> {
    let (screens, tablet) = screens()?;
    let size = tablet.logical_size().context("the tablet screen is off")?;
    let pos = screens
        .iter()
        .find(|o| o.name == p.screen)
        .and_then(|o| p.position(o, size))
        .with_context(|| format!("{} is no longer there", p.screen))?;
    if let Some(o) = covered(&screens, pos, size) {
        return Ok(Placed::NoRoom(o.name.clone()));
    }
    cosmic::set_position(&tablet.name, pos.0, pos.1)?;
    save(&file().context("no config directory")?, p)?;
    Ok(Placed::Done)
}

fn screens() -> Result<(Vec<Output>, Output)> {
    let tablet = vout::find_virtual()?
        .filter(|o| o.enabled)
        .context("there is no tablet screen; run `setu start` and connect the tablet first")?;
    Ok((vout::physical()?, tablet))
}

fn describe(screens: &[Output], tablet: &Output) -> Value {
    let entry = |o: &Output| {
        let (w, h) = o.logical_size().unwrap_or_default();
        json!({"name": o.name, "x": o.x, "y": o.y, "w": w, "h": h, "tablet": o.is_virtual()})
    };
    screens.iter().chain([tablet]).map(entry).collect()
}

/// The window over all screens. It prints a line for each spot the user picks
/// and waits for the answer.
struct Window {
    child: Child,
    to: ChildStdin,
    from: BufReader<ChildStdout>,
}

impl Window {
    fn open(screens: &[Output], tablet: &Output) -> Result<Self> {
        // -I: nothing in the current folder or environment is imported.
        let mut child = Command::new("python3")
            .args(["-I", "-c", WINDOW, &describe(screens, tablet).to_string()])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .context("running python3")?;
        let to = child.stdin.take().context("no pipe to the window")?;
        let from = child.stdout.take().context("no pipe from the window")?;
        Ok(Window {
            child,
            to,
            from: BufReader::new(from),
        })
    }

    /// The next spot, or `None` once the window is closed.
    fn next(&mut self) -> Result<Option<Placement>> {
        let mut line = String::new();
        if self.from.read_line(&mut line)? == 0 {
            if !self.child.wait()?.success() {
                bail!("the window could not be shown (it needs python3-gi and GTK 3)");
            }
            return Ok(None);
        }
        Placement::parse(&line)
            .map(Some)
            .with_context(|| format!("unexpected answer from the window: {line}"))
    }

    fn answer(&mut self, v: &Value) -> Result<()> {
        writeln!(self.to, "{v}").context("the window is gone")
    }
}

impl Drop for Window {
    /// Never leave it covering the screens after an error.
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen(name: &str, x: i32, y: i32, w: u32, h: u32) -> Output {
        Output {
            name: name.into(),
            enabled: true,
            x,
            y,
            scale: 1.0,
            mode: Some((w, h)),
            modes: vec![],
        }
    }

    fn at(side: Side, along_screen: f64, along_tablet: f64) -> Placement {
        Placement {
            screen: "eDP-1".into(),
            side,
            along_screen,
            along_tablet,
        }
    }

    #[test]
    fn the_two_spots_meet() {
        let laptop = screen("eDP-1", 100, 50, 1920, 1080);
        let tab = (1280, 720);
        let pos = |p: Placement| p.position(&laptop, tab).unwrap();
        // 80% down the laptop is 864, the middle of the tablet 360.
        assert_eq!(pos(at(Side::Right, 0.8, 0.5)), (2020, 50 + 504));
        assert_eq!(pos(at(Side::Left, 0.8, 0.5)), (100 - 1280, 50 + 504));
        assert_eq!(pos(at(Side::Above, 0.5, 0.5)), (100 + 320, 50 - 720));
        assert_eq!(pos(at(Side::Below, 0.25, 0.75)), (100 - 480, 50 + 1080));
    }

    #[test]
    fn some_edge_is_always_shared() {
        let laptop = screen("eDP-1", 0, 0, 1920, 1080);
        let y = |s, t| {
            at(Side::Right, s, t)
                .position(&laptop, (1280, 720))
                .unwrap()
                .1
        };
        assert_eq!(y(1.0, 0.0), 1060);
        assert_eq!(y(0.0, 1.0), -700);
    }

    #[test]
    fn another_screen_in_the_way_is_noticed() {
        let all = [
            screen("eDP-1", 0, 0, 1920, 1080),
            screen("HDMI-A-1", 1920, 0, 1920, 1080),
        ];
        let hit = covered(&all, (1920, 500), (1280, 720)).map(|o| o.name.as_str());
        assert_eq!(hit, Some("HDMI-A-1"));
        assert!(covered(&all, (3840, 500), (1280, 720)).is_none()); // touching is fine
        assert!(covered(&all, (0, 1080), (1280, 720)).is_none());
    }

    #[test]
    fn remembered_text_round_trips() {
        let p = at(Side::Above, 0.8125, 0.5);
        assert_eq!(Placement::parse(&p.to_text()), Some(p));
        for bad in [
            "",
            "eDP-1 right 0.5",
            "eDP-1 up 0.5 0.5",
            "eDP-1 right 1.5 0.5",
            "eDP-1 right NaN 0.5",
        ] {
            assert_eq!(Placement::parse(bad), None, "{bad}");
        }
    }
}
