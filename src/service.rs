//! Background service (`--service`): runs the local fail-closed proxy and auto-patch watchdog.

use std::fs;
use std::thread;
use std::time::Duration;

use crate::config::Config;
use crate::macos;
use crate::patch;
use crate::paths;
use crate::proxy;

const WATCHDOG_INTERVAL: Duration = Duration::from_secs(15);

fn sync_ide_marker(enabled: bool) {
    let marker = paths::ide_marker_path();
    if enabled {
        if let Some(dir) = marker.parent() {
            let _ = fs::create_dir_all(dir);
        }
        if !marker.exists() {
            let _ = fs::write(&marker, "1\n");
        }
    } else if marker.exists() {
        let _ = fs::remove_file(&marker);
    }
}

fn watchdog_loop() {
    loop {
        let cfg = Config::load();
        if cfg.enabled {
            sync_ide_marker(true);
            if proxy::listener_answers() {
                let url = proxy::proxy_url();
                if macos::getenv(patch::PROXY_VAR_NEW).as_deref() != Some(url.as_str()) {
                    let _ = macos::persist_env(patch::PROXY_VAR_NEW, &url);
                }
            }
            if cfg.auto_patch {
                let stats = patch::apply_all(&cfg, true, cfg.patch_ineligible, false);
                if stats.binaries_changed > 0 || stats.ide_changed > 0 {
                    paths::log_line(&format!(
                        "автопатч: обновлено бинарников={}, IDE={}",
                        stats.binaries_changed, stats.ide_changed
                    ));
                }
                for err in stats.errors {
                    paths::log_line(&format!("автопатч ошибка: {err}"));
                }
            }
        } else {
            sync_ide_marker(false);
        }
        thread::sleep(WATCHDOG_INTERVAL);
    }
}

pub fn run() -> Result<(), String> {
    paths::log_line("служба Antigravity Proxy запущена");
    thread::spawn(watchdog_loop);
    proxy::run()
}
