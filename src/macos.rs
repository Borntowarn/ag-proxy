//! macOS platform primitives: Mach-O signing, bundle helpers, launchd agents, and environment.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub const SERVICE_LABEL: &str = "com.agproxy.service";
pub const ENV_LABEL: &str = "com.agproxy.env";
pub const SERVICE_FLAG: &str = "--service";

pub fn home() -> PathBuf {
    PathBuf::from(std::env::var("HOME").unwrap_or_default())
}

pub fn application_support() -> PathBuf {
    home().join("Library").join("Application Support")
}

pub fn resources_dir(inst: &Path) -> PathBuf {
    let upper = inst.join("Resources");
    if upper.is_dir() {
        upper
    } else {
        inst.join("resources")
    }
}

/// Every Antigravity bundle in `/Applications` and `~/Applications` as `<bundle>/Contents`.
pub fn app_bundles() -> Vec<PathBuf> {
    let mut out = Vec::new();
    for dir in [PathBuf::from("/Applications"), home().join("Applications")] {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().to_lowercase();
            if name.ends_with(".app")
                && name.contains("antigravity")
                && !name.contains("proxy")
                && !name.contains("proxied")
            {
                let contents = e.path().join("Contents");
                if contents.is_dir() {
                    out.push(contents);
                }
            }
        }
    }
    out
}

pub fn bundle_of(path: &Path) -> Option<PathBuf> {
    path.ancestors()
        .find(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("app")))
        .map(Path::to_path_buf)
}

pub fn is_macho(data: &[u8]) -> bool {
    matches!(
        data.get(..4),
        Some([0xcf, 0xfa, 0xed, 0xfe])
            | Some([0xce, 0xfa, 0xed, 0xfe])
            | Some([0xca, 0xfe, 0xba, 0xbe])
            | Some([0xca, 0xfe, 0xba, 0xbf])
    )
}

pub fn resign(path: &Path) -> Result<(), String> {
    let run = |preserve: bool| {
        let mut cmd = Command::new("/usr/bin/codesign");
        cmd.args(["--force", "--sign", "-"]);
        if preserve {
            cmd.arg("--preserve-metadata=identifier");
        }
        cmd.arg(path).stdout(Stdio::null()).output()
    };
    match run(true) {
        Ok(o) if o.status.success() => return Ok(()),
        _ => {}
    }
    match run(false) {
        Ok(o) if o.status.success() => Ok(()),
        Ok(o) => Err(format!(
            "codesign: {}",
            String::from_utf8_lossy(&o.stderr).trim()
        )),
        Err(e) => Err(format!("codesign не запустился: {e}")),
    }
}

pub fn strip_quarantine(path: &Path) {
    const XATTR_NOFOLLOW: libc::c_int = 0x0001;
    fn remove_one(p: &Path) {
        let Ok(c_path) = std::ffi::CString::new(p.as_os_str().as_encoded_bytes()) else {
            return;
        };
        let attr = c"com.apple.quarantine";
        unsafe {
            libc::removexattr(c_path.as_ptr(), attr.as_ptr(), XATTR_NOFOLLOW);
        }
    }
    remove_one(path);
    if path.is_dir() {
        let mut stack = vec![path.to_path_buf()];
        while let Some(dir) = stack.pop() {
            let Ok(entries) = fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let p = entry.path();
                remove_one(&p);
                if entry.file_type().is_ok_and(|ft| ft.is_dir()) {
                    stack.push(p);
                }
            }
        }
    }
}

/// External backup path in `~/Library/Application Support/AGProxy/patch-backups/`
/// so `.ag_backup` files are never written inside signed `.app` bundles.
pub fn backup_path(target: &Path) -> PathBuf {
    use sha2::{Digest, Sha256};
    let canonical = fs::canonicalize(target).unwrap_or_else(|_| target.to_path_buf());
    let digest = Sha256::digest(canonical.as_os_str().as_encoded_bytes());
    let mut name = String::with_capacity(64);
    for b in digest {
        name.push_str(&format!("{b:02x}"));
    }
    crate::paths::backup_dir().join(format!("{name}.ag_backup"))
}

