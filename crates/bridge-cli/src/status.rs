//! Status file for `setu-tray` (or anything else that wants a look):
//! `$XDG_RUNTIME_DIR/setu/status.json`, rewritten about once a second while
//! setu runs and removed when it exits. A file whose `pid` no longer exists
//! (setu was killed) is stale and must be ignored by readers.

use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

static MODE: OnceLock<&'static str> = OnceLock::new();

/// `"start"` for `setu start` (which `setu stop` can end); anything else
/// is reported as `"stream"`.
pub fn set_mode(mode: &'static str) {
    let _ = MODE.set(mode);
}

pub fn path() -> Option<PathBuf> {
    let dir = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from)?;
    Some(dir.join("setu").join("status.json"))
}

fn write_json(v: &Value) {
    // Best effort: a missing status file must never affect streaming.
    let Some(path) = path() else { return };
    let Some(dir) = path.parent() else { return };
    let _ = std::fs::create_dir_all(dir);
    let tmp = path.with_extension("tmp");
    if std::fs::write(&tmp, v.to_string()).is_ok() {
        let _ = std::fs::rename(&tmp, &path);
    }
}

fn base(state: &str) -> Value {
    json!({
        "pid": std::process::id(),
        "ts_ms": SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0),
        "mode": MODE.get().copied().unwrap_or("stream"),
        "state": state,
    })
}

/// `starting` (creating the display, picking the screen) or `waiting`
/// (listening, no tablet connected).
pub fn write_state(state: &str) {
    write_json(&base(state));
}

/// A tablet is connected; `stats` is the per-second metrics report.
pub fn write_streaming(device: &str, stats: &Value) {
    let mut v = base("streaming");
    v["device"] = json!(device);
    v["stats"] = stats.clone();
    write_json(&v);
}

/// Removes the status file when dropped (normal exit, `?`, Ctrl+C).
pub struct Guard;

impl Drop for Guard {
    fn drop(&mut self) {
        if let Some(p) = path() {
            let _ = std::fs::remove_file(p);
        }
    }
}
