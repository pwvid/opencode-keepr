//! Setup and Troubleshoot checks, repairs and diagnostics.
//!
//! Everything here is safe to run from the GUI: it only touches this app's own
//! folder, its own shims, its own scheduled tasks and the local proxy. A port
//! held by a foreign program is reported, never killed.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc;

use crate::core::settings::Settings;
use crate::core::{paths, service, settings};
use crate::warp;
use crate::workers;

#[derive(Clone, Debug)]
pub struct Check {
    pub key: &'static str,
    pub name: &'static str,
    pub ok: bool,
    pub detail: String,
    pub fixable: bool,
}

impl Check {
    fn new(
        key: &'static str,
        name: &'static str,
        ok: bool,
        detail: impl Into<String>,
        fixable: bool,
    ) -> Self {
        Self {
            key,
            name,
            ok,
            detail: detail.into(),
            fixable,
        }
    }
}

pub fn installed_exe() -> PathBuf {
    paths::Paths::bin_dir().join("opencode-keepr.exe")
}

fn shim_names() -> [&'static str; 7] {
    [
        "opencode.cmd",
        "opencode-desktop.cmd",
        "opencode-keepr.cmd",
        "opencode-keepr-hop.cmd",
        "opencode-keepr-doctor.cmd",
        "opencode-keepr-keeper.cmd",
        "opencode-keepr-guard.cmd",
    ]
}

fn shim_body(name: &str) -> String {
    let exe = "\"%~dp0opencode-keepr.exe\"";
    match name {
        "opencode.cmd" => format!("@echo off\r\n{exe} --lane %*\r\nexit /b %ERRORLEVEL%\r\n"),
        "opencode-desktop.cmd" => {
            format!("@echo off\r\nstart \"\" {exe} --lane --ouc-desktop %*\r\n")
        }
        "opencode-keepr.cmd" => format!("@echo off\r\nstart \"\" {exe} %*\r\n"),
        "opencode-keepr-hop.cmd" => {
            format!("@echo off\r\n{exe} --hop %*\r\nexit /b %ERRORLEVEL%\r\n")
        }
        "opencode-keepr-doctor.cmd" => {
            format!("@echo off\r\n{exe} --doctor %*\r\nexit /b %ERRORLEVEL%\r\n")
        }
        "opencode-keepr-keeper.cmd" => {
            format!("@echo off\r\n{exe} --worker keeper %*\r\nexit /b %ERRORLEVEL%\r\n")
        }
        "opencode-keepr-guard.cmd" => {
            format!("@echo off\r\n{exe} --worker guard %*\r\nexit /b %ERRORLEVEL%\r\n")
        }
        _ => String::new(),
    }
}

pub fn shims_ok() -> bool {
    shim_names()
        .iter()
        .all(|name| paths::Paths::bin_dir().join(name).is_file())
}

pub fn user_path_contains_bin() -> bool {
    let Some(path) = user_path() else {
        return false;
    };
    let bin = paths::Paths::bin_dir();
    path.split(';')
        .any(|part| !part.trim().is_empty() && same_path(Path::new(part.trim()), &bin))
}

fn same_path(a: &Path, b: &Path) -> bool {
    let normalize = |path: &Path| {
        path.to_string_lossy()
            .trim_end_matches(['\\', '/'])
            .to_ascii_lowercase()
    };
    normalize(a) == normalize(b)
}

