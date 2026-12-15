//! Binary patching (same-length literals + Mach-O ad-hoc re-sign) and IDE JS bootstrap for macOS.

use std::collections::HashSet;
use std::fs::{self, File};
use std::io::Read;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

use crate::config::Config;
use crate::macos;

pub const PROXY_VAR_ORIG: &[u8; 11] = b"https_proxy";
pub const PROXY_VAR_NEW: &str = "AG_LS_PROXY";

const INELIGIBLE_ORIG: &[u8; 10] = b"ineligible";
const INELIGIBLE_NEW: &[u8; 10] = b"inexigible";

const TEMP_SUFFIX: &str = ".agtmp";
const BOOTSTRAP: &str = include_str!("ide_bootstrap.js");
const BOOTSTRAP_START: &str = "/* Antigravity Proxy IDE bootstrap (macOS) */";
const BOOTSTRAP_END: &str = "/* End Antigravity Proxy IDE bootstrap */";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FlagState {
    Patched,
    Original,
    Missing,
}

#[derive(Debug, Clone)]
pub struct BinaryInspection {
    pub path: PathBuf,
    pub proxy_var: FlagState,
    pub ineligible: FlagState,
}

#[derive(Debug, Clone)]
pub struct InstallInfo {
    pub root: PathBuf,
    pub label: &'static str,
    pub binaries: Vec<BinaryInspection>,
    pub has_ide_main_js: bool,
    pub ide_bootstrap_installed: bool,
}

#[derive(Debug, Clone)]
pub struct ApplyStats {
    pub binaries_changed: usize,
    pub binaries_ok: usize,
    pub ide_changed: usize,
    pub errors: Vec<String>,
}

const VSCODE_EXTENSION_DIRS: [&str; 5] = [
    ".vscode",
    ".vscode-insiders",
    ".vscode-oss",
    ".cursor",
    ".windsurf",
];

fn vscode_extension_installed() -> bool {
    let home = macos::home();
    if home.as_os_str().is_empty() {
        return false;
    }
    VSCODE_EXTENSION_DIRS.iter().any(|d| {
        fs::read_dir(home.join(d).join("extensions"))
            .map(|entries| {
                entries.flatten().any(|e| {
                    e.file_name()
                        .to_string_lossy()
                        .to_ascii_lowercase()
                        .starts_with("google.google-antigravity-")
                })
            })
            .unwrap_or(false)
    })
}

fn is_gemini_bin(install: &Path) -> bool {
    install.file_name().is_some_and(|n| n == "bin")
        && install
            .parent()
            .and_then(|p| p.file_name())
            .is_some_and(|n| n == ".gemini")
}

pub fn install_label(install: &Path) -> &'static str {
    if is_gemini_bin(install) && vscode_extension_installed() {
        "Antigravity для VS Code"
    } else if install.join("agy").is_file() {
        "Antigravity CLI"
    } else if macos::resources_dir(install)
        .join("app")
        .join("out")
        .join("main.js")
        .is_file()
    {
        "Antigravity IDE"
    } else {
        "Antigravity 2.0"
    }
}

fn is_install_root(path: &Path) -> bool {
    if !path.is_dir() {
        return false;
    }
    let resources = macos::resources_dir(path);
    if resources.is_dir()
        && (resources.join("app.asar").exists()
            || resources.join("app").exists()
            || resources.join("bin").exists())
    {
        return true;
    }
    if path.join("agy").is_file() {
        return true;
    }
    false
}

pub fn discover_installs(manual_paths: &[PathBuf]) -> Vec<PathBuf> {
    let mut candidates = macos::app_bundles();
    let home = macos::home();
    if !home.as_os_str().is_empty() {
        for rel in [
            ".gemini/bin",
            ".local/bin",
            ".agy/bin",
            ".agy",
            ".local/share/agy/bin",
        ] {
            candidates.push(home.join(rel));
        }
    }
    candidates.push(PathBuf::from("/usr/local/bin"));
    for p in manual_paths {
        if p.file_name().is_some_and(|n| n == "Contents") {
            candidates.push(p.clone());
        } else if p.join("Contents").is_dir() {
            candidates.push(p.join("Contents"));
        } else {
            candidates.push(p.clone());
        }
    }

    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for c in candidates {
        if !is_install_root(&c) {
            continue;
        }
        let canon = fs::canonicalize(&c).unwrap_or(c);
        if seen.insert(canon.clone()) {
            out.push(canon);
        }
    }
    out
}

