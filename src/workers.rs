//! Starting and probing the background workers.
//!
//! Workers stay separate processes so a proxy crash cannot take down the UI and
//! so Windows can start them at sign-in. The named mutex makes sure only one
//! process can own the proxy or run the guard.

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::core::mutex;
use crate::core::paths::{self, Paths};
use crate::core::settings::{self, Settings};

pub const KEEPER: &str = "keeper";
pub const GUARD: &str = "guard";

pub fn mutex_name(role: &str) -> &'static str {
    match role {
        GUARD => "opencode-keepr-Guard",
        _ => "opencode-keepr-Keeper",
    }
}

pub fn task_name(role: &str) -> &'static str {
    match role {
        GUARD => "opencode-keepr-Guard",
        _ => "opencode-keepr-Keeper",
    }
}

pub fn is_running(role: &str) -> bool {
    mutex::is_held(mutex_name(role))
}

pub fn disabled(role: &str) -> bool {
    Paths::root().join(format!("{role}.disabled")).is_file()
}

#[allow(dead_code)]
pub fn set_disabled(role: &str, disabled: bool) -> std::io::Result<()> {
    Paths::ensure()?;
    let path = Paths::root().join(format!("{role}.disabled"));
    if disabled {
        std::fs::write(path, b"1")
    } else {
        match std::fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(err) => Err(err),
        }
    }
}

/// Make sure a worker is running. Starts our own binary first, then falls back
/// to the scheduled task.
pub fn ensure_started(role: &str) -> bool {
    if is_running(role) {
        return true;
    }
    if disabled(role) || Paths::off_file().is_file() {
        return false;
    }

    if spawn_worker(role) && wait_running(role, 8.0) {
        return true;
    }

    if run_hidden("schtasks", &["/Run", "/TN", task_name(role)]) && wait_running(role, 8.0) {
        return true;
    }

    false
}

/// Start the workers that were enabled before protection was turned off.
pub fn restore(roles: &[String]) {
    for role in roles {
        if role == KEEPER || role == GUARD {
            let _ = ensure_started(role);
        }
    }
}

/// Wait until a worker's mutex is released. The Rust workers check the off file
/// once a second, so this normally returns quickly.
pub fn wait_stopped(role: &str, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if !is_running(role) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    !is_running(role)
}

/// Create or remove the sign-in tasks. The tasks point at this binary.
pub fn set_autostart(on: bool) -> Result<(), String> {
    if !on {
        for role in [KEEPER, GUARD] {
            let _ = run_hidden("schtasks", &["/Delete", "/TN", task_name(role), "/F"]);
        }
        return Ok(());
    }

    let exe = std::env::current_exe()
        .map_err(|err| format!("could not find opencode-keepr.exe: {err}"))?;
    set_autostart_for(&exe, true)
}

/// Register the tasks against an explicit executable. The in-app Install /
/// Repair uses this with the copy in `%LOCALAPPDATA%\opencode-keepr\bin`.
pub fn set_autostart_for(exe: &std::path::Path, on: bool) -> Result<(), String> {
    if !on {
        for role in [KEEPER, GUARD] {
            let _ = run_hidden("schtasks", &["/Delete", "/TN", task_name(role), "/F"]);
        }
        return Ok(());
    }

    let exe = exe.display().to_string().replace('\'', "''");
    for role in [KEEPER, GUARD] {
        let arguments = format!("--worker {role}");
        let script = format!(
            concat!(
                "$a=New-ScheduledTaskAction -Execute '{exe}' -Argument '{arguments}';",
                "$t=New-ScheduledTaskTrigger -AtLogOn -User \"$env:USERDOMAIN\\$env:USERNAME\";",
                "$s=New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries ",
                "-StartWhenAvailable -ExecutionTimeLimit (New-TimeSpan -Seconds 0) -RestartCount 3 ",
                "-RestartInterval (New-TimeSpan -Minutes 1) -MultipleInstances IgnoreNew;",
                "Unregister-ScheduledTask -TaskName '{task}' -Confirm:$false -ErrorAction SilentlyContinue;",
                "Register-ScheduledTask -TaskName '{task}' -Action $a -Trigger $t -Settings $s | Out-Null",
            ),
            exe = exe,
            arguments = arguments,
            task = task_name(role),
        );
        run_hidden_output(
            "powershell.exe",
            &["-NoProfile", "-NonInteractive", "-Command", &script],
        )
        .map_err(|err| format!("couldn't set up the sign-in tasks: {err}"))?;
    }
    Ok(())
}