fn user_path() -> Option<String> {
    let mut cmd = Command::new("powershell.exe");
    cmd.args([
        "-NoProfile",
        "-NonInteractive",
        "-Command",
        "[Environment]::GetEnvironmentVariable('Path','User')",
    ])
    .stdin(std::process::Stdio::null())
    .stderr(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let output = cmd.output().ok()?;
    Some(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

fn persist_user_path(add: &Path) -> Result<(), String> {
    let add = add.to_string_lossy().replace('\'', "''");
    let script = format!(
        "$p=[Environment]::GetEnvironmentVariable('Path','User'); \
         $parts=@(); if($p){{$parts=$p -split ';' | Where-Object {{ $_ -and ($_.TrimEnd('\\') -ine '{add}'.TrimEnd('\\')) }}}}; \
         [Environment]::SetEnvironmentVariable('Path', ((@('{add}') + $parts) -join ';'), 'User')"
    );
    let mut cmd = Command::new("powershell.exe");
    cmd.args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let status = cmd.status().map_err(|err| err.to_string())?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("could not update the user PATH ({status})"))
    }
}

pub fn checks() -> Vec<Check> {
    let exe = installed_exe();
    let installed = exe.is_file();
    let settings = Settings::load();
    let off = paths::Paths::off_file().is_file();
    let (warp_state, warp_detail) = if off {
        (true, "protection is off".to_string())
    } else {
        match warp::find_warp_cli() {
            None => (false, "warp-cli.exe was not found".to_string()),
            Some(_) => match warp::status() {
                Ok(status) if status.connected => (true, format!("connected · {}", status.mode)),
                Ok(_) => (false, "WARP is installed but not connected".to_string()),
                Err(err) => (false, err),
            },
        }
    };
    let port = paths::service_proxy_port();
    let port_open = paths::port_in_use(port);
    let keeper = workers::is_running(workers::KEEPER);
    let guard = workers::is_running(workers::GUARD);
    let tasks = workers::task_exists(workers::KEEPER) && workers::task_exists(workers::GUARD);
    let start_with_windows = settings.boolean(settings::keys::START_WITH_WINDOWS);
    let wired = service::is_wired();

    let tasks_detail = if tasks && start_with_windows {
        format!(
            "{} and {} are registered",
            workers::task_name(workers::KEEPER),
            workers::task_name(workers::GUARD)
        )
    } else if tasks {
        "registered, but Start with Windows is off in Settings".to_string()
    } else if start_with_windows {
        "the sign-in tasks are missing".to_string()
    } else {
        "disabled in Settings".to_string()
    };

    vec![
        Check::new(
            "installed",
            "App installed",
            installed,
            if installed {
                exe.display().to_string()
            } else {
                format!("not installed at {}", exe.display())
            },
            true,
        ),
        Check::new(
            "shims",
            "Command shims",
            shims_ok(),
            format!(
                "opencode, opencode-keepr, doctor and worker commands in {}",
                paths::Paths::bin_dir().display()
            ),
            true,
        ),
        Check::new(
            "path",
            "User PATH",
            user_path_contains_bin(),
            format!(
                "{} should be on your user PATH",
                paths::Paths::bin_dir().display()
            ),
            true,
        ),
        Check::new(
            "tasks",
            "Start with Windows",
            tasks == start_with_windows,
            tasks_detail,
            true,
        ),
        Check::new(
            "keeper",
            "Background protection",
            off || keeper,
            if off {
                "protection is off".to_string()
            } else if keeper {
                "running".to_string()
            } else {
                "not running".to_string()
            },
            true,
        ),
        Check::new(
            "guard",
            "Auto-rotate guard",
            off || guard,
            if off {
                "protection is off".to_string()
            } else if guard {
                "running".to_string()
            } else {
                "not running".to_string()
            },
            true,
        ),
        Check::new(
            "port",
            "Local proxy",
            off || port_open,
            if off {
                "protection is off".to_string()
            } else if port_open {
                format!("127.0.0.1:{port} is open")
            } else {
                format!("nothing is listening on 127.0.0.1:{port}")
            },
            true,
        ),
        Check::new("warp", "Cloudflare WARP", warp_state, warp_detail, true),
        Check::new(
            "service",
            "OpenCode Desktop wiring",
            if off { !wired } else { wired },
            if off {
                if wired {
                    "OpenCode is still pointed at the local proxy while protection is off"
                        .to_string()
                } else {
                    "off; OpenCode uses your normal connection".to_string()
                }
            } else if wired {
                "service.json points at the local proxy".to_string()
            } else {
                "service.json does not point at the local proxy".to_string()
            },
            true,
        ),
    ]
}

pub fn failed(checks: &[Check]) -> usize {
    checks.iter().filter(|check| !check.ok).count()
}

/// Copy the running executable into the install folder, write the shims, update
/// PATH, register the tasks and start the workers.
pub fn install_or_repair() -> Result<String, String> {
    std::fs::create_dir_all(paths::Paths::bin_dir()).map_err(|err| err.to_string())?;
    let dest = installed_exe();
    let current =
        std::env::current_exe().map_err(|err| format!("could not find this exe: {err}"))?;
    if !same_path(&current, &dest) {
        std::fs::copy(&current, &dest).map_err(|err| {
            format!(
                "couldn't copy {} to {}: {err}",
                current.display(),
                dest.display()
            )
        })?;
    }

    for name in shim_names() {
        std::fs::write(paths::Paths::bin_dir().join(name), shim_body(name))
            .map_err(|err| format!("couldn't write {name}: {err}"))?;
    }

    let _ = persist_user_path(&paths::Paths::bin_dir());

    let start_with_windows = Settings::load().boolean(settings::keys::START_WITH_WINDOWS);
    workers::set_autostart_for(&dest, start_with_windows)?;

    let _ = workers::ensure_started(workers::KEEPER);
    let _ = workers::ensure_started(workers::GUARD);
    if paths::Paths::off_file().is_file() {
        let _ = service::wire(false);
    } else if workers::is_running(workers::KEEPER) {
        let _ = service::wire(true);
    }
    Ok(format!(
        "Installed and repaired in {}",
        paths::Paths::root().display()
    ))
}

/// Apply the repair for one check. Returns a human-readable result.
pub fn fix(check: &Check) -> Result<String, String> {
    match check.key {
        "installed" | "shims" | "path" | "tasks" => install_or_repair(),
        "keeper" => {
            if workers::ensure_started(workers::KEEPER) {
                Ok("Background protection started.".into())
            } else {
                Err("Background protection did not start. Open the logs.".into())
            }
        }
        "guard" => {
            if workers::ensure_started(workers::GUARD) {
                Ok("Auto-rotate guard started.".into())
            } else {
                Err("The guard did not start. Open the logs.".into())
            }
        }
        "port" => fix_port_conflict(),
        "warp" => {
            if warp::find_warp_cli().is_none() {
                return Err("Cloudflare WARP is not installed.".into());
            }
            let scope = crate::core::egress::scope();
            let _ = warp::apply_mode(&scope);
            let _ = warp::run_warp(&["connect"], std::time::Duration::from_secs(15));
            Ok("Asked WARP to connect.".into())
        }
        "service" => {
            let on = !paths::Paths::off_file().is_file();
            service::wire(on)?;
            Ok(if on {
                "OpenCode Desktop is wired to the local proxy.".into()
            } else {
                "OpenCode Desktop is back on its normal connection.".to_string()
            })
        }
        _ => Err("No automatic fix for this check.".into()),
    }
}

/// Run every failing fix in order and report how many were fixed.
pub fn fix_all() -> (usize, usize, Vec<String>) {
    let failing: Vec<Check> = checks().into_iter().filter(|check| !check.ok).collect();
    let total = failing.len();
    let mut fixed = 0;
    let mut notes = Vec::new();
    for check in failing {
        if !check.fixable {
            notes.push(format!("{}: needs your choice", check.name));
            continue;
        }
        match fix(&check) {
            Ok(note) => {
                fixed += 1;
                notes.push(format!("{}: {note}", check.name));
            }
            Err(err) => notes.push(format!("{}: {err}", check.name)),
        }
    }
    (fixed, total, notes)
}

fn port_owner(port: u16) -> Option<u32> {
    let mut cmd = Command::new("netstat.exe");
    cmd.args(["-ano", "-p", "tcp"])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let output = cmd.output().ok()?;
    let text = String::from_utf8_lossy(&output.stdout);
    for line in text.lines() {
        let columns: Vec<&str> = line.split_whitespace().collect();
        if columns.len() < 5 || !columns[0].eq_ignore_ascii_case("TCP") {
            continue;
        }
        if columns[1].ends_with(&format!(":{port}"))
            && columns[3].eq_ignore_ascii_case("LISTENING")
            && let Ok(pid) = columns[4].parse()
        {
            return Some(pid);
        }
    }
    None
}

fn process_name(pid: u32) -> String {
    let filter = format!("PID eq {pid}");
    let mut cmd = Command::new("tasklist.exe");
    cmd.args(["/FI", &filter, "/FO", "CSV", "/NH"])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let Ok(output) = cmd.output() else {
        return String::new();
    };
    let text = String::from_utf8_lossy(&output.stdout);
    text.split(',')
        .next()
        .map(|name| name.trim_matches('"').to_string())
        .unwrap_or_default()
}

fn owns_the_port(name: &str, _pid: u32) -> bool {
    name.eq_ignore_ascii_case("opencode-keepr.exe")
}

fn fix_port_conflict() -> Result<String, String> {
    let port = paths::service_proxy_port();
    let Some(pid) = port_owner(port) else {
        if workers::ensure_started(workers::KEEPER) {
            return Ok(format!(
                "Port {port} was free; background protection is starting."
            ));
        }
        return Err(format!(
            "Nothing owns port {port}, and the keeper did not start."
        ));
    };
    let name = process_name(pid);
    if !owns_the_port(&name, pid) {
        return Err(format!(
            "Port {port} is held by {name} (PID {pid}); opencode-keepr will not kill another program."
        ));
    }
    let mut cmd = Command::new("taskkill.exe");
    cmd.args(["/PID", &pid.to_string(), "/F"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let _ = cmd.status();
    std::thread::sleep(std::time::Duration::from_millis(500));
    if workers::ensure_started(workers::KEEPER) {
        Ok(format!(
            "Stopped the old listener ({name}, PID {pid}) and restarted protection."
        ))
    } else {
        Err(format!(
            "Stopped {name} (PID {pid}), but the keeper did not restart."
        ))
    }
}

pub fn diagnostics() -> String {
    let out = diagnostics_text();
    let path = paths::Paths::root().join("diagnostics.txt");
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::fs::write(&path, &out);
    out
}

/// Build the report without touching the data folder; used by diagnostics()
/// and by the unit test so `cargo test` cannot write into a real install.
fn diagnostics_text() -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "opencode-keepr {} diagnostics\n{}\n\n",
        env!("CARGO_PKG_VERSION"),
        utc_date()
    ));
    out.push_str(&format!("data: {}\n", paths::Paths::root().display()));
    out.push_str(&format!(
        "proxy: 127.0.0.1:{}\n",
        paths::service_proxy_port()
    ));
    out.push_str(&format!(
        "settings: {}\n\n",
        paths::Paths::settings().display()
    ));
    for check in checks() {
        out.push_str(&format!(
            "[{}] {:<28} {}\n",
            if check.ok { "ok" } else { "!!" },
            check.name,
            check.detail
        ));
    }
    out.push_str("\n--- last keeper lines ---\n");
    out.push_str(&tail(&paths::Paths::keeper_log(), 60));
    out.push_str("\n--- last guard lines ---\n");
    out.push_str(&tail(&paths::Paths::guard_log(), 80));
    redact_secrets(&out)
}

