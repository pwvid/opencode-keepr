//! Point OpenCode Desktop at opencode-keepr's local proxy, or put it back on the
//! normal connection.
//!
//! Two layers: OpenCode's own `service.json` env block, and the official
//! `opencode service set env` / `service restart` commands.
//! The CLI is optional; when it is missing the env file alone still works after
//! the next OpenCode start.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::core::opencode;
use crate::core::paths;

const PROXY_KEYS: [&str; 4] = ["HTTPS_PROXY", "HTTP_PROXY", "https_proxy", "http_proxy"];
const NO_PROXY_KEYS: [&str; 2] = ["NO_PROXY", "no_proxy"];
const ALL_KEYS: [&str; 6] = [
    "HTTPS_PROXY",
    "HTTP_PROXY",
    "https_proxy",
    "http_proxy",
    "NO_PROXY",
    "no_proxy",
];

fn proxy_url() -> String {
    format!("http://127.0.0.1:{}", paths::service_proxy_port())
}

pub fn service_file() -> PathBuf {
    paths::home()
        .join(".config")
        .join("opencode")
        .join("service.json")
}

/// Wire (`enable`) or unwire OpenCode Desktop. Returns a readable error only
/// when `service.json` itself could not be written.
pub fn wire(enable: bool) -> Result<(), String> {
    let file = service_file();
    let mut cfg = std::fs::read(&file)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .and_then(|value| value.as_object().cloned())
        .unwrap_or_default();
    let mut env = cfg
        .get("env")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();

    if enable {
        let proxy = proxy_url();
        for key in PROXY_KEYS {
            env.insert(key.to_string(), Value::String(proxy.clone()));
        }
        for key in NO_PROXY_KEYS {
            env.insert(
                key.to_string(),
                Value::String("127.0.0.1,localhost,::1".into()),
            );
        }
    } else {
        for key in ALL_KEYS {
            env.remove(key);
        }
    }

    if env.is_empty() {
        cfg.remove("env");
    } else {
        cfg.insert("env".to_string(), Value::Object(env));
    }

    if let Some(parent) = file.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|err| format!("couldn't create {}: {err}", parent.display()))?;
    }
    let body = serde_json::to_vec_pretty(&Value::Object(cfg))
        .map_err(|err| format!("couldn't serialize service.json: {err}"))?;
    std::fs::write(&file, body)
        .map_err(|err| format!("couldn't write {}: {err}", file.display()))?;

    let mut restarted = false;
    if let Some(cli) = opencode::find_cli()
        && !opencode::is_desktop_binary(&cli)
    {
        let proxy = proxy_url();
        if enable {
            for key in ["HTTPS_PROXY", "HTTP_PROXY"] {
                let _ = run(&cli, &["service", "set", "env", key, &proxy], 4);
            }
            let _ = run(
                &cli,
                &[
                    "service",
                    "set",
                    "env",
                    "NO_PROXY",
                    "127.0.0.1,localhost,::1",
                ],
                4,
            );
        } else {
            for key in ALL_KEYS {
                let _ = run(&cli, &["service", "unset", "env", key], 4);
            }
        }
        restarted = run(&cli, &["service", "restart"], 5).unwrap_or(false);
    }
    if !restarted {
        kill_cli_daemons();
    }
    Ok(())
}

fn run(program: &Path, args: &[&str], seconds: u64) -> Option<bool> {
    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let mut child = cmd.spawn().ok()?;
    let deadline = Instant::now() + Duration::from_secs(seconds);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some(status.success()),
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return Some(false);
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(25)),
            Err(_) => return None,
        }
    }
}