pub fn binary_targets(inst: &Path) -> Vec<PathBuf> {
    let resources = macos::resources_dir(inst);
    let resources_bin = resources.join("bin");
    let ext_bin = resources
        .join("app")
        .join("extensions")
        .join("antigravity")
        .join("bin");

    let mut targets: Vec<PathBuf> = vec![inst.join("agy"), resources_bin.join("language_server")];

    for dir in [&ext_bin, &resources_bin] {
        if let Ok(entries) = fs::read_dir(dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                let is_ls = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with("language_server") && !n.ends_with(TEMP_SUFFIX));
                if is_ls && path.is_file() && !targets.contains(&path) {
                    targets.push(path);
                }
            }
        }
    }

    if resources
        .join("app")
        .join("extensions")
        .join("agy")
        .is_dir()
    {
        let home = macos::home();
        if !home.as_os_str().is_empty() {
            targets.push(home.join(".gemini").join("bin").join("agy"));
        }
    }

    targets.retain(|p| p.is_file());
    let mut seen = HashSet::new();
    targets
        .into_iter()
        .map(|p| fs::canonicalize(&p).unwrap_or(p))
        .filter(|p| seen.insert(p.clone()))
        .collect()
}

pub fn ide_main_js_path(inst: &Path) -> Option<PathBuf> {
    let main_js = macos::resources_dir(inst)
        .join("app")
        .join("out")
        .join("main.js");
    main_js.is_file().then_some(main_js)
}

fn contains_subslice(data: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() {
        return true;
    }
    if data.len() < needle.len() {
        return false;
    }
    let first = needle[0];
    let last = data.len() - needle.len();
    let mut i = 0;
    while i <= last {
        match data[i..=last].iter().position(|b| *b == first) {
            Some(off) => {
                let pos = i + off;
                if &data[pos..pos + needle.len()] == needle {
                    return true;
                }
                i = pos + 1;
            }
            None => return false,
        }
    }
    false
}

fn inspect_file_flags(path: &Path) -> Result<(bool, bool, bool, bool), String> {
    let mut file = File::open(path).map_err(|e| e.to_string())?;
    let mut buf = vec![0u8; 1024 * 1024];
    let overlap = PROXY_VAR_ORIG.len().max(INELIGIBLE_ORIG.len()) - 1;
    let mut carry = 0usize;

    let mut has_proxy_orig = false;
    let mut has_proxy_new = false;
    let mut has_inelig_orig = false;
    let mut has_inelig_new = false;

    loop {
        let n = file
            .read(&mut buf[carry..])
            .map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        let total = carry + n;
        let window = &buf[..total];
        if !has_proxy_orig && contains_subslice(window, PROXY_VAR_ORIG) {
            has_proxy_orig = true;
        }
        if !has_proxy_new && contains_subslice(window, PROXY_VAR_NEW.as_bytes()) {
            has_proxy_new = true;
        }
        if !has_inelig_orig && contains_subslice(window, INELIGIBLE_ORIG) {
            has_inelig_orig = true;
        }
        if !has_inelig_new && contains_subslice(window, INELIGIBLE_NEW) {
            has_inelig_new = true;
        }
        if has_proxy_orig && has_proxy_new && has_inelig_orig && has_inelig_new {
            break;
        }
        carry = total.min(overlap);
        if carry > 0 {
            buf.copy_within(total - carry..total, 0);
        }
    }
    Ok((has_proxy_orig, has_proxy_new, has_inelig_orig, has_inelig_new))
}

pub fn inspect_binary(path: &Path) -> BinaryInspection {
    match inspect_file_flags(path) {
        Ok((p_orig, p_new, i_orig, i_new)) => BinaryInspection {
            path: path.to_path_buf(),
            proxy_var: if p_new {
                FlagState::Patched
            } else if p_orig {
                FlagState::Original
            } else {
                FlagState::Missing
            },
            ineligible: if i_new {
                FlagState::Patched
            } else if i_orig {
                FlagState::Original
            } else {
                FlagState::Missing
            },
        },
        Err(_) => BinaryInspection {
            path: path.to_path_buf(),
            proxy_var: FlagState::Missing,
            ineligible: FlagState::Missing,
        },
    }
}