fn utc_date() -> String {
    // Civil date (UTC) from a Unix timestamp, without a date crate.
    let days = paths::unix_now().div_euclid(86_400) as i64;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    format!("{:04}-{:02}-{:02}", if m <= 2 { y + 1 } else { y }, m, d)
}

fn tail(path: &Path, lines: usize) -> String {
    let Ok(bytes) = std::fs::read(path) else {
        return format!("(no log at {})\n", path.display());
    };
    let text = String::from_utf8_lossy(&bytes);
    let all: Vec<&str> = text.lines().collect();
    let start = all.len().saturating_sub(lines);
    all[start..].join("\n") + "\n"
}

fn is_token_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-'
}

fn is_secret_key(token: &str) -> bool {
    let lower = token.to_ascii_lowercase();
    if lower.contains("apikey") || lower.contains("api_key") || lower.contains("api-key") {
        return true;
    }
    lower.split(['_', '-']).any(|seg| {
        matches!(
            seg,
            "token"
                | "password"
                | "passwd"
                | "secret"
                | "credential"
                | "credentials"
                | "authorization"
                | "cookie"
        )
    })
}

/// Replace credentials that may leak into log tails or check details:
/// URL userinfo (`scheme://user:pass@host`), `key=value` secrets, and
/// `Bearer`/`Basic` auth values. The real log files are not touched.
fn redact_secrets(text: &str) -> String {
    let mut out = redact_url_userinfo(text);
    out = redact_bearer(&out);
    redact_key_values(&out)
}

