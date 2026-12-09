//! Locating and launching OpenCode. No database work yet; that lands with the guard.

use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::core::{paths, service};

pub fn find_desktop() -> Option<PathBuf> {
    let local = paths::local_app_data();
    let candidates = [
        local
            .join("Programs")
            .join("ai.opencode.desktop")
            .join("OpenCode.exe"),
        local.join("Programs").join("OpenCode").join("OpenCode.exe"),
        local.join("OpenCode").join("OpenCode.exe"),
        PathBuf::from(r"C:\Program Files\OpenCode\OpenCode.exe"),
        PathBuf::from(r"C:\Program Files\ai.opencode.desktop\OpenCode.exe"),
        PathBuf::from(r"C:\Program Files (x86)\OpenCode\OpenCode.exe"),
        PathBuf::from(r"C:\Program Files (x86)\ai.opencode.desktop\OpenCode.exe"),
    ];
    candidates.into_iter().find(|path| is_desktop(path))
}

fn is_desktop(path: &Path) -> bool {
    path.is_file()
        && path
            .parent()
            .map(|p| p.join("resources").join("app.asar").is_file())
            .unwrap_or(false)
}

pub fn find_cli() -> Option<PathBuf> {
    if let Ok(path) = std::env::var("OUC_REAL_BIN") {
        let path = PathBuf::from(path);
        if path.is_file() {
            return Some(path);
        }
    }

    let local = paths::local_app_data();
    let home = paths::home();
    let roaming = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join("AppData").join("Roaming"));

    let candidates = [
        local
            .join("Programs")
            .join("ai.opencode.desktop")
            .join("resources")
            .join("opencode-cli.exe"),
        local
            .join("Programs")
            .join("OpenCode")
            .join("resources")
            .join("opencode-cli.exe"),
        home.join(".opencode").join("bin").join("opencode.exe"),
        local.join("opencode").join("opencode.exe"),
        home.join(".bun").join("bin").join("opencode.exe"),
        roaming.join("npm").join("opencode.cmd"),
    ];
    for candidate in candidates {
        if let Some(path) = cli_candidate(&candidate) {
            return Some(path);
        }
    }

    // OpenCode Desktop keeps versioned CLI builds under %APPDATA%\ai.opencode.desktop\cli.
    let cli_dir = roaming.join("ai.opencode.desktop").join("cli");
    if let Some(found) = newest_named(&cli_dir, "opencode-cli.exe")
        && usable(&found)
    {
        return Some(found);
    }

    // PATH lookup.
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        for name in [
            "opencode-cli.exe",
            "opencode.exe",
            "opencode.cmd",
            "opencode",
        ] {
            let candidate = dir.join(name);
            if let Some(path) = cli_candidate(&candidate) {
                return Some(path);
            }
        }
    }
    None
}

/// Some installs ship a GUI `opencode.exe` next to the real CLI
/// `opencode-cli.exe`. Launching the GUI from the terminal shim would open a
/// second desktop window and never return, so always prefer the sibling CLI.
fn cli_candidate(path: &Path) -> Option<PathBuf> {
    if !path.is_file() {
        return None;
    }
    if path
        .file_name()
        .and_then(|name| name.to_str())
        .map(|name| name.eq_ignore_ascii_case("opencode.exe"))
        .unwrap_or(false)
    {
        let sibling = path.with_file_name("opencode-cli.exe");
        if sibling.is_file() && usable(&sibling) {
            return Some(sibling);
        }
    }
    usable(path).then(|| path.to_path_buf())
}

/// Skip opencode-keepr's own shims and anything that would call this binary again.
fn usable(path: &Path) -> bool {
    if !path.is_file() {
        return false;
    }
    let lowered = path.to_string_lossy().to_ascii_lowercase();
    if lowered
        .split(['\\', '/'])
        .any(|part| part == "opencode-keepr")
    {
        return false;
    }
    if let Some(ext) = path.extension().and_then(|ext| ext.to_str())
        && (ext.eq_ignore_ascii_case("cmd") || ext.eq_ignore_ascii_case("bat"))
        && let Ok(bytes) = std::fs::read(path)
        && bytes.len() < 64 * 1024
    {
        let text = String::from_utf8_lossy(&bytes).to_ascii_lowercase();
        if text.contains("opencode-keepr") {
            return false;
        }
    }
    true
}