fn replace_all(data: &mut [u8], from: &[u8], to: &[u8]) -> usize {
    debug_assert_eq!(from.len(), to.len());
    if data.len() < from.len() {
        return 0;
    }
    let mut count = 0;
    let mut i = 0;
    while i + from.len() <= data.len() {
        if &data[i..i + from.len()] == from {
            data[i..i + to.len()].copy_from_slice(to);
            count += 1;
            i += from.len();
        } else {
            i += 1;
        }
    }
    count
}

fn write_atomic_binary(bin_path: &Path, data: &[u8]) -> Result<(), String> {
    let tmp = bin_path.with_extension(format!("{}{}", std::process::id(), TEMP_SUFFIX));
    if let Err(e) = fs::write(&tmp, data) {
        let _ = fs::remove_file(&tmp);
        return Err(macos::app_management_hint(bin_path, &e.to_string()));
    }
    let mode = fs::metadata(bin_path)
        .map(|m| m.permissions().mode())
        .unwrap_or(0o755);
    let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(mode));
    if macos::is_macho(data) {
        if let Err(e) = macos::resign(&tmp) {
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }
        macos::strip_quarantine(&tmp);
    }
    match fs::rename(&tmp, bin_path) {
        Ok(()) => {
            if let Some(app) = macos::bundle_of(bin_path) {
                macos::strip_quarantine(&app);
            }
            Ok(())
        }
        Err(e) => {
            let _ = fs::remove_file(&tmp);
            Err(macos::app_management_hint(bin_path, &e.to_string()))
        }
    }
}

/// Applies the desired state for `https_proxy -> AG_LS_PROXY` and `ineligible -> inexigible`
/// in a single pass. Returns `Ok(true)` if the binary was modified on disk.
pub fn apply_binary_state(
    bin_path: &Path,
    want_proxy_var: bool,
    want_ineligible: bool,
    kill_running: bool,
) -> Result<bool, String> {
    let mut data = fs::read(bin_path).map_err(|e| format!("{}: {e}", bin_path.display()))?;

    let proxy_changes = if want_proxy_var {
        replace_all(&mut data, PROXY_VAR_ORIG, PROXY_VAR_NEW.as_bytes())
    } else {
        replace_all(&mut data, PROXY_VAR_NEW.as_bytes(), PROXY_VAR_ORIG)
    };

    let inelig_changes = if want_ineligible {
        replace_all(&mut data, INELIGIBLE_ORIG, INELIGIBLE_NEW)
    } else {
        replace_all(&mut data, INELIGIBLE_NEW, INELIGIBLE_ORIG)
    };

    if proxy_changes == 0 && inelig_changes == 0 {
        return Ok(false);
    }

    if kill_running {
        macos::kill_processes(Some(bin_path), &[]);
        thread::sleep(Duration::from_millis(300));
    }

    write_atomic_binary(bin_path, &data)?;
    Ok(true)
}

fn write_atomic_text(path: &Path, content: &str) -> Result<(), String> {
    let tmp = path.with_extension(format!("{}{}", std::process::id(), TEMP_SUFFIX));
    if let Err(e) = fs::write(&tmp, content) {
        let _ = fs::remove_file(&tmp);
        return Err(macos::app_management_hint(path, &e.to_string()));
    }
    match fs::rename(&tmp, path) {
        Ok(()) => Ok(()),
        Err(e) => {
            let _ = fs::remove_file(&tmp);
            Err(macos::app_management_hint(path, &e.to_string()))
        }
    }
}

fn backup_once(target: &Path) {
    let bak = macos::backup_path(target);
    if bak.exists() {
        return;
    }
    if let Some(parent) = bak.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let _ = fs::copy(target, &bak);
}

fn strip_bootstrap(source: &str) -> Result<(&str, bool), String> {
    if !source.starts_with(BOOTSTRAP_START) {
        return Ok((source, false));
    }
    let (_, after) = source
        .split_once(BOOTSTRAP_END)
        .ok_or_else(|| "не удалось разобрать блок bootstrap в main.js".to_string())?;
    let clean = after
        .strip_prefix("\r\n")
        .or_else(|| after.strip_prefix('\n'))
        .unwrap_or(after);
    Ok((clean, true))
}

