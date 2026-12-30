//! Append-only debug log for hit testing and the Chromium bridge.
//!
//! The Windows GUI build has no console, so diagnostics go to a file:
//! `%LOCALAPPDATA%\\uni-recorder\\debug.log` on Windows, and
//! `$XDG_DATA_HOME/uni-recorder/debug.log` elsewhere.

use std::fs::OpenOptions;
use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::SystemTime;

static LOCK: Mutex<()> = Mutex::new(());

pub fn path() -> PathBuf {
    dirs::data_local_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("uni-recorder")
        .join("debug.log")
}

pub fn write(message: impl AsRef<str>) {
    let _guard = LOCK.lock();
    let path = path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let Ok(mut file) = OpenOptions::new().create(true).append(true).open(&path) else {
        return;
    };
    let stamp = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let _ = writeln!(file, "{stamp} {}", message.as_ref());
}