/// The official restart can fail while the background service is wedged. The
/// next OpenCode launch then starts it with the new environment.
fn kill_cli_daemons() {
    let script = "Get-Process opencode-cli -ErrorAction SilentlyContinue | \
                  Stop-Process -Force -ErrorAction SilentlyContinue";
    let mut cmd = Command::new("powershell.exe");
    cmd.args(["-NoProfile", "-NonInteractive", "-Command", script])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    if let Ok(mut child) = cmd.spawn() {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if child.try_wait().map(|s| s.is_some()).unwrap_or(true) {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = child.kill();
    }
}

/// The backend service port from `service.json` (default 4096).
fn service_port() -> u16 {
    std::fs::read_to_string(service_file())
        .map(|text| port_from_service_json(&text))
        .unwrap_or(4096)
}

fn port_from_service_json(text: &str) -> u16 {
    let Ok(value) = serde_json::from_str::<Value>(text) else {
        return 4096;
    };
    let port = value.get("port");
    let parsed = port
        .and_then(|p| p.as_u64())
        .and_then(|n| u16::try_from(n).ok())
        .or_else(|| {
            port.and_then(Value::as_str)
                .and_then(|s| s.parse::<u16>().ok())
        });
    parsed.unwrap_or(4096)
}

fn run_capture(script: &str) -> Option<String> {
    let mut cmd = Command::new("powershell.exe");
    cmd.args(["-NoProfile", "-NonInteractive", "-Command", script])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let output = cmd.output().ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

fn parse_port_owner(text: &str) -> Option<u32> {
    text.lines()
        .find_map(|line| line.trim().parse::<u32>().ok())
}

fn port_owner(port: u16) -> Option<u32> {
    let out = run_capture(&format!(
        "(Get-NetTCPConnection -LocalPort {port} -State Listen -ErrorAction SilentlyContinue | Select-Object -First 1).OwningProcess"
    ))?;
    parse_port_owner(&out)
}

fn process_name(pid: u32) -> Option<String> {
    let out = run_capture(&format!(
        "(Get-Process -Id {pid} -ErrorAction SilentlyContinue).ProcessName"
    ))?;
    let name = out.trim().to_string();
    (!name.is_empty()).then_some(name)
}

/// Stop the shared OpenCode backend service (`serve --service`, the process
/// holding `service.json`'s port) so the other Desktop build can take it
/// over cleanly when switching apps. Tries the official `service stop`
/// first; only if that leaves the port busy does it terminate the owning
/// `opencode-cli` process directly.
pub fn stop_backend() -> Result<String, String> {
    let port = service_port();
    if !paths::port_in_use(port) {
        return Ok(format!(
            "OpenCode backend is already stopped (port {port} is free)."
        ));
    }

    let mut stopped = false;
    if let Some(cli) = opencode::find_cli().filter(|p| !opencode::is_desktop_binary(p)) {
        stopped = run(&cli, &["service", "stop"], 15).unwrap_or(false);
    }

    if !stopped && paths::port_in_use(port) {
        // Fallback: terminate only the owning opencode-cli process.
        if let Some(pid) = port_owner(port)
            && process_name(pid).is_some_and(|n| n.eq_ignore_ascii_case("opencode-cli"))
        {
            let _ = run_capture(&format!("Stop-Process -Id {pid} -Force"));
        }
    }

    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline && paths::port_in_use(port) {
        std::thread::sleep(Duration::from_millis(250));
    }
    if paths::port_in_use(port) {
        return Err(format!(
            "the OpenCode backend is still listening on port {port}; \
             close OpenCode fully (or end its opencode-cli process) and try again"
        ));
    }
    Ok(format!(
        "OpenCode backend stopped; port {port} is free — safe to open the other app."
    ))
}

/// Is `service.json` already pointing at this install's proxy?
pub fn is_wired() -> bool {
    let Ok(bytes) = std::fs::read(service_file()) else {
        return false;
    };
    let Ok(value) = serde_json::from_slice::<Value>(&bytes) else {
        return false;
    };
    value
        .get("env")
        .and_then(|env| env.get("HTTPS_PROXY"))
        .and_then(Value::as_str)
        .map(|url| url.contains(&proxy_url()))
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_match_the_service_list() {
        assert_eq!(ALL_KEYS.len(), 6);
        assert!(ALL_KEYS.contains(&"no_proxy"));
    }

    #[test]
    fn service_port_parses_and_defaults() {
        assert_eq!(port_from_service_json(r#"{"port": 4097}"#), 4097);
        assert_eq!(port_from_service_json(r#"{"port": "4101"}"#), 4101);
        assert_eq!(port_from_service_json(r#"{"remote": {}}"#), 4096);
        assert_eq!(port_from_service_json("not json"), 4096);
        assert_eq!(port_from_service_json(r#"{"port": 70000}"#), 4096);
    }

    #[test]
    fn port_owner_parses_first_pid_line() {
        assert_eq!(parse_port_owner("2172\r\n"), Some(2172));
        assert_eq!(parse_port_owner("  42  \n99"), Some(42));
        assert_eq!(parse_port_owner(""), None);
        assert_eq!(parse_port_owner("no listener"), None);
    }
}
