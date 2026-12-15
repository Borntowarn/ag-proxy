//! Shared orchestration layer used by both the CLI and GUI.

use std::fs;
use std::path::PathBuf;
use std::time::Duration;

use crate::config::{Config, ThemeMode};
use crate::launcher::{self, LaunchTarget};
use crate::macos;
use crate::patch::{self, InstallInfo};
use crate::paths;
use crate::proxy;
use crate::upstream::{self, ProbeResult};

#[derive(Debug, Clone)]
pub struct StatusSnapshot {
    pub config: Config,
    pub upstream_masked: Option<String>,
    pub service_enabled: bool,
    pub service_running: bool,
    pub proxy_listening: bool,
    pub proxy_url: String,
    pub launchctl_env: Option<String>,
    pub launcher_app_exists: bool,
    pub installs: Vec<InstallInfo>,
    pub logs: Vec<String>,
}

pub fn collect_status() -> StatusSnapshot {
    let config = Config::load();
    let upstream_masked = config
        .upstream
        .as_deref()
        .and_then(|raw| upstream::parse(raw).ok())
        .map(|u| u.display_masked());
    let installs = patch::inspect_all(&config);
    StatusSnapshot {
        config,
        upstream_masked,
        service_enabled: macos::service_is_enabled(),
        service_running: macos::service_is_running(),
        proxy_listening: proxy::listener_answers(),
        proxy_url: proxy::proxy_url(),
        launchctl_env: macos::getenv(patch::PROXY_VAR_NEW),
        launcher_app_exists: launcher::launcher_app_installed(),
        installs,
        logs: paths::read_recent_logs(120),
    }
}

pub fn save_upstream(raw: &str) -> Result<String, String> {
    let parsed = upstream::parse(raw)?;
    let mut cfg = Config::load();
    cfg.upstream = Some(parsed.as_url());
    cfg.save()?;
    let masked = parsed.display_masked();
    paths::log_line(&format!("сохранён апстрим-прокси: {masked}"));
    Ok(masked)
}

pub fn clear_upstream() -> Result<(), String> {
    let mut cfg = Config::load();
    cfg.upstream = None;
    cfg.save()?;
    paths::log_line("апстрим-прокси очищен");
    Ok(())
}

pub fn test_upstream(override_url: Option<&str>) -> Result<(String, ProbeResult), String> {
    let raw = match override_url {
        Some(s) if !s.trim().is_empty() => s.to_string(),
        _ => Config::load()
            .upstream
            .ok_or_else(|| "апстрим-прокси не задан".to_string())?,
    };
    let parsed = upstream::parse(&raw)?;
    let masked = parsed.display_masked();
    let res = upstream::probe_proxy(&parsed)?;
    Ok((masked, res))
}

pub fn enable() -> Result<String, String> {
    let mut cfg = Config::load();
    let Some(raw) = cfg.upstream.as_deref() else {
        return Err("сначала укажите и сохраните апстрим-прокси".to_string());
    };
    let parsed = upstream::parse(raw)?;
    cfg.enabled = true;
    cfg.save()?;

    let marker = paths::ide_marker_path();
    if let Some(dir) = marker.parent() {
        let _ = fs::create_dir_all(dir);
    }
    fs::write(&marker, "1\n").map_err(|e| format!("не записать маркер IDE: {e}"))?;

    macos::enable_service()?;
    let port = proxy::wait_for_listener(Duration::from_secs(6))
        .ok_or_else(|| "служба запущена, но локальный прокси не открыл порт".to_string())?;
    let url = proxy::url_at(port);
    macos::persist_env(patch::PROXY_VAR_NEW, &url)?;

    let stats = patch::apply_all(&cfg, true, cfg.patch_ineligible, true);
    paths::log_line(&format!(
        "прокси включён ({url} -> {}), бинарников={}, изменено={}, IDE={}",
        parsed.display_masked(),
        stats.binaries_ok,
        stats.binaries_changed,
        stats.ide_changed
    ));
    if !stats.errors.is_empty() {
        return Err(stats.errors.join("; "));
    }
    Ok(format!(
        "Включено: {url} -> {} (бинарников готово: {})",
        parsed.display_masked(),
        stats.binaries_ok
    ))
}

pub fn disable() -> Result<String, String> {
    let mut cfg = Config::load();
    cfg.enabled = false;
    cfg.save()?;

    let _ = fs::remove_file(paths::ide_marker_path());
    macos::unpersist_env(patch::PROXY_VAR_NEW);
    macos::disable_service();

    let stats = patch::apply_all(&cfg, false, false, true);
    paths::log_line(&format!(
        "прокси выключен и откачен (откат бинарников={}, IDE={})",
        stats.binaries_changed, stats.ide_changed
    ));
    if !stats.errors.is_empty() {
        return Err(stats.errors.join("; "));
    }
    Ok("Прокси выключен, служба остановлена, патчи откатаны".to_string())
}

pub fn set_ineligible_patch(enabled: bool) -> Result<(), String> {
    let mut cfg = Config::load();
    cfg.patch_ineligible = enabled;
    cfg.save()?;
    if cfg.enabled {
        let stats = patch::apply_all(&cfg, true, enabled, true);
        if !stats.errors.is_empty() {
            return Err(stats.errors.join("; "));
        }
    }
    paths::log_line(&format!(
        "опциональный патч ineligible: {}",
        if enabled { "включён" } else { "выключен" }
    ));
    Ok(())
}

pub fn set_auto_patch(enabled: bool) -> Result<(), String> {
    let mut cfg = Config::load();
    cfg.auto_patch = enabled;
    cfg.save()?;
    paths::log_line(&format!(
        "автопатч после обновлений: {}",
        if enabled { "включён" } else { "выключен" }
    ));
    Ok(())
}

pub fn set_theme(theme: ThemeMode) -> Result<(), String> {
    let mut cfg = Config::load();
    cfg.theme = theme;
    cfg.save()
}

pub fn add_manual_path(path: PathBuf) -> Result<(), String> {
    let mut cfg = Config::load();
    if !cfg.manual_paths.contains(&path) {
        cfg.manual_paths.push(path);
        cfg.save()?;
    }
    Ok(())
}

pub fn patch_only(ineligible: Option<bool>) -> Result<String, String> {
    let cfg = Config::load();
    let want_inelig = ineligible.unwrap_or(cfg.patch_ineligible);
    let stats = patch::apply_all(&cfg, true, want_inelig, true);
    if !stats.errors.is_empty() {
        return Err(stats.errors.join("; "));
    }
    Ok(format!(
        "Патч применён: бинарников={}, изменено={}, IDE={}",
        stats.binaries_ok, stats.binaries_changed, stats.ide_changed
    ))
}

pub fn unpatch_only() -> Result<String, String> {
    let cfg = Config::load();
    let stats = patch::apply_all(&cfg, false, false, true);
    if !stats.errors.is_empty() {
        return Err(stats.errors.join("; "));
    }
    Ok(format!(
        "Патч откатан: бинарников={}, IDE={}",
        stats.binaries_changed, stats.ide_changed
    ))
}

pub fn launch(target: LaunchTarget) -> Result<(), String> {
    let cfg = Config::load();
    launcher::launch_app(target, &cfg)
}

pub fn install_launcher_app() -> Result<PathBuf, String> {
    let path = launcher::install_proxied_launcher_app()?;
    paths::log_line(&format!("создан ярлык {}", path.display()));
    Ok(path)
}
