//! Persistent user configuration stored with 0600 permissions.

use serde::{Deserialize, Serialize};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ThemeMode {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub upstream: Option<String>,
    pub enabled: bool,
    pub patch_ineligible: bool,
    pub auto_patch: bool,
    pub theme: ThemeMode,
    pub manual_paths: Vec<PathBuf>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            upstream: None,
            enabled: false,
            patch_ineligible: false,
            auto_patch: true,
            theme: ThemeMode::System,
            manual_paths: Vec::new(),
        }
    }
}

impl Config {
    pub fn load() -> Self {
        let path = crate::paths::config_path();
        let Ok(raw) = fs::read_to_string(&path) else {
            return Self::default();
        };
        serde_json::from_str(&raw).unwrap_or_default()
    }

    pub fn save(&self) -> Result<(), String> {
        let path = crate::paths::config_path();
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir).map_err(|e| format!("не создать {}: {e}", dir.display()))?;
        }
        let body = serde_json::to_string_pretty(self)
            .map_err(|e| format!("сериализация конфигурации: {e}"))?;
        let tmp = path.with_extension(format!("json.{}.tmp", std::process::id()));
        fs::write(&tmp, body).map_err(|e| format!("не записать {}: {e}", tmp.display()))?;
        let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
        if let Err(e) = fs::rename(&tmp, &path) {
            let _ = fs::remove_file(&tmp);
            return Err(format!("не сохранить {}: {e}", path.display()));
        }
        let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o600));
        Ok(())
    }
}
