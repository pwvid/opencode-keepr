//! Blocking helpers around `warp-cli`, `netsh` and Cloudflare's trace endpoint.
//!
//! WARP is the only egress in v1. App-only ("isolated") mode uses WARP's local
//! SOCKS5 proxy on port 40000; whole-PC ("tun") mode uses WARP's tunnel adapter.

use std::net::Ipv6Addr;
use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::core::egress;
use crate::core::log;
use crate::core::paths::{self, Paths};

pub const WARP_PROXY_PORT: u16 = 40000;

#[derive(Clone, Debug, Default)]
pub struct WarpStatus {
    pub connected: bool,
    pub mode: String,
    #[allow(dead_code)] // kept for diagnostics
    pub raw: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Trace {
    pub ip: String,
    pub warp: String,
    pub colo: String,
}

pub fn find_warp_cli() -> Option<PathBuf> {
    if let Ok(path) = std::env::var("OUC_WARP_BIN") {
        let path = PathBuf::from(path);
        if path.is_file() {
            return Some(path);
        }
    }

    let local = paths::local_app_data();
    let candidates = [
        PathBuf::from(r"C:\Program Files\Cloudflare\Cloudflare WARP\warp-cli.exe"),
        PathBuf::from(r"C:\Program Files (x86)\Cloudflare\Cloudflare WARP\warp-cli.exe"),
        local
            .join("Cloudflare")
            .join("Cloudflare WARP")
            .join("warp-cli.exe"),
    ];
    for candidate in candidates {
        if candidate.is_file() {
            return Some(candidate);
        }
    }

    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        let candidate = dir.join("warp-cli.exe");
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn hidden_command(program: impl AsRef<std::ffi::OsStr>) -> Command {
    let mut cmd = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

/// Run a command with a hard timeout, returning its success flag and output.
fn run(
    program: impl AsRef<std::ffi::OsStr>,
    args: &[&str],
    timeout: Duration,
) -> Option<(bool, String)> {
    let mut child = hidden_command(program)
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .ok()?;

    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(25)),
            Err(_) => return None,
        }
    };

    let output = child.wait_with_output().ok()?;
    let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
    if text.trim().is_empty() {
        text = String::from_utf8_lossy(&output.stderr).into_owned();
    }
    Some((status.success(), text))
}

/// Invoke `warp-cli` with `--accept-tos` first, then plainly. Returns whether it
/// exited 0 and whatever it printed.
pub fn run_warp(args: &[&str], timeout: Duration) -> (bool, String) {
    let Some(cli) = find_warp_cli() else {
        return (false, "warp-cli not found".into());
    };

    let mut last = String::new();
    for prefix in [Some("--accept-tos"), None] {
        let mut full: Vec<&str> = Vec::with_capacity(args.len() + 1);
        if let Some(flag) = prefix {
            full.push(flag);
        }
        full.extend_from_slice(args);
        if let Some((true, text)) = run(&cli, &full, timeout) {
            return (true, text);
        }
        last = format!("warp-cli {} failed", args.join(" "));
    }
    (false, last)
}

pub fn status() -> Result<WarpStatus, String> {
    let cli = find_warp_cli().ok_or_else(|| "warp-cli not found".to_string())?;

    if let Some((_, text)) = run(&cli, &["-j", "status"], Duration::from_secs(5))
        && let Some(mut status) = parse_json_status(&text)
    {
        if status.mode.is_empty()
            && let Some((_, settings)) = run(&cli, &["-j", "settings"], Duration::from_secs(5))
        {
            status.mode = parse_json_mode(&settings).unwrap_or_default();
        }
        return Ok(status);
    }

    if let Some((_, text)) = run(&cli, &["status"], Duration::from_secs(5)) {
        return Ok(parse_text_status(&text));
    }

    Err("warp-cli did not answer".into())
}

