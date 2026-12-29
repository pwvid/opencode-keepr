//! Psiphon as an egress mode, ported from OpenCode Infinite's
//! `plugin/sidecar/vendor/infinite-core/src/engine/psiphon.rs`.
//!
//! Psiphon's Windows client is a shell around `psiphon-tunnel-core.exe`:
//! given a JSON config with the network's public bootstrap values it opens
//! a local HTTP proxy. No GUI, no system proxy change, no driver. The
//! bootstrap values are the ones the public client embeds and identify
//! the client to the network; they are not credentials.
//!
//! keepr does not bundle the core binary. It is found (in order) via
//! `OPENCODE_PSIPHON_CORE`, the official app's install folders, PATH, or
//! borrowed from a running official Psiphon app (registry
//! `PsiphonProxyInfo` port).

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::core::paths::{self, Paths};

pub const PSIPHON_HTTP_PORT: u16 = 18121;

const CLIENT_VERSION: &str = "45";
const PROPAGATION_CHANNEL_ID: &str = "92AACC5BABE0944C";
const SPONSOR_ID: &str = "1BC527D3D09985CF";
const REMOTE_SERVER_LIST_SIGNATURE_PUBLIC_KEY: &str = "MIICIDANBgkqhkiG9w0BAQEFAAOCAg0AMIICCAKCAgEAt7Ls+/39r+T6zNW7GiVpJfzq/xvL9SBH5rIFnk0RXYEYavax3WS6HOD35eTAqn8AniOwiH+DOkvgSKF2caqk/y1dfq47Pdymtwzp9ikpB1C5OfAysXzBiwVJlCdajBKvBZDerV1cMvRzCKvKmRmvDmHgphQQ7WfXIGbRbmmk6opMBh3roE42KcotLFtqp0RRwLtcBRNtCdsrVsjiI1Lqz/lH+T61sGjSjQ3CHMuZYSQJZo/KrvzgQXpkaCTdbObxHqb6/+i1qaVOfEsvjoiyzTxJADvShtJGi1OgeF5WrxmvA==";
const SERVER_ENTRY_SIGNATURE_PUBLIC_KEY: &str = "sHuUVTWaRyh5pZwy4UguSgkwmBe0EHtJJkoF5WrxmvA=";

const REMOTE_SERVER_LIST_URLS: &[(&str, i64, bool)] = &[
    (
        "aHR0cHM6Ly9zMy5hbWF6b25hd3MuY29tL3BzaXBob24vd2ViL21qcjQtcDIzci1wdXdsL3NlcnZlcl9saXN0X2NvbXByZXNzZWQ=",
        0,
        false,
    ),
    (
        "aHR0cHM6Ly93d3cucmFjZWVnZ3V4ZGFzLmNvbS93ZWIvbWpyNC1wMjNyLXB1d2wvc2VydmVyX2xpc3RfY29tcHJlc3NlZA==",
        2,
        true,
    ),
    (
        "aHR0cHM6Ly93d3cuc3lzdGVtc2FmYXJpdW5pdmVyc2l0eWRlYnQuY29tL3dlYi9tanI0LXAyM3ItcHV3bC9zZXJ2ZXJfbGlzdF9jb21wcmVzc2Vk",
        2,
        true,
    ),
    (
        "aHR0cHM6Ly93d3cuYmxvZ3NmbWNhbmNlcmNpdGl6ZW4uY29tL3dlYi9tanI0LXAyM3ItcHV3bC9zZXJ2ZXJfbGlzdF9jb21wcmVzc2Vk",
        2,
        true,
    ),
];

