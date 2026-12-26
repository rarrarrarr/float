//! float's own log, for what the programs' logs can't show: when it started and stopped
//! them. It's a few lines a day, so it only starts over when it gets big.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use windows_sys::Win32::System::SystemInformation::GetLocalTime;

const LARGEST_BYTES: u64 = 1024 * 1024;

static FILE: OnceLock<PathBuf> = OnceLock::new();

pub fn start(file: &Path) {
    if fs::metadata(file).is_ok_and(|data| data.len() > LARGEST_BYTES) {
        let _ = fs::remove_file(file);
    }
    let _ = FILE.set(file.to_owned());
    std::panic::set_hook(Box::new(|info| write(&format!("Crashed: {info}"))));
}

/// Trouble with the file mustn't stop anything else, so it's ignored.
pub fn write(text: &str) {
    let Some(file) = FILE.get() else { return };
    let mut now = unsafe { std::mem::zeroed() };
    unsafe { GetLocalTime(&mut now) };
    let line = format!(
        "{}-{:02}-{:02} {:02}:{:02}:{:02}.{:03} {text}\n",
        now.wYear, now.wMonth, now.wDay, now.wHour, now.wMinute, now.wSecond, now.wMilliseconds
    );
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(file) {
        let _ = file.write_all(line.as_bytes());
    }
}