fn parse_json_status(text: &str) -> Option<WarpStatus> {
    let start = text.find('{')?;
    let end = text.rfind('}')?;
    let value: Value = serde_json::from_str(&text[start..=end]).ok()?;
    let raw = value
        .get("status")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string();
    let connected = raw.eq_ignore_ascii_case("connected");
    let mode = value
        .get("reason")
        .and_then(|r| r.get("SettingsChanged"))
        .and_then(|s| s.get("current"))
        .and_then(|c| c.get("operation_mode"))
        .and_then(setting_string)
        .unwrap_or_default();
    Some(WarpStatus {
        connected,
        mode,
        raw,
    })
}

fn parse_json_mode(text: &str) -> Option<String> {
    let value: Value = serde_json::from_str(text).ok()?;
    value
        .get("settings")
        .and_then(|settings| settings.get("operation_mode"))
        .and_then(setting_string)
}

fn setting_string(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.to_ascii_lowercase()),
        Value::Object(map) => Some(
            map.keys()
                .map(String::as_str)
                .collect::<Vec<_>>()
                .join(",")
                .to_ascii_lowercase(),
        ),
        _ => None,
    }
}

fn parse_text_status(text: &str) -> WarpStatus {
    let mut connected = false;
    let mut raw = String::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if raw.is_empty() {
            raw = line.to_string();
        }
        let lower = line.to_ascii_lowercase();
        if lower.contains("connected") && !lower.contains("disconnected") {
            connected = true;
            raw = line.to_string();
            break;
        }
    }
    WarpStatus {
        connected,
        mode: String::new(),
        raw,
    }
}

pub fn settings() -> Option<Value> {
    let (ok, text) = run_warp(&["-j", "settings"], Duration::from_secs(6));
    if !ok {
        return None;
    }
    let start = text.find('{')?;
    let end = text.rfind('}')?;
    let value: Value = serde_json::from_str(&text[start..=end]).ok()?;
    value.get("settings").cloned().or(Some(value))
}

pub fn protocol() -> String {
    settings()
        .and_then(|s| s.get("warp_tunnel_protocol").and_then(setting_string))
        .unwrap_or_default()
}

pub fn ensure_protocol(desired: &str) -> bool {
    let want = if desired.eq_ignore_ascii_case("masque") {
        "MASQUE"
    } else {
        "WireGuard"
    };
    if protocol().eq_ignore_ascii_case(desired) {
        return true;
    }
    run_warp(
        &["tunnel", "protocol", "set", want],
        Duration::from_secs(10),
    )
    .0
}

/// Put WARP into the operation mode the scope needs. Does not connect.
pub fn apply_mode(scope: &str) -> bool {
    let Some(current) = settings() else {
        return false;
    };
    let mode = current
        .get("operation_mode")
        .and_then(setting_string)
        .unwrap_or_default();

    if scope == "tun" {
        if mode != "warp" {
            let _ = run_warp(&["mode", "warp"], Duration::from_secs(10));
        }
        return true;
    }

    ensure_protocol("masque");
    let port = current
        .get("proxy_port")
        .map(|p| p.to_string())
        .unwrap_or_default();
    if port.trim_matches('"') != WARP_PROXY_PORT.to_string() {
        let _ = run_warp(
            &["proxy", "port", &WARP_PROXY_PORT.to_string()],
            Duration::from_secs(10),
        );
    }
    if mode != "proxy" {
        let _ = run_warp(&["mode", "proxy"], Duration::from_secs(10));
    }
    true
}

fn log(message: impl AsRef<str>) {
    log::append(&Paths::keeper_log(), message);
}

/// Full tunnel resets (endpoint reset + rotate-keys) are expensive and can
/// leave WARP registration half-reset ("accept its terms" again) when they
/// run back-to-back. The keeper tick calls `ensure_connected` every 45 s,
/// so a flapping tunnel would otherwise be reset on every tick. Throttle
/// to one full reset per 5 minutes; reconnect-only attempts stay free.
const FULL_RESET_GAP: Duration = Duration::from_secs(300);

fn full_reset_allowed() -> bool {
    use std::sync::atomic::{AtomicU64, Ordering};
    static LAST: AtomicU64 = AtomicU64::new(0);
    let now = crate::core::paths::unix_now();
    let last = LAST.load(Ordering::Relaxed);
    if !reset_due(last, now, FULL_RESET_GAP.as_secs()) {
        return false;
    }
    LAST.store(now, Ordering::Relaxed);
    true
}

