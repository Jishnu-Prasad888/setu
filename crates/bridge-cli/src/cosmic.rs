//! COSMIC display layout through `cosmic-randr` (the compositor owns the
//! layout; we only ask it to apply mode and position, ADR 0001).

#![cfg_attr(not(feature = "gstreamer"), allow(dead_code))]

use anyhow::{Context, Result, bail};
use std::process::Command;

#[derive(Debug, Clone, PartialEq)]
pub struct Output {
    pub name: String,
    pub enabled: bool,
    pub x: i32,
    pub y: i32,
    pub scale: f64,
    /// Current mode (pixels), if any.
    pub mode: Option<(u32, u32)>,
    /// Available modes: (width, height, refresh in mHz).
    pub modes: Vec<(u32, u32, u32)>,
}

impl Output {
    pub fn is_virtual(&self) -> bool {
        self.name.starts_with("Virtual-")
    }

    /// Size in the compositor's logical coordinates (what positions use).
    pub fn logical_size(&self) -> Option<(i32, i32)> {
        let (w, h) = self.mode?;
        let s = if self.scale > 0.0 { self.scale } else { 1.0 };
        Some((
            (f64::from(w) / s).round() as i32,
            (f64::from(h) / s).round() as i32,
        ))
    }
}

pub fn list() -> Result<Vec<Output>> {
    let out = Command::new("cosmic-randr")
        .args(["list", "--kdl"])
        .output()
        .context("running cosmic-randr (is this a COSMIC session?)")?;
    if !out.status.success() {
        bail!(
            "cosmic-randr list failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(parse_kdl(&String::from_utf8_lossy(&out.stdout)))
}

pub fn parse_kdl(text: &str) -> Vec<Output> {
    let mut outs: Vec<Output> = vec![];
    for line in text.lines() {
        let t = line.trim();
        let mut words = t.split_whitespace();
        match words.next() {
            Some("output") => {
                let name = t.split('"').nth(1).unwrap_or_default().to_string();
                outs.push(Output {
                    name,
                    enabled: t.contains("enabled=#true"),
                    x: 0,
                    y: 0,
                    scale: 1.0,
                    mode: None,
                    modes: vec![],
                });
            }
            Some("position") => {
                if let Some(o) = outs.last_mut() {
                    o.x = words.next().and_then(|v| v.parse().ok()).unwrap_or(0);
                    o.y = words.next().and_then(|v| v.parse().ok()).unwrap_or(0);
                }
            }
            Some("scale") => {
                if let Some(o) = outs.last_mut() {
                    o.scale = words.next().and_then(|v| v.parse().ok()).unwrap_or(1.0);
                }
            }
            Some("mode") => {
                let nums: Vec<u32> = words
                    .clone()
                    .take(3)
                    .filter_map(|v| v.parse().ok())
                    .collect();
                if let (Some(o), [w, h, r]) = (outs.last_mut(), nums.as_slice()) {
                    o.modes.push((*w, *h, *r));
                    if t.contains("current=#true") {
                        o.mode = Some((*w, *h));
                    }
                }
            }
            _ => {}
        }
    }
    outs
}

fn run(args: &[&str]) -> Result<()> {
    let out = Command::new("cosmic-randr").args(args).output()?;
    if !out.status.success() {
        bail!(
            "cosmic-randr {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(())
}

/// Set `name` to `w`x`h` (refresh closest to 60 Hz) at `scale` and logical `x`,`y`.
pub fn set_mode(o: &Output, w: u32, h: u32, scale: f64, x: i32, y: i32) -> Result<()> {
    let refresh = o
        .modes
        .iter()
        .filter(|m| m.0 == w && m.1 == h)
        .min_by_key(|m| m.2.abs_diff(60_000))
        .map(|m| m.2)
        .with_context(|| {
            let mut sizes: Vec<String> =
                o.modes.iter().map(|m| format!("{}x{}", m.0, m.1)).collect();
            sizes.dedup();
            format!(
                "{} has no {w}x{h} mode; available: {}",
                o.name,
                sizes.join(", ")
            )
        })?;
    let hz = format!("{:.3}", f64::from(refresh) / 1000.0);
    let (xs, ys) = (x.to_string(), y.to_string());
    let (ws, hs) = (w.to_string(), h.to_string());
    let sc = scale.to_string();
    run(&[
        "mode",
        &o.name,
        &ws,
        &hs,
        "--refresh",
        &hz,
        "--pos-x",
        &xs,
        "--pos-y",
        &ys,
        "--scale",
        &sc,
    ])
}

pub fn set_position(name: &str, x: i32, y: i32) -> Result<()> {
    // `--`: positions left of or above 0,0 are not options.
    run(&["position", name, "--", &x.to_string(), &y.to_string()])
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"output "eDP-1" enabled=#true {
  position 0 0
  scale 1.25
  modes {
    mode 1920 1080 144001 current=#true preferred=#true
    mode 1920 1080 60001
  }
}
output "Virtual-1" enabled=#false {
  position 1920 0
  scale 1.00
  modes {
    mode 1920 1200 59950
    mode 1920 1200 59885
  }
}
"#;

    #[test]
    fn parses_outputs() {
        let o = parse_kdl(SAMPLE);
        assert_eq!(o.len(), 2);
        assert_eq!(o[0].name, "eDP-1");
        assert!(o[0].enabled && !o[0].is_virtual());
        assert_eq!(o[0].mode, Some((1920, 1080)));
        assert_eq!(o[0].logical_size(), Some((1536, 864)));
        assert!(o[1].is_virtual() && !o[1].enabled);
        assert_eq!((o[1].x, o[1].y), (1920, 0));
        assert_eq!(o[1].mode, None);
        assert_eq!(o[1].modes.len(), 2);
    }
}