const OBFUSCATED_SERVER_LIST_ROOT_URLS: &[(&str, i64, bool)] = &[
    (
        "aHR0cHM6Ly9zMy5hbWF6b25hd3MuY29tL3BzaXBob24vd2ViL21qcjQtcDIzci1wdXdsL29zbA==",
        0,
        false,
    ),
    (
        "aHR0cHM6Ly93d3cucmFjZWVnZ3V4ZGFzLmNvbS93ZWIvbWpyNC1wMjNyLXB1d2wvb3Ns",
        2,
        true,
    ),
    (
        "aHR0cHM6Ly93d3cuc3lzdGVtc2FmYXJpdW5pdmVyc2l0eWRlYnQuY29tL3dlYi9tanI0LXAyM3ItcHV3bC9vc2w=",
        2,
        true,
    ),
    (
        "aHR0cHM6Ly93d3cuYmxvZ3NmbWNhbmNlcmNpdGl6ZW4uY29tL3dlYi9tanI0LXAyM3ItcHV3bC9vc2w=",
        2,
        true,
    ),
];

/// Regions the network offers; rotation walks a random other region.
pub const REGIONS: &[&str] = &[
    "AT", "AU", "BE", "BR", "CA", "CH", "CZ", "DE", "DK", "ES", "FI", "FR", "GB", "HK", "IE", "IN",
    "IT", "JP", "KR", "MX", "NL", "NO", "NZ", "PL", "RO", "RS", "SE", "SG", "SK", "US", "ZA",
];

static CHILD: Mutex<Option<Child>> = Mutex::new(None);
static APP_PORT: std::sync::atomic::AtomicU16 = std::sync::atomic::AtomicU16::new(0);

/// The port the Psiphon HTTP proxy answers on: the official app's borrowed
/// port while it runs, else our core's fixed port.
pub fn http_port() -> u16 {
    let borrowed = APP_PORT.load(std::sync::atomic::Ordering::Relaxed);
    if borrowed != 0 {
        borrowed
    } else {
        PSIPHON_HTTP_PORT
    }
}

fn data_dir() -> PathBuf {
    Paths::lane_dir().join("psiphon")
}

fn config_path() -> PathBuf {
    Paths::lane_dir().join("psiphon.config.json")
}

fn url_entries(list: &[(&str, i64, bool)]) -> Value {
    Value::Array(
        list.iter()
            .map(|(url, after, skip)| {
                json!({ "URL": url, "OnlyAfterAttempts": after, "SkipVerify": skip })
            })
            .collect(),
    )
}

fn write_config(region: &str) -> Result<PathBuf, String> {
    let data = data_dir();
    std::fs::create_dir_all(&data).map_err(|e| format!("Psiphon data directory: {e}"))?;
    let mut config = json!({
        "ClientPlatform": "Windows",
        "ClientVersion": CLIENT_VERSION,
        "PropagationChannelId": PROPAGATION_CHANNEL_ID,
        "SponsorId": SPONSOR_ID,
        "RemoteServerListURLs": url_entries(REMOTE_SERVER_LIST_URLS),
        "ObfuscatedServerListRootURLs": url_entries(OBFUSCATED_SERVER_LIST_ROOT_URLS),
        "RemoteServerListSignaturePublicKey": REMOTE_SERVER_LIST_SIGNATURE_PUBLIC_KEY,
        "ServerEntrySignaturePublicKey": SERVER_ENTRY_SIGNATURE_PUBLIC_KEY,
        "DataRootDirectory": data.to_string_lossy(),
        "EmitDiagnosticNotices": true,
        "UseIndistinguishableTLS": true,
        "DisableTactics": false,
        "LocalHttpProxyPort": PSIPHON_HTTP_PORT,
        "DisableLocalHttpProxy": false,
        "LocalSocksProxyPort": 0,
        "DisableLocalSocksProxy": true,
    });
    if !region.is_empty() {
        config["EgressRegion"] = Value::String(region.to_uppercase());
    }
    let path = config_path();
    std::fs::write(
        &path,
        serde_json::to_string(&config).map_err(|e| e.to_string())?,
    )
    .map_err(|e| format!("Psiphon config: {e}"))?;
    Ok(path)
}

