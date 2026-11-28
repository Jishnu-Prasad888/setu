//! `setu doctor`: report what is actually detected, never assumed support.

use anyhow::Result;
use std::path::Path;
use std::process::Command;

pub fn run() -> Result<()> {
    let env = |k: &str| std::env::var(k).unwrap_or_else(|_| "-".into());
    row("Session type", &env("XDG_SESSION_TYPE"));
    row("Desktop", &env("XDG_CURRENT_DESKTOP"));
    row("Compositor", &compositor());
    row("Adapter", &adapter_hint());
    row("ScreenCast portal", &portal());
    row(
        "PipeWire GStreamer",
        if gst_has("pipewiresrc") {
            "pipewiresrc available"
        } else {
            "missing (install gstreamer1.0-pipewire)"
        },
    );
    row("H.264 encoders", &encoders());
    row("vkms module", &vkms());
    row(
        "Live sources",
        if cfg!(feature = "gstreamer") {
            "built in"
        } else {
            "not built (cargo build --features gstreamer)"
        },
    );
    println!(
        "Network interfaces (listen on one of these; USB tethering usually appears as usb0/enx*):"
    );
    for (name, addr) in interfaces() {
        let hint =
            if name.starts_with("usb") || name.starts_with("enx") || name.starts_with("rndis") {
                "  ← likely USB tethering"
            } else {
                ""
            };
        println!("  {name:<16} {addr}{hint}");
    }
    Ok(())
}

fn row(k: &str, v: &str) {
    println!("{k:<20} {v}");
}

fn cmd(prog: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(prog).args(args).output().ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// True if any process's argv[0] basename equals `name`. (`pgrep -x` would
/// match the 15-char-truncated comm, which misses portal backends.)
fn running(name: &str) -> bool {
    let Ok(dir) = std::fs::read_dir("/proc") else {
        return false;
    };
    dir.filter_map(|e| e.ok()).any(|e| {
        std::fs::read(e.path().join("cmdline")).is_ok_and(|c| {
            let argv0 = c.split(|&b| b == 0).next().unwrap_or(&[]);
            let argv0 = String::from_utf8_lossy(argv0);
            argv0.rsplit('/').next() == Some(name)
        })
    })
}

fn compositor() -> String {
    for (proc_, ver_args) in [
        ("cosmic-comp", vec!["--version"]),
        ("gnome-shell", vec!["--version"]),
        ("kwin_wayland", vec!["--version"]),
        ("sway", vec!["--version"]),
        ("Hyprland", vec!["--version"]),
    ] {
        if running(proc_) {
            let v = cmd(proc_, &ver_args).and_then(|s| s.lines().next().map(str::to_string));
            return v.unwrap_or_else(|| proc_.to_string());
        }
    }
    "unknown".into()
}

fn adapter_hint() -> String {
    if running("cosmic-comp") {
        "COSMIC via vkms virtual output (ADR 0004; adapter arrives in M2)".into()
    } else {
        "none for this compositor yet (unsupported; see docs/TESTING.md)".into()
    }
}

fn portal() -> String {
    let backends: Vec<&str> = [
        "xdg-desktop-portal-cosmic",
        "xdg-desktop-portal-gnome",
        "xdg-desktop-portal-kde",
        "xdg-desktop-portal-wlr",
        "xdg-desktop-portal-hyprland",
    ]
    .into_iter()
    .filter(|b| running(b))
    .collect();
    if backends.is_empty() {
        "no portal backend running".into()
    } else {
        backends.join(", ")
    }
}

fn gst_has(element: &str) -> bool {
    Command::new("gst-inspect-1.0")
        .args(["--exists", element])
        .status()
        .is_ok_and(|s| s.success())
}

fn encoders() -> String {
    // Registry presence only; `stream` does a trial encode before use
    // (legacy nvh264enc is registered but fails on this host, see S3).
    let found: Vec<&str> = [
        "vah264lpenc",
        "vah264enc",
        "vaapih264enc",
        "nvcudah264enc",
        "nvh264enc",
        "v4l2h264enc",
        "openh264enc",
        "x264enc",
    ]
    .into_iter()
    .filter(|e| gst_has(e))
    .collect();
    if found.is_empty() {
        "none found".into()
    } else {
        format!(
            "{} (registered; trial-encoded at stream start)",
            found.join(", ")
        )
    }
}

fn vkms() -> String {
    let loaded = std::fs::read_to_string("/proc/modules")
        .is_ok_and(|m| m.lines().any(|l| l.starts_with("vkms ")));
    if !loaded {
        return "not loaded".into();
    }
    let devs: Vec<String> = std::fs::read_dir("/sys/kernel/config/vkms")
        .map(|it| {
            it.filter_map(|e| e.ok())
                .map(|e| {
                    let name = e.file_name().to_string_lossy().to_string();
                    let enabled = std::fs::read_to_string(e.path().join("enabled"))
                        .map(|s| s.trim() == "1")
                        .unwrap_or(false);
                    format!("{name}({})", if enabled { "enabled" } else { "disabled" })
                })
                .collect()
        })
        .unwrap_or_default();
    if devs.is_empty() {
        "loaded, no configfs devices".into()
    } else {
        format!("loaded: {}", devs.join(", "))
    }
}

fn interfaces() -> Vec<(String, String)> {
    // `ip -br -4 addr` is ubiquitous on Linux; fall back to interface names.
    if let Some(out) = cmd("ip", &["-br", "-4", "addr"]) {
        return out
            .lines()
            .filter_map(|l| {
                let mut p = l.split_whitespace();
                let name = p.next()?.to_string();
                let _state = p.next();
                let addr = p.next().unwrap_or("-").to_string();
                (name != "lo").then_some((name, addr))
            })
            .collect();
    }
    std::fs::read_dir(Path::new("/sys/class/net"))
        .map(|it| {
            it.filter_map(|e| e.ok())
                .map(|e| (e.file_name().to_string_lossy().into(), "-".into()))
                .collect()
        })
        .unwrap_or_default()
}