fn redact_url_userinfo(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < bytes.len() {
        if text[i..].starts_with("://") {
            let seg_start = i + 3;
            let mut j = seg_start;
            while j < bytes.len()
                && !matches!(
                    bytes[j],
                    b'/' | b' ' | b'\t' | b'"' | b'\'' | b'<' | b'>' | b'\n' | b'\r'
                )
            {
                j += 1;
            }
            let segment = &text[seg_start..j];
            match segment.rfind('@') {
                Some(at) if segment[..at].contains(':') => {
                    out.push_str("://***");
                    out.push_str(&segment[at..]);
                }
                _ => out.push_str(&text[i..j]),
            }
            i = j;
        } else {
            let ch_len = text[i..].chars().next().map(char::len_utf8).unwrap_or(1);
            out.push_str(&text[i..i + ch_len]);
            i += ch_len;
        }
    }
    out
}

fn redact_bearer(text: &str) -> String {
    let lower = text.to_ascii_lowercase();
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < bytes.len() {
        let rest = &lower[i..];
        let word_len = if rest.starts_with("bearer ") {
            Some(7)
        } else if rest.starts_with("basic ") {
            Some(6)
        } else {
            None
        };
        if let Some(word_len) = word_len {
            out.push_str(&text[i..i + word_len]);
            let mut j = i + word_len;
            while j < bytes.len() && (bytes[j] == b' ' || bytes[j] == b'\t') {
                j += 1;
            }
            out.push_str(&text[i + word_len..j]);
            let value_start = j;
            while j < bytes.len()
                && !matches!(
                    bytes[j],
                    b' ' | b'\t' | b',' | b';' | b'"' | b'\'' | b'\n' | b'\r'
                )
            {
                j += 1;
            }
            if j > value_start {
                out.push_str("***");
            }
            i = j;
        } else {
            let ch_len = text[i..].chars().next().map(char::len_utf8).unwrap_or(1);
            out.push_str(&text[i..i + ch_len]);
            i += ch_len;
        }
    }
    out
}