/// The official app publishes its proxy port in the registry while running.
pub fn app_port() -> Option<u16> {
    #[cfg(windows)]
    {
        let output = Command::new("reg")
            .args(["query", r"HKCU\Software\Psiphon3", "/v", "PsiphonProxyInfo"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .output()
            .ok()?;
        if !output.status.success() {
            return None;
        }
        let text = String::from_utf8_lossy(&output.stdout);
        let port = parse_app_port(&text)?;
        std::net::TcpStream::connect_timeout(
            &std::net::SocketAddr::from(([127, 0, 0, 1], port)),
            Duration::from_millis(150),
        )
        .is_ok()
        .then_some(port)
    }
    #[cfg(not(windows))]
    {
        None
    }
}

pub fn parse_app_port(text: &str) -> Option<u16> {
    const KEY: &str = "http=127.0.0.1:";
    let start = text.find(KEY)? + KEY.len();
    let rest = &text[start..];
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    let port: u16 = digits.parse().ok()?;
    (port != 0).then_some(port)
}

fn core_exe() -> PathBuf {
    if let Ok(p) = std::env::var("OPENCODE_PSIPHON_CORE")
        && Path::new(&p).exists()
    {
        return PathBuf::from(p);
    }
    let name = "psiphon-tunnel-core.exe";
    let mut candidates: Vec<PathBuf> = vec![
        PathBuf::from(r"C:\Program Files\Psiphon3").join(name),
        PathBuf::from(r"C:\Program Files (x86)\Psiphon3").join(name),
    ];
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        candidates.push(
            PathBuf::from(local)
                .join("Programs")
                .join("Psiphon3")
                .join(name),
        );
    }
    if let Some(found) = candidates.into_iter().find(|p| p.exists()) {
        return found;
    }
    if let Some(path) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path) {
            let candidate = dir.join(name);
            if candidate.exists() {
                return candidate;
            }
        }
    }
    PathBuf::from(name)
}

pub fn installed() -> bool {
    core_exe().exists() || app_port().is_some()
}

fn listening(port: u16) -> bool {
    std::net::TcpStream::connect_timeout(
        &std::net::SocketAddr::from(([127, 0, 0, 1], port)),
        Duration::from_millis(150),
    )
    .is_ok()
}

