//! Application data directory paths and bounded file logging.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_LOG_BYTES: u64 = 256 * 1024;
static LOG_LOCK: Mutex<()> = Mutex::new(());

pub fn data_dir() -> PathBuf {
    if let Ok(custom) = std::env::var("AG_PROXY_DATA_DIR") {
        let trimmed = custom.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    crate::macos::application_support().join("AGProxy")
}

pub fn config_path() -> PathBuf {
    data_dir().join("config.json")
}

pub fn port_file() -> PathBuf {
    data_dir().join("proxy_port")
}

pub fn log_path() -> PathBuf {
    data_dir().join("proxy.log")
}

pub fn ide_marker_path() -> PathBuf {
    data_dir().join("ide-proxy-enabled")
}

pub fn backup_dir() -> PathBuf {
    data_dir().join("patch-backups")
}

pub fn service_dir() -> PathBuf {
    data_dir().join("service")
}

pub fn service_exe_path() -> PathBuf {
    service_dir().join("ag_proxy")
}

fn format_timestamp() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    let t = secs as libc::time_t;
    unsafe {
        libc::localtime_r(&t, &mut tm);
    }
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        tm.tm_year + 1900,
        tm.tm_mon + 1,
        tm.tm_mday,
        tm.tm_hour,
        tm.tm_min,
        tm.tm_sec
    )
}

pub fn log_line(msg: &str) {
    let Ok(_guard) = LOG_LOCK.lock() else {
        return;
    };
    let path = log_path();
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(meta) = fs::metadata(&path) {
        if meta.len() > MAX_LOG_BYTES {
            let rotated = path.with_extension("log.old");
            let _ = fs::rename(&path, rotated);
        }
    }
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(&path) {
        let _ = writeln!(file, "[{}] {}", format_timestamp(), msg);
    }
}

pub fn read_recent_logs(max_lines: usize) -> Vec<String> {
    let Ok(raw) = fs::read_to_string(log_path()) else {
        return Vec::new();
    };
    let lines: Vec<String> = raw.lines().map(|s| s.to_string()).collect();
    if lines.len() <= max_lines {
        lines
    } else {
        lines[lines.len() - max_lines..].to_vec()
    }
}
