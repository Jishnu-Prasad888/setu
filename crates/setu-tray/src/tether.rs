//! USB tethering switched on for the tablets the user said yes to.
//!
//! Android only lets system apps switch tethering on, but `adb shell` may. So
//! when a tablet with the Setu app is plugged in (and has approved this
//! computer for USB debugging), ask once whether to do that for it, remember
//! the answer, and on yes run `svc usb setFunctions rndis`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const ASK_WINDOW: &str = include_str!("ask.py");
const APP: &str = "dev.setu.client";
/// Switching the USB function reconnects the device (0.5 s on a Galaxy Tab);
/// only an absence longer than this is the cable having been pulled (4 s for
/// a quick replug by hand). It also means that tethering switched off by hand
/// stays off until the tablet is unplugged.
const GONE_AFTER: Duration = Duration::from_secs(3);
const POLL: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, PartialEq)]
struct Device {
    serial: String,
    model: String,
}

/// Devices on USB that have approved this computer, from `adb devices -l`.
fn parse_devices(text: &str) -> Vec<Device> {
    text.lines()
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            let serial = words.next()?;
            if words.next()? != "device" {
                return None;
            }
            let rest: Vec<&str> = words.collect();
            rest.iter().find(|w| w.starts_with("usb:"))?;
            let model = rest
                .iter()
                .find_map(|w| w.strip_prefix("model:"))
                .unwrap_or("A tablet")
                .replace('_', " ");
            Some(Device {
                serial: serial.to_string(),
                model,
            })
        })
        .collect()
}

/// When each device was last there, to tell plugging in from a reconnect.
#[derive(Default)]
struct Seen(HashMap<String, Instant>);

impl Seen {
    /// True if this sighting is the device having been plugged in.
    fn arrived(&mut self, serial: &str, now: Instant) -> bool {
        self.0
            .insert(serial.to_string(), now)
            .is_none_or(|last| now.duration_since(last) > GONE_AFTER)
    }
}

// The answers: one `serial<TAB>yes|no<TAB>model` line per tablet.

fn choices_file(config: &Path) -> PathBuf {
    config.join("setu").join("tethering-tablets")
}

fn choice(config: &Path, serial: &str) -> Option<bool> {
    let text = std::fs::read_to_string(choices_file(config)).ok()?;
    text.lines().find_map(|line| {
        let mut fields = line.split('\t');
        (fields.next()? == serial).then(|| fields.next() == Some("yes"))
    })
}

fn remember(config: &Path, serial: &str, model: &str, yes: bool) -> std::io::Result<()> {
    let file = choices_file(config);
    let old = std::fs::read_to_string(&file).unwrap_or_default();
    let mut text: String = old
        .lines()
        .filter(|l| l.split('\t').next() != Some(serial))
        .map(|l| format!("{l}\n"))
        .collect();
    let answer = if yes { "yes" } else { "no" };
    text.push_str(&format!("{serial}\t{answer}\t{model}\n"));
    std::fs::create_dir_all(file.parent().expect("file has a parent"))?;
    std::fs::write(file, text)
}

/// Ask about every tablet again.
pub fn forget(config: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(choices_file(config)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// Exists while the feature is switched off, so that it is on by default.
fn off_file(config: &Path) -> PathBuf {
    config.join("setu").join("tray-tethering-off")
}

pub fn enabled(config: &Path) -> bool {
    !off_file(config).exists()
}

pub fn set_enabled(config: &Path, on: bool) -> std::io::Result<()> {
    let file = off_file(config);
    if on {
        match std::fs::remove_file(file) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    } else {
        std::fs::create_dir_all(file.parent().expect("file has a parent"))?;
        std::fs::write(file, b"")
    }
}

/// `adb` on PATH, or from the Android SDK (PATH is short at login).
fn find_adb() -> Option<PathBuf> {
    let on_path = std::env::var_os("PATH")
        .into_iter()
        .flat_map(|p| std::env::split_paths(&p).collect::<Vec<_>>())
        .map(|d| d.join("adb"));
    let sdk = [
        std::env::var_os("ANDROID_HOME").map(PathBuf::from),
        std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Android/Sdk")),
    ]
    .into_iter()
    .flatten()
    .map(|d| d.join("platform-tools/adb"));
    on_path.chain(sdk).find(|p| p.is_file())
}

fn adb(program: &Path, args: &[&str]) -> Option<String> {
    let out = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .ok()?;
    // `svc usb getFunctions` answers on stderr on some Android versions.
    let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&out.stderr));
    out.status.success().then_some(text)
}

fn tethering(adb_path: &Path, serial: &str) -> bool {
    adb(
        adb_path,
        &["-s", serial, "shell", "svc", "usb", "getFunctions"],
    )
    .is_some_and(|f| f.contains("rndis") || f.contains("ncm"))
}