/// The egress IP as seen through the Psiphon HTTP proxy, via curl.
pub fn exit_ip() -> Option<String> {
    let proxy = format!("http://127.0.0.1:{}", http_port());
    let curl = ["C:\\Windows\\System32\\curl.exe", "curl.exe"]
        .iter()
        .find_map(|path| {
            let p = PathBuf::from(path);
            p.exists().then_some(p)
        })
        .unwrap_or_else(|| PathBuf::from("curl.exe"));
    let output = Command::new(curl)
        .args([
            "-s",
            "-m",
            "15",
            "-x",
            &proxy,
            "https://www.cloudflare.com/cdn-cgi/trace",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&output.stdout);
    text.lines()
        .find_map(|line| line.strip_prefix("ip="))
        .map(|ip| ip.trim().to_string())
        .filter(|ip| !ip.is_empty())
}

pub fn stop() {
    if let Ok(mut guard) = CHILD.lock()
        && let Some(mut child) = guard.take()
    {
        let _ = child.kill();
        let _ = child.wait();
    }
    APP_PORT.store(0, std::sync::atomic::Ordering::Relaxed);
}

/// Start (or borrow) Psiphon with `region` (empty = network's best server).
/// Returns the exit IP on success.
pub fn start(region: &str) -> Result<String, String> {
    // The official app first: it picks its own region, ours doesn't apply.
    if let Some(port) = app_port() {
        APP_PORT.store(port, std::sync::atomic::Ordering::Relaxed);
        if let Some(ip) = exit_ip() {
            return Ok(ip);
        }
        APP_PORT.store(0, std::sync::atomic::Ordering::Relaxed);
    }
    if listening(PSIPHON_HTTP_PORT)
        && let Some(ip) = exit_ip()
    {
        return Ok(ip);
    }
    stop();
    APP_PORT.store(0, std::sync::atomic::Ordering::Relaxed);

    let exe = core_exe();
    if !exe.exists() {
        return Err(
            "Psiphon is not running: start the Psiphon app, or put your own \
             psiphon-tunnel-core.exe in %LOCALAPPDATA%\\Programs\\Psiphon3, on PATH, \
             or set OPENCODE_PSIPHON_CORE."
                .into(),
        );
    }
    let config = write_config(region)?;
    let mut cmd = Command::new(&exe);
    cmd.args(["-config", &config.to_string_lossy(), "-formatNotices"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Psiphon could not start: {e}"))?;
    let deadline = Instant::now() + Duration::from_secs(60);
    let mut last_probe = Instant::now() - Duration::from_secs(2);
    loop {
        if Instant::now() >= deadline {
            stop();
            return Err("Psiphon did not connect in 60 s.".into());
        }
        if child.try_wait().ok().flatten().is_some() {
            stop();
            return Err("Psiphon exited before connecting.".into());
        }
        if listening(PSIPHON_HTTP_PORT) && last_probe.elapsed() >= Duration::from_secs(2) {
            last_probe = Instant::now();
            if let Some(ip) = exit_ip() {
                if let Ok(mut guard) = CHILD.lock() {
                    *guard = Some(child);
                }
                return Ok(ip);
            }
        }
        std::thread::sleep(Duration::from_millis(400));
    }
}

fn next_region(previous: &str) -> String {
    let pool: Vec<&str> = REGIONS.iter().copied().filter(|r| *r != previous).collect();
    if pool.is_empty() {
        return String::new();
    }
    let nanos = paths::unix_now().saturating_mul(1_000_000)
        + (std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos() as u64)
            .unwrap_or(0));
    let idx = (nanos as usize) % pool.len();
    pool[idx].to_string()
}

/// Rotation is a new core process on a new region: the network hands out a
/// different exit address. Falls back to the network's best server when the
/// chosen region is refused. Returns the new exit IP.
pub fn rotate() -> Result<String, String> {
    if app_port().is_some() {
        return Err(
            "The Psiphon app picks its own exit: change the region in the app to get a new IP."
                .into(),
        );
    }
    let previous = last_region();
    let region = next_region(&previous);
    stop();
    match start(&region) {
        Ok(ip) => {
            save_region(&region);
            Ok(ip)
        }
        Err(err) => {
            if !region.is_empty() {
                match start("") {
                    Ok(ip) => {
                        save_region("");
                        Ok(ip)
                    }
                    Err(_) => Err(err),
                }
            } else {
                Err(err)
            }
        }
    }
}

fn region_file() -> PathBuf {
    Paths::lane_dir().join("psiphon_region.txt")
}

fn last_region() -> String {
    std::fs::read_to_string(region_file())
        .map(|text| text.trim().to_uppercase())
        .unwrap_or_default()
}

fn save_region(region: &str) {
    let _ = std::fs::write(region_file(), region);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn http_port_matches_infinite_engine() {
        // Must match Infinite's PSIPHON_HTTP (18121): the core config, the
        // probe and the proxy forwarding all key off this one constant.
        assert_eq!(PSIPHON_HTTP_PORT, 18121);
    }

    #[test]
    fn app_port_from_registry() {
        let running = r#"    PsiphonProxyInfo    REG_SZ    {"proxies":[{"bypass":"<local>","flags":2,"name":"","proxy":"http=127.0.0.1:49748;https=127.0.0.1:49748;socks=127.0.0.1:49747"}]}"#;
        assert_eq!(parse_app_port(running), Some(49748));
        assert_eq!(
            parse_app_port(r#"    PsiphonProxyInfo    REG_SZ    {"proxies":[]}"#),
            None
        );
        assert_eq!(parse_app_port("http=127.0.0.1:0;"), None);
    }

    #[test]
    fn next_region_differs_from_previous() {
        for previous in REGIONS {
            assert_ne!(next_region(previous), *previous);
            assert!(
                REGIONS.contains(&next_region(previous).as_str())
                    || next_region(previous).is_empty()
            );
        }
        let _ = PSIPHON_HTTP_PORT;
    }
}
