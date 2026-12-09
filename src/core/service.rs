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
        && !is_desktop(&cli)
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

fn is_desktop(cli: &Path) -> bool {
    cli.parent()
        .map(|parent| parent.join("resources").join("app.asar").is_file())
        .unwrap_or(false)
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
}