/// Switch tethering on and check that it took.
fn turn_on(adb_path: &Path, serial: &str) -> bool {
    if tethering(adb_path, serial) {
        return true;
    }
    // The connection drops as the USB function changes, so the status of this
    // command says nothing; look at the result instead.
    let _ = adb(
        adb_path,
        &["-s", serial, "shell", "svc", "usb", "setFunctions", "rndis"],
    );
    (0..10).any(|_| {
        std::thread::sleep(Duration::from_secs(1));
        tethering(adb_path, serial)
    })
}

/// `None` if the question was closed or couldn't be shown.
fn ask(model: &str) -> Option<bool> {
    // -I: nothing in the current folder or environment is imported.
    let status = Command::new("python3")
        .args(["-I", "-c", ASK_WINDOW, model])
        .status()
        .ok()?;
    match status.code()? {
        10 => Some(true),
        11 => Some(false),
        _ => None,
    }
}

/// A line in the tray's log, so that "nothing happened" can be looked into.
fn log(line: &str) {
    use std::io::Write;
    if let Some(path) = crate::log_path()
        && let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
    {
        let _ = writeln!(f, "tether: {line}");
    }
}

/// Handle a tablet that was just plugged in. A message if it went wrong.
fn plugged_in(adb_path: &Path, config: &Path, device: &Device) -> Option<String> {
    let yes = match choice(config, &device.serial) {
        Some(yes) => yes,
        None => {
            // Only tablets set up for Setu are asked about.
            let app = adb(
                adb_path,
                &["-s", &device.serial, "shell", "pm", "path", APP],
            )?;
            if !app.contains("package:") {
                return None;
            }
            let yes = ask(&device.model)?;
            if let Err(e) = remember(config, &device.serial, &device.model, yes) {
                eprintln!("setu-tray: could not remember the answer: {e}");
            }
            yes
        }
    };
    if !yes {
        return None;
    }
    let on = turn_on(adb_path, &device.serial);
    log(&format!(
        "{} plugged in; tethering {}",
        device.model,
        if on {
            "is on"
        } else {
            "could not be turned on"
        }
    ));
    (!on).then(|| {
        format!(
            "Could not turn on tethering on {}. Turn it on in its settings.",
            device.model
        )
    })
}

/// Watch for tablets for as long as the tray runs. `report` gets problems.
pub fn watch(config: PathBuf, report: impl Fn(String)) {
    let mut seen = Seen::default();
    loop {
        std::thread::sleep(POLL);
        if !enabled(&config) {
            // Switching it back on treats what is plugged in as new.
            seen = Seen::default();
            continue;
        }
        let Some(adb_path) = find_adb() else { continue };
        let Some(list) = adb(&adb_path, &["devices", "-l"]) else {
            continue;
        };
        for device in parse_devices(&list) {
            if seen.arrived(&device.serial, Instant::now()) {
                if let Some(problem) = plugged_in(&adb_path, &config, &device) {
                    report(problem);
                }
                // The question may have been open for a long time.
                seen.arrived(&device.serial, Instant::now());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_approved_usb_devices_are_listed() {
        let text = "List of devices attached\n\
            AAA device usb:1-3 product:x model:SM_X610 device:y transport_id:1\n\
            BBB unauthorized usb:1-4 transport_id:2\n\
            192.168.1.5:5555 device product:x model:Phone transport_id:3\n\
            emulator-5554 device product:sdk model:sdk transport_id:4\n";
        assert_eq!(
            parse_devices(text),
            [Device {
                serial: "AAA".into(),
                model: "SM X610".into()
            }]
        );
    }

    #[test]
    fn a_reconnect_is_not_a_plug_in() {
        let mut seen = Seen::default();
        let t = Instant::now();
        assert!(seen.arrived("a", t));
        assert!(!seen.arrived("a", t + POLL));
        // The reconnect when the USB function changes.
        assert!(!seen.arrived("a", t + POLL + Duration::from_millis(2000)));
        // Unplugged and straight back in.
        assert!(seen.arrived("a", t + POLL + Duration::from_millis(6300)));
        assert!(seen.arrived("b", t));
    }

    #[test]
    fn answers_are_remembered_per_tablet() {
        let c = std::env::temp_dir().join(format!("setu-tether-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&c);
        assert!(enabled(&c));
        assert_eq!(choice(&c, "a"), None);
        remember(&c, "a", "Tab", true).unwrap();
        remember(&c, "b", "Phone", false).unwrap();
        assert_eq!(choice(&c, "a"), Some(true));
        assert_eq!(choice(&c, "b"), Some(false));
        remember(&c, "a", "Tab", false).unwrap();
        assert_eq!(choice(&c, "a"), Some(false));
        forget(&c).unwrap();
        forget(&c).unwrap();
        assert_eq!(choice(&c, "a"), None);
        set_enabled(&c, false).unwrap();
        assert!(!enabled(&c));
        set_enabled(&c, true).unwrap();
        assert!(enabled(&c));
        let _ = std::fs::remove_dir_all(&c);
    }
}