pub fn kill_processes(exact_path: Option<&Path>, name_patterns: &[&str]) {
    const PROC_PIDTBSDINFO: libc::c_int = 3;
    const PROC_PIDPATHINFO_MAXSIZE: usize = 4096;

    #[repr(C)]
    struct ProcBsdInfo {
        pbi_flags: u32,
        pbi_status: u32,
        pbi_xstatus: u32,
        pbi_pid: u32,
        pbi_ppid: u32,
        _rest: [u8; 116],
    }

    extern "C" {
        fn proc_listallpids(buffer: *mut libc::c_void, buffersize: libc::c_int) -> libc::c_int;
        fn proc_pidpath(
            pid: libc::c_int,
            buffer: *mut libc::c_void,
            buffersize: u32,
        ) -> libc::c_int;
        fn proc_pidinfo(
            pid: libc::c_int,
            flavor: libc::c_int,
            arg: u64,
            buffer: *mut libc::c_void,
            buffersize: libc::c_int,
        ) -> libc::c_int;
    }

    fn pid_path(pid: libc::c_int) -> Option<PathBuf> {
        let mut buf = vec![0u8; PROC_PIDPATHINFO_MAXSIZE];
        let len = unsafe {
            proc_pidpath(
                pid,
                buf.as_mut_ptr().cast(),
                PROC_PIDPATHINFO_MAXSIZE as u32,
            )
        };
        if len <= 0 {
            return None;
        }
        buf.truncate(len as usize);
        Some(PathBuf::from(String::from_utf8_lossy(&buf).into_owned()))
    }

    fn parent_pid(pid: libc::c_int) -> Option<libc::c_int> {
        let mut info = std::mem::MaybeUninit::<ProcBsdInfo>::zeroed();
        let size = std::mem::size_of::<ProcBsdInfo>() as libc::c_int;
        let ret = unsafe {
            proc_pidinfo(
                pid,
                PROC_PIDTBSDINFO,
                0,
                info.as_mut_ptr().cast(),
                size,
            )
        };
        if ret < 20 {
            return None;
        }
        let info = unsafe { info.assume_init() };
        Some(info.pbi_ppid as libc::c_int)
    }

    let mut protected = std::collections::HashSet::new();
    let mut cur = unsafe { libc::getpid() };
    for _ in 0..64 {
        if cur <= 1 || !protected.insert(cur) {
            break;
        }
        let Some(ppid) = parent_pid(cur) else {
            break;
        };
        cur = ppid;
    }

    let needed = unsafe { proc_listallpids(std::ptr::null_mut(), 0) };
    if needed <= 0 {
        return;
    }
    let mut pids = vec![0i32; (needed as usize) + 64];
    let bytes = unsafe {
        proc_listallpids(
            pids.as_mut_ptr().cast(),
            (pids.len() * std::mem::size_of::<i32>()) as libc::c_int,
        )
    };
    if bytes <= 0 {
        return;
    }
    let count = (bytes as usize) / std::mem::size_of::<i32>();
    let target_canon = exact_path.map(|p| fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf()));

    let mut matched = Vec::new();
    for &pid in &pids[..count.min(pids.len())] {
        if pid <= 1 || protected.contains(&pid) {
            continue;
        }
        let Some(exe) = pid_path(pid) else {
            continue;
        };
        let is_match = if let Some(ref target) = target_canon {
            fs::canonicalize(&exe).unwrap_or_else(|_| exe.clone()) == *target
        } else {
            let s = exe.to_string_lossy();
            name_patterns.iter().any(|pat| s.contains(pat))
        };
        if is_match {
            matched.push((pid, exe));
        }
    }

    for (pid, _) in &matched {
        unsafe {
            libc::kill(*pid, libc::SIGTERM);
        }
    }
    if matched.is_empty() {
        return;
    }
    std::thread::sleep(std::time::Duration::from_millis(600));
    for (pid, exe) in &matched {
        if pid_path(*pid).as_ref() == Some(exe) {
            unsafe {
                libc::kill(*pid, libc::SIGKILL);
            }
        }
    }
}

pub fn app_management_hint(path: &Path, err: &str) -> String {
    if bundle_of(path).is_some()
        && (err.contains("Operation not permitted") || err.contains("os error 1)"))
    {
        format!(
            "{err}. macOS не дал изменить приложение: Системные настройки → \
             Конфиденциальность и безопасность → Управление приложениями → \
             включите терминал или Antigravity Proxy, затем повторите"
        )
    } else {
        err.to_string()
    }
}