fn newest_named(dir: &Path, name: &str) -> Option<PathBuf> {
    let mut best: Option<(u64, PathBuf)> = None;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(current) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&current) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.file_name().and_then(|n| n.to_str()) == Some(name) {
                let time = paths::modified(&path);
                if best.as_ref().map(|(t, _)| time > *t).unwrap_or(true) {
                    best = Some((time, path));
                }
            }
        }
    }
    best.map(|(_, path)| path)
}

/// Launch OpenCode Desktop with the local proxy baked into its command line so
/// it is protected from the first request, not only after a service restart.
///
/// When protection is on and the proxy never opens, this refuses to launch an
/// unprotected window instead of silently leaking.
pub fn launch_desktop() -> Result<(), String> {
    let exe = find_desktop().ok_or_else(|| "OpenCode Desktop is not installed".to_string())?;
    let protected = !paths::Paths::off_file().is_file();
    let proxy = format!("http://127.0.0.1:{}", paths::service_proxy_port());

    if protected {
        let _ = crate::workers::ensure_started(crate::workers::KEEPER);
        let port = paths::service_proxy_port();
        if !wait_for_proxy(port, Duration::from_secs(6)) {
            return Err(
                "Protection is on, but the local proxy did not open, so OpenCode was not \
                 launched. Open Troubleshoot and fix the local proxy, or turn protection off first."
                    .into(),
            );
        }
        if !service::is_wired() {
            let _ = service::wire(true);
        }
    }

    let mut command = desktop_command(&exe, protected.then_some(proxy.as_str()));
    command
        .stdin(Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|err| format!("could not open OpenCode Desktop: {err}"))
}

/// Pure command builder, kept separate so the protected launch arguments can be
/// tested without starting Electron.
fn desktop_command(exe: &Path, proxy: Option<&str>) -> Command {
    let mut command = Command::new(exe);
    if let Some(proxy) = proxy {
        command
            .arg(format!("--proxy-server={proxy}"))
            .arg("--proxy-bypass-list=127.0.0.1;localhost;::1;*.local");
        for key in ["HTTPS_PROXY", "HTTP_PROXY", "https_proxy", "http_proxy"] {
            command.env(key, proxy);
        }
        command.env("NO_PROXY", "127.0.0.1,localhost,::1");
        command.env("no_proxy", "127.0.0.1,localhost,::1");
    }
    command
}

fn wait_for_proxy(port: u16, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        let addr = SocketAddr::from(([127, 0, 0, 1], port));
        if TcpStream::connect_timeout(&addr, Duration::from_millis(250)).is_ok() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// Open a terminal on our own `--lane` shim, so the CLI gets the same protection
/// as Desktop and auto-continue keeps working.
pub fn launch_cli() -> Result<(), String> {
    if find_cli().is_none() {
        return Err("OpenCode CLI is not installed".into());
    }
    let exe = std::env::current_exe()
        .map_err(|err| format!("could not find opencode-keepr.exe: {err}"))?;
    let command = format!("\"{}\" --lane", exe.display());

    let wt = find_in_path("wt.exe");
    let result = if let Some(wt) = wt {
        Command::new(wt).args(["cmd.exe", "/k", &command]).spawn()
    } else {
        Command::new("cmd.exe")
            .args([
                "/c",
                "start",
                "OpenCode (opencode-keepr)",
                "cmd.exe",
                "/k",
                &command,
            ])
            .spawn()
    };
    result
        .map(|_| ())
        .map_err(|err| format!("could not open a terminal: {err}"))
}

pub fn find_in_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join(name))
        .find(|candidate| candidate.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_commands_in_path() {
        assert!(find_in_path("cmd.exe").is_some());
    }

    #[test]
    fn protected_desktop_launch_carries_proxy_args_and_env() {
        let command = desktop_command(
            Path::new(r"C:\OpenCode\OpenCode.exe"),
            Some("http://127.0.0.1:41987"),
        );
        let args: Vec<String> = command
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            args,
            vec![
                "--proxy-server=http://127.0.0.1:41987",
                "--proxy-bypass-list=127.0.0.1;localhost;::1;*.local"
            ]
        );
        let envs: Vec<String> = command
            .get_envs()
            .map(|(key, _)| key.to_string_lossy().into_owned())
            .collect();
        assert!(envs.iter().any(|key| key == "HTTPS_PROXY"));
        assert!(envs.iter().any(|key| key.eq_ignore_ascii_case("no_proxy")));
    }

    #[test]
    fn unprotected_desktop_launch_has_no_proxy_args() {
        let command = desktop_command(Path::new(r"C:\OpenCode\OpenCode.exe"), None);
        assert_eq!(command.get_args().count(), 0);
        assert_eq!(command.get_envs().count(), 0);
    }
}