/// Pure throttle decision (unit-tested without clock or statics).
fn reset_due(last_reset: u64, now: u64, gap_secs: u64) -> bool {
    last_reset == 0 || now.saturating_sub(last_reset) >= gap_secs
}

/// Verify WARP is connected, repairing it if needed. Respects the pause lock.
pub fn ensure_connected(scope: &str) -> bool {
    if find_warp_cli().is_none() {
        return false;
    }
    let Ok(current) = status() else {
        return false;
    };
    if current.connected {
        return true;
    }

    let raw_lower = current.raw.to_ascii_lowercase();
    if raw_lower.contains("connecting") {
        for _ in 0..8 {
            std::thread::sleep(Duration::from_secs(1));
            if status().map(|s| s.connected).unwrap_or(false) {
                return true;
            }
        }
    }

    if crate::core::pause::is_paused() {
        return false;
    }

    if scope == "tun" {
        if !current.mode.contains("warp") {
            let _ = run_warp(&["mode", "warp"], Duration::from_secs(10));
        }
    } else if !current.mode.contains("proxy") {
        apply_mode(scope);
    } else {
        ensure_protocol("masque");
    }

    let _ = run_warp(&["connect"], Duration::from_secs(15));
    for _ in 0..8 {
        std::thread::sleep(Duration::from_secs(1));
        if status().map(|s| s.connected).unwrap_or(false) {
            return true;
        }
    }

    if crate::core::pause::is_paused() {
        return false;
    }
    if !full_reset_allowed() {
        // Just reset recently: a reconnect-only pass is enough this tick.
        // Back-to-back full resets can leave registration half-reset.
        let _ = run_warp(&["connect"], Duration::from_secs(15));
        for _ in 0..8 {
            std::thread::sleep(Duration::from_secs(1));
            if status().map(|s| s.connected).unwrap_or(false) {
                return true;
            }
        }
        return false;
    }
    log(if scope == "tun" {
        "TUN tunnel disconnected — rotating keys & reconnecting"
    } else {
        "isolated tunnel disconnected — rotating keys & reconnecting"
    });
    let _ = run_warp(&["tunnel", "endpoint", "reset"], Duration::from_secs(15));
    let _ = run_warp(&["tunnel", "rotate-keys"], Duration::from_secs(15));
    apply_mode(scope);
    let _ = run_warp(&["connect"], Duration::from_secs(15));
    for _ in 0..8 {
        std::thread::sleep(Duration::from_secs(1));
        if status().map(|s| s.connected).unwrap_or(false) {
            return true;
        }
    }

    if raw_lower.contains("registration missing") || raw_lower.contains("not registered") {
        log("registration missing — registering a fresh WARP client");
        let _ = run_warp(&["registration", "new"], Duration::from_secs(30));
        apply_mode(scope);
        let _ = run_warp(&["connect"], Duration::from_secs(15));
        std::thread::sleep(Duration::from_secs(3));
        return status().map(|s| s.connected).unwrap_or(false);
    }

    false
}

/// Read the active global IPv6 address of the WARP adapter.
pub fn local_v6() -> Option<Ipv6Addr> {
    if let Some(addr) = netsh_v6(&["interface", "ipv6", "show", "addresses", "CloudflareWARP"])
        .and_then(|text| paths::first_global_v6(&text))
    {
        return Some(addr);
    }

    netsh_v6(&["interface", "ipv6", "show", "addresses"])
        .and_then(|text| paths::first_cloudflare_v6(&text))
}

fn netsh_v6(args: &[&str]) -> Option<String> {
    let output = hidden_command("netsh")
        .args(args)
        .stdin(std::process::Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&output.stdout).into_owned())
}

pub fn is_admin() -> bool {
    #[cfg(windows)]
    {
        // SAFETY: IsUserAnAdmin has no arguments and no lifetime requirements.
        unsafe { windows::Win32::UI::Shell::IsUserAnAdmin().as_bool() }
    }
    #[cfg(not(windows))]
    {
        false
    }
}