// ---------------------------------------------------------------------------
// launchd
// ---------------------------------------------------------------------------

extern "C" {
    fn getuid() -> u32;
}

fn gui_domain() -> String {
    format!("gui/{}", unsafe { getuid() })
}

fn launchctl(args: &[&str]) -> Option<std::process::Output> {
    Command::new("/bin/launchctl")
        .args(args)
        .stdin(Stdio::null())
        .output()
        .ok()
}

pub fn agent_plist_path(label: &str) -> PathBuf {
    home()
        .join("Library")
        .join("LaunchAgents")
        .join(format!("{label}.plist"))
}

pub fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

pub fn agent_plist(
    label: &str,
    args: &[String],
    env: &[(&str, String)],
    keep_alive: bool,
) -> String {
    let mut s = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \
         \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\">\n<dict>\n",
    );
    s.push_str(&format!(
        "  <key>Label</key>\n  <string>{}</string>\n",
        xml_escape(label)
    ));
    s.push_str("  <key>ProgramArguments</key>\n  <array>\n");
    for a in args {
        s.push_str(&format!("    <string>{}</string>\n", xml_escape(a)));
    }
    s.push_str("  </array>\n");
    if !env.is_empty() {
        s.push_str("  <key>EnvironmentVariables</key>\n  <dict>\n");
        for (k, v) in env {
            s.push_str(&format!(
                "    <key>{}</key>\n    <string>{}</string>\n",
                xml_escape(k),
                xml_escape(v)
            ));
        }
        s.push_str("  </dict>\n");
    }
    s.push_str("  <key>RunAtLoad</key>\n  <true/>\n");
    if keep_alive {
        s.push_str("  <key>KeepAlive</key>\n  <true/>\n");
        s.push_str("  <key>ThrottleInterval</key>\n  <integer>5</integer>\n");
    }
    s.push_str("</dict>\n</plist>\n");
    s
}

pub fn agent_is_loaded(label: &str) -> bool {
    launchctl(&["print", &format!("{}/{label}", gui_domain())]).is_some_and(|o| o.status.success())
}

pub fn agent_is_running(label: &str) -> bool {
    launchctl(&["print", &format!("{}/{label}", gui_domain())]).is_some_and(|o| {
        o.status.success() && String::from_utf8_lossy(&o.stdout).contains("state = running")
    })
}

pub fn agent_install(label: &str, plist: &str) -> Result<bool, String> {
    let path = agent_plist_path(label);
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|e| format!("не создать {}: {e}", dir.display()))?;
    }
    let changed = fs::read_to_string(&path).map_or(true, |old| old != plist);
    if changed {
        fs::write(&path, plist).map_err(|e| format!("не записать {}: {e}", path.display()))?;
    }
    let loaded = agent_is_loaded(label);
    if changed && loaded {
        launchctl(&["bootout", &format!("{}/{label}", gui_domain())]);
    }
    if changed || !loaded {
        let p = path.display().to_string();
        let ok = launchctl(&["bootstrap", &gui_domain(), &p]).is_some_and(|o| o.status.success())
            || launchctl(&["load", "-w", &p]).is_some_and(|o| o.status.success());
        if !ok && !agent_is_loaded(label) {
            return Err(format!("launchd не загрузил {label}"));
        }
    }
    Ok(changed)
}

pub fn agent_restart(label: &str) -> bool {
    launchctl(&["kickstart", "-k", &format!("{}/{label}", gui_domain())])
        .is_some_and(|o| o.status.success())
}

pub fn agent_remove(label: &str) {
    launchctl(&["bootout", &format!("{}/{label}", gui_domain())]);
    let _ = fs::remove_file(agent_plist_path(label));
}

pub fn agent_exists(label: &str) -> bool {
    agent_plist_path(label).exists()
}

pub fn getenv(name: &str) -> Option<String> {
    let out = launchctl(&["getenv", name])?;
    let v = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (out.status.success() && !v.is_empty()).then_some(v)
}

pub fn setenv(name: &str, value: &str) -> bool {
    launchctl(&["setenv", name, value]).is_some_and(|o| o.status.success())
}

