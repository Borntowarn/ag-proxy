//! Launches Antigravity.app / Antigravity IDE.app with strict proxy & DNS-leak-prevention flags,
//! and creates the optional `~/Applications/Antigravity (Proxied).app` bundle.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use crate::config::Config;
use crate::macos;
use crate::patch;
use crate::proxy;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaunchTarget {
    Desktop,
    Ide,
}

impl LaunchTarget {
    pub fn label(self) -> &'static str {
        match self {
            Self::Desktop => "Antigravity 2.0",
            Self::Ide => "Antigravity IDE",
        }
    }
}

pub fn find_bundle_executable(contents: &Path, default_name: &str) -> Option<PathBuf> {
    let plist_path = contents.join("Info.plist");
    if let Ok(plist) = fs::read_to_string(&plist_path) {
        if let Some(idx) = plist.find("<key>CFBundleExecutable</key>") {
            let rest = &plist[idx..];
            if let (Some(s), Some(e)) = (rest.find("<string>"), rest.find("</string>")) {
                if e > s + 8 {
                    let name = rest[s + 8..e].trim();
                    let candidate = contents.join("MacOS").join(name);
                    if candidate.is_file() {
                        return Some(candidate);
                    }
                }
            }
        }
    }
    let fallback = contents.join("MacOS").join(default_name);
    fallback.is_file().then_some(fallback)
}

pub fn find_target_contents(target: LaunchTarget, cfg: &Config) -> Option<PathBuf> {
    let wanted_label = target.label();
    patch::discover_installs(&cfg.manual_paths)
        .into_iter()
        .find(|root| root.file_name().is_some_and(|n| n == "Contents") && patch::install_label(root) == wanted_label)
}

pub fn launch_app(target: LaunchTarget, cfg: &Config) -> Result<(), String> {
    if cfg.upstream.as_deref().is_none_or(|s| s.trim().is_empty()) {
        return Err("сначала укажите и сохраните апстрим-прокси".to_string());
    }
    if !proxy::listener_answers() && proxy::wait_for_listener(Duration::from_secs(2)).is_none() {
        return Err("локальный прокси не запущен (включите службу перед запуском)".to_string());
    }

    let contents = find_target_contents(target, cfg)
        .ok_or_else(|| format!("{} не найден на диске", target.label()))?;
    let default_exe = match target {
        LaunchTarget::Desktop => "Antigravity",
        LaunchTarget::Ide => "Electron",
    };
    let exe = find_bundle_executable(&contents, default_exe)
        .ok_or_else(|| format!("не найден исполняемый файл в {}", contents.display()))?;

    let proxy_url = proxy::proxy_url();
    let mut cmd = Command::new(&exe);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    for var in [
        "HTTP_PROXY",
        "HTTPS_PROXY",
        "ALL_PROXY",
        "http_proxy",
        "https_proxy",
        "all_proxy",
        patch::PROXY_VAR_NEW,
    ] {
        cmd.env(var, &proxy_url);
    }
    for var in ["NO_PROXY", "no_proxy"] {
        cmd.env(var, "localhost,127.0.0.1,::1");
    }
    cmd.env("NODE_USE_ENV_PROXY", "1");

    cmd.arg(format!("--proxy-server={proxy_url}"))
        .arg("--disable-quic")
        .arg("--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE localhost, EXCLUDE 127.0.0.1");

    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }

    cmd.spawn()
        .map(|_| ())
        .map_err(|e| format!("не удалось запустить {}: {e}", target.label()))
}

pub fn proxied_launcher_app_path() -> PathBuf {
    macos::home()
        .join("Applications")
        .join("Antigravity (Proxied).app")
}

pub fn launcher_app_installed() -> bool {
    proxied_launcher_app_path()
        .join("Contents/MacOS/launch")
        .is_file()
}

pub fn install_proxied_launcher_app() -> Result<PathBuf, String> {
    let self_exe = std::env::current_exe().map_err(|e| format!("нет пути к exe: {e}"))?;
    let app = proxied_launcher_app_path();
    let contents = app.join("Contents");
    let macos_dir = contents.join("MacOS");
    let res_dir = contents.join("Resources");
    fs::create_dir_all(&macos_dir).map_err(|e| format!("не создать {}: {e}", macos_dir.display()))?;
    fs::create_dir_all(&res_dir).map_err(|e| format!("не создать {}: {e}", res_dir.display()))?;

    let mut icon_key = String::new();
    let cfg = Config::load();
    if let Some(ag_contents) = find_target_contents(LaunchTarget::Desktop, &cfg) {
        let ag_res = macos::resources_dir(&ag_contents);
        let src_icon = ["icon.icns", "Antigravity.icns"]
            .into_iter()
            .map(|n| ag_res.join(n))
            .find(|p| p.is_file());
        if let Some(src) = src_icon {
            if fs::copy(&src, res_dir.join("AppIcon.icns")).is_ok() {
                icon_key = "  <key>CFBundleIconFile</key>\n  <string>AppIcon</string>\n".to_string();
            }
        }
    }

    let plist = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \
         \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\">\n<dict>\n\
           <key>CFBundleExecutable</key>\n  <string>launch</string>\n\
           <key>CFBundleIdentifier</key>\n  <string>com.agproxy.launcher</string>\n\
           <key>CFBundleName</key>\n  <string>Antigravity (Proxied)</string>\n\
           <key>CFBundleDisplayName</key>\n  <string>Antigravity (Proxied)</string>\n\
           <key>CFBundlePackageType</key>\n  <string>APPL</string>\n\
           <key>CFBundleVersion</key>\n  <string>1.0</string>\n\
         {icon_key}</dict>\n</plist>\n"
    );
    fs::write(contents.join("Info.plist"), plist)
        .map_err(|e| format!("не записать Info.plist: {e}"))?;

    let escaped_exe = self_exe.display().to_string().replace('\'', "'\\''");
    let script = format!(
        "#!/bin/sh\n\
         ERR=$('{escaped_exe}' launch desktop 2>&1)\n\
         RC=$?\n\
         if [ \"$RC\" -ne 0 ]; then\n\
           /usr/bin/osascript -e 'on run argv' -e 'display alert \"Antigravity (Proxied)\" message (item 1 of argv) as critical' -e 'end run' \"$ERR\" >/dev/null 2>&1 || true\n\
           exit \"$RC\"\n\
         fi\n"
    );
    let launcher_script = macos_dir.join("launch");
    fs::write(&launcher_script, script)
        .map_err(|e| format!("не записать скрипт лаунчера: {e}"))?;
    fs::set_permissions(&launcher_script, fs::Permissions::from_mode(0o755))
        .map_err(|e| format!("chmod лаунчера: {e}"))?;
    macos::strip_quarantine(&app);
    let _ = macos::resign(&app);

    Ok(app)
}
