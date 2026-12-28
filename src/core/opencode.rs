//! Locating and launching OpenCode. No database work yet; that lands with the guard.

use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::core::{paths, service};

/// A Desktop install keepr can launch. Older builds are Electron apps
/// (`OpenCode.exe` next to `resources/app.asar`); upstream v2.6.2 onward is a
/// Rune shell (`opencode-desktop.exe` launcher plus `opencode-desktop.dll`,
/// renderer embedded, no asar). Explicit folders only: never glob
/// `Programs/*`, that would also catch the separate "OpenCode Rune" app.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DesktopKind {
    Electron,
    Rune,
}

#[derive(Debug, Clone)]
pub struct Desktop {
    pub dir: PathBuf,
    pub exe: PathBuf,
    pub kind: DesktopKind,
}

pub fn find_desktop() -> Option<PathBuf> {
    find_desktop_install().map(|desktop| desktop.exe)
}

/// The first recognized upstream Desktop install, newest layout first.
pub fn find_desktop_install() -> Option<Desktop> {
    desktop_candidates()
        .into_iter()
        .find_map(|(dir, exe, kind)| {
            (exe.is_file() && layout_ok(&dir, kind)).then_some(Desktop { dir, exe, kind })
        })
}

/// Whether this install can be patched with the asar wordmark/banner patch.
/// Only Electron installs have an asar; Rune installs use the GUI plugin.
#[allow(dead_code)]
pub fn patchable(desktop: &Desktop) -> bool {
    desktop.kind == DesktopKind::Electron
        && desktop.dir.join("resources").join("app.asar").is_file()
}

/// True when `path` is a Desktop GUI launcher (a candidate exe itself).
/// Guards CLI resolution and auto-resume: the GUI launcher must never be
/// run as the CLI. The `opencode-cli.exe` sibling inside a Desktop folder
/// is the real CLI both callers need, so it is deliberately not flagged.
pub fn is_desktop_binary(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let Some(parent) = path.parent() else {
        return false;
    };
    let in_candidate_folder = desktop_candidates().iter().any(|(dir, _, _)| dir == parent);
    if name.eq_ignore_ascii_case("opencode-desktop.exe") {
        return in_candidate_folder || layout_ok(parent, DesktopKind::Rune);
    }
    if name.eq_ignore_ascii_case("OpenCode.exe") {
        return in_candidate_folder || layout_ok(parent, DesktopKind::Electron);
    }
    false
}

fn layout_ok(dir: &Path, kind: DesktopKind) -> bool {
    match kind {
        DesktopKind::Electron => dir.join("resources").join("app.asar").is_file(),
        // Rune without its main library is a broken/half-swapped install.
        DesktopKind::Rune => dir.join("opencode-desktop.dll").is_file(),
    }
}

fn desktop_candidates() -> Vec<(PathBuf, PathBuf, DesktopKind)> {
    let local = paths::local_app_data();
    let folders: Vec<(PathBuf, DesktopKind)> = vec![
        (local.join("Programs").join("OpenCode"), DesktopKind::Rune),
        (
            local.join("Programs").join("ai.opencode.desktop"),
            DesktopKind::Electron,
        ),
        (
            local.join("Programs").join("OpenCode"),
            DesktopKind::Electron,
        ),
        (local.join("OpenCode"), DesktopKind::Electron),
        (
            PathBuf::from(r"C:\Program Files\OpenCode"),
            DesktopKind::Rune,
        ),
        (
            PathBuf::from(r"C:\Program Files\ai.opencode.desktop"),
            DesktopKind::Electron,
        ),
        (
            PathBuf::from(r"C:\Program Files\OpenCode"),
            DesktopKind::Electron,
        ),
        (
            PathBuf::from(r"C:\Program Files (x86)\OpenCode"),
            DesktopKind::Electron,
        ),
        (
            PathBuf::from(r"C:\Program Files (x86)\ai.opencode.desktop"),
            DesktopKind::Electron,
        ),
    ];
    folders
        .into_iter()
        .map(|(dir, kind)| {
            let exe = match kind {
                DesktopKind::Rune => dir.join("opencode-desktop.exe"),
                DesktopKind::Electron => dir.join("OpenCode.exe"),
            };
            (dir, exe, kind)
        })
        .collect()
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
        // Upstream v2.6.2+ (Rune shell) ships the CLI in the install root.
        local
            .join("Programs")
            .join("OpenCode")
            .join("opencode-cli.exe"),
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
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    // The Desktop launchers are GUI binaries; running one as the CLI would
    // open a second window and never return. Prefer the sibling CLI.
    if name.eq_ignore_ascii_case("opencode.exe")
        || name.eq_ignore_ascii_case("opencode-desktop.exe")
    {
        let sibling = path.with_file_name("opencode-cli.exe");
        if sibling.is_file() && usable(&sibling) {
            return Some(sibling);
        }
        return None;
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

    #[test]
    fn rune_install_without_asar_is_detected() {
        let dir =
            std::env::temp_dir().join(format!("opencode-keepr-rune-detect-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("opencode-desktop.exe");
        std::fs::write(&exe, []).unwrap();
        std::fs::write(dir.join("opencode-desktop.dll"), []).unwrap();
        let desktop = Desktop {
            dir: dir.clone(),
            exe: exe.clone(),
            kind: DesktopKind::Rune,
        };
        assert!(layout_ok(&dir, DesktopKind::Rune));
        assert!(is_desktop_binary(&exe));
        assert!(!patchable(&desktop));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn electron_install_with_asar_stays_patchable() {
        let dir = std::env::temp_dir().join(format!(
            "opencode-keepr-electron-detect-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let resources = dir.join("resources");
        std::fs::create_dir_all(&resources).unwrap();
        let exe = dir.join("OpenCode.exe");
        std::fs::write(&exe, []).unwrap();
        std::fs::write(resources.join("app.asar"), []).unwrap();
        let desktop = Desktop {
            dir: dir.clone(),
            exe,
            kind: DesktopKind::Electron,
        };
        assert!(layout_ok(&dir, DesktopKind::Electron));
        assert!(patchable(&desktop));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn separate_rune_app_folder_is_not_upstream_desktop() {
        // `Programs\OpenCode Rune` is a different app; it must never match.
        let dir = PathBuf::from(r"C:\Users\USER\AppData\Local\Programs\OpenCode Rune");
        assert!(!desktop_candidates().iter().any(|(d, _, _)| d == &dir));
    }

    #[test]
    fn desktop_launcher_is_never_a_cli() {
        let dir =
            std::env::temp_dir().join(format!("opencode-keepr-cli-guard-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let launcher = dir.join("opencode-desktop.exe");
        std::fs::write(&launcher, []).unwrap();
        assert!(cli_candidate(&launcher).is_none());
        let cli = dir.join("opencode-cli.exe");
        std::fs::write(&cli, []).unwrap();
        assert_eq!(cli_candidate(&launcher), Some(cli.clone()));
        assert!(cli_candidate(&cli).is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn install_root_cli_sibling_is_not_a_desktop_binary() {
        // `find_cli()` returns the Rune install-root `opencode-cli.exe`
        // first; auto-resume and service wiring must accept it as the CLI
        // instead of bailing out with "Desktop was selected instead".
        let folder = paths::local_app_data().join("Programs").join("OpenCode");
        let cli = folder.join("opencode-cli.exe");
        assert!(!is_desktop_binary(&cli));
        // The GUI launchers next to it are still flagged.
        assert!(is_desktop_binary(&folder.join("opencode-desktop.exe")));
        assert!(is_desktop_binary(&folder.join("OpenCode.exe")));
    }
}