pub fn unsetenv(name: &str) -> bool {
    launchctl(&["unsetenv", name]).is_some_and(|o| o.status.success())
}

pub fn persist_env(name: &str, value: &str) -> Result<bool, String> {
    let plist = agent_plist(
        ENV_LABEL,
        &[
            "/bin/launchctl".to_string(),
            "setenv".to_string(),
            name.to_string(),
            value.to_string(),
        ],
        &[],
        false,
    );
    let changed = agent_install(ENV_LABEL, &plist)?;
    let live = getenv(name).as_deref() == Some(value);
    if !live && !setenv(name, value) {
        return Err(format!("launchctl setenv {name} не удался"));
    }
    Ok(changed || !live)
}

pub fn unpersist_env(name: &str) -> bool {
    let had_file = agent_exists(ENV_LABEL);
    if had_file {
        agent_remove(ENV_LABEL);
    }
    let had_live = getenv(name).is_some();
    if had_live {
        unsetenv(name);
    }
    had_file || had_live
}

fn same_contents(a: &Path, b: &Path) -> bool {
    match (fs::metadata(a), fs::metadata(b)) {
        (Ok(ma), Ok(mb)) if ma.len() == mb.len() => {}
        _ => return false,
    }
    match (fs::read(a), fs::read(b)) {
        (Ok(x), Ok(y)) => x == y,
        _ => false,
    }
}

pub fn install_service_binary() -> Result<bool, String> {
    let src = std::env::current_exe().map_err(|e| format!("нет пути к exe: {e}"))?;
    let dir = crate::paths::service_dir();
    let exe = crate::paths::service_exe_path();
    fs::create_dir_all(&dir).map_err(|e| format!("не создать {}: {e}", dir.display()))?;
    let replaced = src != exe && !same_contents(&src, &exe);
    if replaced {
        let fresh = dir.join(".ag_proxy.new");
        fs::copy(&src, &fresh).map_err(|e| format!("копия exe: {e}"))?;
        let _ = fs::set_permissions(&fresh, fs::Permissions::from_mode(0o755));
        strip_quarantine(&fresh);
        fs::rename(&fresh, &exe).map_err(|e| {
            let _ = fs::remove_file(&fresh);
            format!("замена exe: {e}")
        })?;
    }
    Ok(replaced)
}

pub fn enable_service() -> Result<(), String> {
    let replaced = install_service_binary()?;
    let data_dir = crate::paths::data_dir().display().to_string();
    let plist = agent_plist(
        SERVICE_LABEL,
        &[
            crate::paths::service_exe_path().display().to_string(),
            SERVICE_FLAG.to_string(),
        ],
        &[("AG_PROXY_DATA_DIR", data_dir)],
        true,
    );
    let changed = agent_install(SERVICE_LABEL, &plist)?;
    if replaced && !changed && !agent_restart(SERVICE_LABEL) {
        return Err("новая версия службы записана, но не перезапустилась (launchctl)".to_string());
    }
    Ok(())
}

pub fn disable_service() {
    agent_remove(SERVICE_LABEL);
    let _ = fs::remove_file(crate::paths::service_exe_path());
    let _ = fs::remove_dir(crate::paths::service_dir());
}

pub fn service_is_enabled() -> bool {
    agent_exists(SERVICE_LABEL)
}

pub fn service_is_running() -> bool {
    agent_is_running(SERVICE_LABEL)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn macho_magics_are_recognised() {
        assert!(is_macho(&[0xcf, 0xfa, 0xed, 0xfe, 0x0c, 0, 0, 1]));
        assert!(is_macho(&[0xca, 0xfe, 0xba, 0xbe]));
        assert!(!is_macho(b"\x7fELF"));
        assert!(!is_macho(b"MZ"));
    }

    #[test]
    fn plist_escapes_xml_special_chars() {
        let p = agent_plist(
            "com.agproxy.test",
            &["/a b/c&d".into()],
            &[("K", "<v>".into())],
            true,
        );
        assert!(p.contains("<string>/a b/c&amp;d</string>"));
        assert!(p.contains("<string>&lt;v&gt;</string>"));
        assert!(p.contains("<key>KeepAlive</key>"));
    }
}