pub fn has_ide_bootstrap(main_js: &Path) -> bool {
    fs::read_to_string(main_js).is_ok_and(|s| s.starts_with(BOOTSTRAP_START))
}

pub fn install_ide_bootstrap(main_js: &Path) -> Result<bool, String> {
    let content =
        fs::read_to_string(main_js).map_err(|e| format!("{}: {e}", main_js.display()))?;
    if content.starts_with(BOOTSTRAP) {
        return Ok(false);
    }
    backup_once(main_js);
    let (clean, _) = strip_bootstrap(&content)?;
    let updated = format!("{BOOTSTRAP}{clean}");
    write_atomic_text(main_js, &updated)?;
    if let Some(app) = macos::bundle_of(main_js) {
        macos::strip_quarantine(&app);
    }
    Ok(true)
}

pub fn remove_ide_bootstrap(main_js: &Path) -> Result<bool, String> {
    let bak = macos::backup_path(main_js);
    if bak.exists() {
        let data = fs::read(&bak).map_err(|e| format!("не прочитать бэкап: {e}"))?;
        let text = String::from_utf8_lossy(&data).into_owned();
        write_atomic_text(main_js, &text)?;
        let _ = fs::remove_file(&bak);
        return Ok(true);
    }
    let content =
        fs::read_to_string(main_js).map_err(|e| format!("{}: {e}", main_js.display()))?;
    let (clean, had) = strip_bootstrap(&content)?;
    if !had {
        return Ok(false);
    }
    write_atomic_text(main_js, clean)?;
    Ok(true)
}

pub fn inspect_all(cfg: &Config) -> Vec<InstallInfo> {
    discover_installs(&cfg.manual_paths)
        .into_iter()
        .map(|root| {
            let label = install_label(&root);
            let binaries = binary_targets(&root)
                .into_iter()
                .map(|b| inspect_binary(&b))
                .collect();
            let main_js = ide_main_js_path(&root);
            let has_ide_main_js = main_js.is_some();
            let ide_bootstrap_installed = main_js.as_deref().is_some_and(has_ide_bootstrap);
            InstallInfo {
                root,
                label,
                binaries,
                has_ide_main_js,
                ide_bootstrap_installed,
            }
        })
        .collect()
}

pub fn apply_all(
    cfg: &Config,
    want_proxy: bool,
    want_ineligible: bool,
    kill_running: bool,
) -> ApplyStats {
    let mut stats = ApplyStats {
        binaries_changed: 0,
        binaries_ok: 0,
        ide_changed: 0,
        errors: Vec::new(),
    };
    let mut seen_bins = HashSet::new();
    for root in discover_installs(&cfg.manual_paths) {
        for bin in binary_targets(&root) {
            if !seen_bins.insert(bin.clone()) {
                continue;
            }
            match apply_binary_state(&bin, want_proxy, want_ineligible, kill_running) {
                Ok(changed) => {
                    stats.binaries_ok += 1;
                    if changed {
                        stats.binaries_changed += 1;
                    }
                }
                Err(e) => stats.errors.push(format!("{}: {e}", bin.display())),
            }
        }
        if let Some(main_js) = ide_main_js_path(&root) {
            let res = if want_proxy {
                install_ide_bootstrap(&main_js)
            } else {
                remove_ide_bootstrap(&main_js)
            };
            match res {
                Ok(true) => stats.ide_changed += 1,
                Ok(false) => {}
                Err(e) => stats.errors.push(format!("{}: {e}", main_js.display())),
            }
        }
    }
    stats
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_length_binary_replacements_round_trip() {
        let mut blob = b"prefix https_proxy suffix ineligible end".to_vec();
        assert_eq!(
            replace_all(&mut blob, PROXY_VAR_ORIG, PROXY_VAR_NEW.as_bytes()),
            1
        );
        assert_eq!(replace_all(&mut blob, INELIGIBLE_ORIG, INELIGIBLE_NEW), 1);
        assert_eq!(blob, b"prefix AG_LS_PROXY suffix inexigible end");

        assert_eq!(
            replace_all(&mut blob, PROXY_VAR_NEW.as_bytes(), PROXY_VAR_ORIG),
            1
        );
        assert_eq!(replace_all(&mut blob, INELIGIBLE_NEW, INELIGIBLE_ORIG), 1);
        assert_eq!(blob, b"prefix https_proxy suffix ineligible end");
    }
}