fn find_curl() -> Option<PathBuf> {
    let system_root = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    let bundled = system_root.join("System32").join("curl.exe");
    if bundled.is_file() {
        return Some(bundled);
    }
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join("curl.exe"))
        .find(|candidate| candidate.is_file())
}

/// Ask Cloudflare what it sees for traffic sent through the selected route.
/// In psiphon mode the trace goes through the Psiphon HTTP proxy instead;
/// `scope` is then ignored and the warp field will read `off` (the tunnel
/// is Psiphon, not WARP) — callers treat a present IP as proven there.
pub fn trace(scope: &str, timeout: u64) -> Option<Trace> {
    let curl = find_curl()?;
    let endpoints = [
        "https://opencode.ai/cdn-cgi/trace",
        "https://cloudflare.com/cdn-cgi/trace",
        "https://1.1.1.1/cdn-cgi/trace",
    ];
    let psiphon_mode = crate::core::egress::load().is_psiphon();
    for endpoint in endpoints {
        let mut cmd = hidden_command(&curl);
        if psiphon_mode {
            let proxy = format!("http://127.0.0.1:{}", crate::core::psiphon::http_port());
            cmd.args(["-x", &proxy]);
        } else if scope == "tun" {
            cmd.args(["--noproxy", "*"]);
        } else {
            cmd.args(["-x", "socks5h://127.0.0.1:40000"]);
        }
        cmd.args(["-s", "-m", &timeout.to_string(), endpoint]);
        let output = cmd
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .output()
            .ok()?;
        let text = String::from_utf8_lossy(&output.stdout);
        if let Some(trace) = parse_trace(&text) {
            return Some(trace);
        }
    }
    None
}

fn parse_trace(text: &str) -> Option<Trace> {
    let mut trace = Trace::default();
    for line in text.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        match key {
            "ip" => trace.ip = value.trim().to_string(),
            "warp" => trace.warp = value.trim().to_string(),
            "colo" => trace.colo = value.trim().to_string(),
            _ => {}
        }
    }
    (!trace.ip.is_empty()).then_some(trace)
}

/// The IP OpenCode's traffic leaves with. Only an answer Cloudflare marks
/// `warp=on`/`warp=plus` counts; never fall back to a direct/own-IP check here,
/// because that would report the user's real address as a successful tunnel.
pub fn egress_ip(scope: &str, timeout: u64) -> Option<String> {
    let trace = trace(scope, timeout)?;
    egress::record_path(&trace);
    if crate::core::egress::load().is_psiphon() {
        // The Psiphon exit is not WARP; a trace that came back through the
        // Psiphon proxy proves the path regardless of the warp field.
        (!trace.ip.is_empty()).then_some(trace.ip)
    } else if trace.warp == "on" || trace.warp == "plus" {
        Some(trace.ip)
    } else {
        None
    }
}

/// Reconnect WARP, then reset the tunnel, checking that traffic really uses it.
pub fn repair_leaking(scope: &str) -> bool {
    let steps: [(&str, &[&[&str]]); 2] = [
        ("reconnecting WARP", &[&["disconnect"], &["connect"]]),
        (
            "resetting the WARP tunnel",
            &[
                &["disconnect"],
                &["tunnel", "endpoint", "reset"],
                &["tunnel", "rotate-keys"],
                &["connect"],
            ],
        ),
    ];
    for (label, commands) in steps {
        log(format!("WARP leak repair: {label}"));
        for command in commands {
            let _ = run_warp(command, Duration::from_secs(20));
            if *command == ["disconnect"] {
                std::thread::sleep(Duration::from_secs(1));
            }
        }
        if scope == "isolated" {
            apply_mode(scope);
        }
        for _ in 0..10 {
            std::thread::sleep(Duration::from_millis(1500));
            if !status().map(|s| s.connected).unwrap_or(false) {
                continue;
            }
            let Some(trace) = trace(scope, 6) else {
                continue;
            };
            egress::record_path(&trace);
            if trace.warp == "on" || trace.warp == "plus" {
                log("WARP leak repair: fixed, traffic goes through WARP again");
                return true;
            }
            if trace.warp == "off" {
                break;
            }
        }
    }
    log(
        "WARP leak repair: still not fixed. OpenCode is blocked instead of using your own IP. \
         Try 'Repair WARP' or restart Cloudflare WARP.",
    );
    false
}