/// `install.ps1` puts the binary in `<data>\bin`; only that copy repairs the
/// sign-in tasks on startup. A portable copy or a `target\...` build must not
/// silently register tasks pointing at a build directory.
pub fn is_install_exe(exe: &std::path::Path, root: &std::path::Path) -> bool {
    let Some(parent) = exe.parent() else {
        return false;
    };
    normalized_path(parent) == normalized_path(&root.join("bin"))
}

fn normalized_path(path: &std::path::Path) -> String {
    let text = path.to_string_lossy();
    let text = text.strip_prefix(r"\\?\").unwrap_or(&text);
    text.trim_end_matches(['\\', '/']).to_ascii_lowercase()
}

pub fn runs_from_install() -> bool {
    match std::env::current_exe() {
        Ok(exe) => is_install_exe(&exe, &Paths::root()),
        Err(_) => false,
    }
}

/// Keep the scheduled tasks in step with the saved setting. Cheap enough to run
/// once at startup: two `schtasks /Query` calls normally.
pub fn sync_autostart_setting() {
    let want = Settings::load().boolean(settings::keys::START_WITH_WINDOWS);
    let keeper = task_exists(KEEPER);
    let guard = task_exists(GUARD);
    if want && !(keeper && guard) {
        let _ = set_autostart(true);
    } else if !want && (keeper || guard) {
        let _ = set_autostart(false);
    }
}

pub fn task_exists(role: &str) -> bool {
    run_hidden("schtasks", &["/Query", "/TN", task_name(role)])
}

fn run_hidden_output(program: &str, args: &[&str]) -> Result<(), String> {
    let mut command = Command::new(program);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    let output = command
        .output()
        .map_err(|err| format!("{program}: {err}"))?;
    if output.status.success() {
        Ok(())
    } else {
        let text = String::from_utf8_lossy(&output.stderr);
        Err(text.trim().chars().take(300).collect())
    }
}

fn spawn_worker(role: &str) -> bool {
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let mut command = Command::new(exe);
    command
        .args(["--worker", role])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        command.creation_flags(CREATE_NO_WINDOW | DETACHED_PROCESS);
    }
    command.spawn().is_ok()
}

fn wait_running(role: &str, seconds: f32) -> bool {
    let deadline = Instant::now() + Duration::from_secs_f32(seconds);
    while Instant::now() < deadline {
        if is_running(role) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    is_running(role)
}

fn run_hidden(program: &str, args: &[&str]) -> bool {
    let mut command = Command::new(program);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    command
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

/// Read `was_on` from the off file before turning protection back on.
pub fn was_on() -> Vec<String> {
    let Ok(bytes) = std::fs::read(Paths::off_file()) else {
        return vec![KEEPER.to_string(), GUARD.to_string()];
    };
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
        return vec![KEEPER.to_string(), GUARD.to_string()];
    };
    let mut roles = Vec::new();
    if let Some(map) = value.get("was_on").and_then(|v| v.as_object()) {
        for role in [KEEPER, GUARD] {
            if map.get(role).and_then(|v| v.as_bool()).unwrap_or(true) {
                roles.push(role.to_string());
            }
        }
    } else {
        roles.push(KEEPER.to_string());
        roles.push(GUARD.to_string());
    }
    roles
}

/// Best available executable to display in diagnostics.
#[allow(dead_code)]
pub fn current_exe() -> Option<PathBuf> {
    std::env::current_exe().ok()
}

/// Is the keeper heartbeat fresh? Used by the worker panel.
#[allow(dead_code)]
pub fn heartbeat_age() -> Option<u64> {
    paths::heartbeat_age(&Paths::keeper_heartbeat())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_installed_bin_copy_repairs_tasks() {
        let root = PathBuf::from(r"C:\data\opencode-keepr");
        assert!(is_install_exe(
            &root.join("bin").join("opencode-keepr.exe"),
            &root
        ));
        assert!(is_install_exe(
            std::path::Path::new(r"\\?\C:\Data\OpenCode-Keepr\BIN\opencode-keepr.exe"),
            std::path::Path::new(r"C:\data\opencode-keepr")
        ));
        assert!(!is_install_exe(&root.join("opencode-keepr.exe"), &root));
        assert!(!is_install_exe(
            &root
                .join("target")
                .join("release")
                .join("opencode-keepr.exe"),
            &root
        ));
        assert!(!is_install_exe(
            &root.join("bin").join("sub").join("opencode-keepr.exe"),
            &root
        ));
    }
}