fn redact_key_values(text: &str) -> String {
    let mut out = text.lines().map(redact_line).collect::<Vec<_>>().join("\n");
    if text.ends_with('\n') {
        out.push('\n');
    }
    out
}

fn redact_line(line: &str) -> String {
    let bytes = line.as_bytes();
    let mut out = String::with_capacity(line.len());
    let mut i = 0;
    while i < bytes.len() {
        if !is_token_byte(bytes[i]) {
            let ch_len = line[i..].chars().next().map(char::len_utf8).unwrap_or(1);
            out.push_str(&line[i..i + ch_len]);
            i += ch_len;
            continue;
        }
        let start = i;
        while i < bytes.len() && is_token_byte(bytes[i]) {
            i += 1;
        }
        let token = &line[start..i];
        // Look ahead for `=` or `:` (allowing one quote pair, JSON style).
        let mut j = i;
        while j < bytes.len() && (bytes[j] == b' ' || bytes[j] == b'\t') {
            j += 1;
        }
        if j < bytes.len() && (bytes[j] == b'"' || bytes[j] == b'\'') {
            j += 1;
            while j < bytes.len() && (bytes[j] == b' ' || bytes[j] == b'\t') {
                j += 1;
            }
        }
        if !is_secret_key(token) || j >= bytes.len() || (bytes[j] != b'=' && bytes[j] != b':') {
            out.push_str(token);
            continue;
        }
        out.push_str(&line[start..=j]);
        let mut k = j + 1;
        while k < bytes.len() && (bytes[k] == b' ' || bytes[k] == b'\t') {
            k += 1;
        }
        out.push_str(&line[j + 1..k]);
        if k < bytes.len() && (bytes[k] == b'"' || bytes[k] == b'\'') {
            out.push_str(&line[k..k + 1]);
            k += 1;
        }
        let value_start = k;
        while k < bytes.len()
            && !matches!(
                bytes[k],
                b' ' | b'\t' | b',' | b';' | b'"' | b'\'' | b']' | b'}' | b')'
            )
        {
            k += 1;
        }
        if k > value_start {
            out.push_str("***");
        }
        i = k;
    }
    out
}

/// Run `setup` work off the UI thread and report back through a channel.
#[allow(dead_code)]
pub fn run_async<T, F>(work: F) -> mpsc::Receiver<Result<T, String>>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, String> + Send + 'static,
{
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(work());
    });
    rx
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shim_table_is_complete() {
        let names = shim_names();
        assert_eq!(names.len(), 7);
        for name in names {
            assert!(shim_body(name).contains("opencode-keepr.exe"), "{name}");
        }
    }

    #[test]
    fn same_path_ignores_case_and_trailing_slash() {
        assert!(same_path(
            Path::new(r"C:\Users\me\AppData\Local\opencode-keepr\bin\"),
            Path::new(r"c:\users\me\appdata\local\opencode-keepr\bin")
        ));
    }

    #[test]
    fn diagnostics_mentions_the_proxy() {
        let text = diagnostics_text();
        assert!(text.contains("127.0.0.1:"));
        assert!(text.contains("opencode-keepr"));
    }

    #[test]
    fn diagnostics_redact_secrets() {
        let redacted = redact_secrets("proxy http://user:hunter2@127.0.0.1:41987 done");
        assert!(!redacted.contains("hunter2"), "{redacted}");
        assert!(
            redacted.contains("http://***@127.0.0.1:41987"),
            "{redacted}"
        );

        let redacted = redact_secrets("api_key=abc123 rest");
        assert!(!redacted.contains("abc123"), "{redacted}");
        assert!(redacted.contains("api_key=***"), "{redacted}");

        let redacted = redact_secrets("Authorization: Bearer xyz789");
        assert!(!redacted.contains("xyz789"), "{redacted}");

        let redacted = redact_secrets("password: hunter2");
        assert!(!redacted.contains("hunter2"), "{redacted}");

        let clean = redact_secrets("keyboard_layout=abc monkey=banana");
        assert_eq!(clean, "keyboard_layout=abc monkey=banana");
    }
}