/// One manual WARP rotation. Returns the new egress IP when it changed successfully.
pub fn hop_once(scope: &str, max_reg_tries: u32) -> Option<String> {
    let _ = run_warp(&["tunnel", "rotate-keys"], Duration::from_secs(20));
    let _ = run_warp(&["tunnel", "endpoint", "reset"], Duration::from_secs(20));
    let _ = run_warp(&["disconnect"], Duration::from_secs(15));
    std::thread::sleep(Duration::from_secs(1));
    let _ = run_warp(&["connect"], Duration::from_secs(15));

    let mut leaks = 0u32;
    for _ in 0..8 {
        std::thread::sleep(Duration::from_millis(1500));
        if !status().map(|s| s.connected).unwrap_or(false) {
            continue;
        }
        if let Some(ip) = egress_ip(scope, 5) {
            egress::bump_epoch();
            return Some(ip);
        }
        if egress::path_leaking(30) {
            leaks += 1;
            if leaks == 2 || leaks == 5 {
                let _ = run_warp(&["disconnect"], Duration::from_secs(15));
                std::thread::sleep(Duration::from_secs(1));
                let _ = run_warp(&["connect"], Duration::from_secs(15));
            }
            continue;
        }
        if let Some(addr) = local_v6()
            && paths::is_cloudflare_v6(&addr)
        {
            egress::bump_epoch();
            return Some(addr.to_string());
        }
    }

    let Ok(current) = status() else {
        return None;
    };
    let raw_lower = current.raw.to_ascii_lowercase();
    if !current.connected
        && (raw_lower.contains("registration missing") || raw_lower.contains("not registered"))
    {
        let mut registered = false;
        for _ in 0..max_reg_tries {
            if run_warp(&["registration", "new"], Duration::from_secs(30)).0 {
                registered = true;
                break;
            }
            std::thread::sleep(Duration::from_secs(4));
        }
        if !registered {
            return None;
        }
    }

    apply_mode(scope);
    let _ = run_warp(&["connect"], Duration::from_secs(15));
    let started = Instant::now();
    loop {
        std::thread::sleep(Duration::from_secs(2));
        if let Ok(current) = status() {
            if current.connected {
                if let Some(ip) = egress_ip(scope, 5) {
                    egress::bump_epoch();
                    return Some(ip);
                }
                if let Some(addr) = local_v6()
                    && paths::is_cloudflare_v6(&addr)
                {
                    egress::bump_epoch();
                    return Some(addr.to_string());
                }
            }
            let waited = started.elapsed().as_secs();
            let connecting = current.raw.to_ascii_lowercase().contains("connecting");
            if waited >= 45 || (waited >= 16 && !connecting) {
                return None;
            }
        } else {
            return None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_json_status() {
        let text = r#"{"status":"Connected","reason":{"SettingsChanged":{"current":{"operation_mode":"warp"}}}}"#;
        let status = parse_json_status(text).unwrap();
        assert!(status.connected);
        assert_eq!(status.mode, "warp");
    }

    #[test]
    fn parses_text_status() {
        let status = parse_text_status("Status update: Connected\n");
        assert!(status.connected);
        let status = parse_text_status("Status update: Disconnected\n");
        assert!(!status.connected);
    }

    #[test]
    fn full_reset_is_throttled() {
        assert!(reset_due(0, 1_000, 300)); // never reset: due
        assert!(!reset_due(1_000, 1_100, 300)); // just reset: not due
        assert!(reset_due(1_000, 1_300, 300)); // gap boundary: due
        assert!(reset_due(1_000, 5_000, 300));
    }

    #[test]
    fn parses_trace() {
        let trace = parse_trace("ip=2606:4700:110::1\nwarp=on\ncolo=FRA\n").unwrap();
        assert_eq!(trace.ip, "2606:4700:110::1");
        assert_eq!(trace.warp, "on");
        assert_eq!(trace.colo, "FRA");
    }
}
