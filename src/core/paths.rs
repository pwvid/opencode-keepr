//! Every path opencode-keepr uses.
//!
//! State lives in `%LOCALAPPDATA%\opencode-keepr`.

use std::net::{Ipv6Addr, SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub const APP_NAME: &str = "opencode-keepr";
pub const SERVICE_PROXY_PORT: u16 = 41987;

/// The fixed proxy port. `OUC_SERVICE_PROXY_PORT` overrides it, which is useful
/// for running two installs side by side.
pub fn service_proxy_port() -> u16 {
    std::env::var("OUC_SERVICE_PROXY_PORT")
        .ok()
        .and_then(|value| value.parse().ok())
        .filter(|port| *port > 0)
        .unwrap_or(SERVICE_PROXY_PORT)
}

pub fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub fn home() -> PathBuf {
    std::env::var_os("USERPROFILE")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

pub fn local_app_data() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| home().join("AppData").join("Local"))
}

/// True when something is already listening on the port (IPv4 loopback).
pub fn port_in_use(port: u16) -> bool {
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    TcpListener::bind(addr).is_err()
}

pub struct Paths;

impl Paths {
    pub fn root() -> PathBuf {
        local_app_data().join(APP_NAME)
    }

    pub fn bin_dir() -> PathBuf {
        Self::root().join("bin")
    }

    pub fn guard_dir() -> PathBuf {
        Self::root().join("guard")
    }

    pub fn keeper_dir() -> PathBuf {
        Self::root().join("keeper")
    }

    pub fn lane_dir() -> PathBuf {
        Self::root().join("lane")
    }

    pub fn settings() -> PathBuf {
        Self::root().join("app_settings.json")
    }

    pub fn guard_state() -> PathBuf {
        Self::guard_dir().join("state.json")
    }

    pub fn guard_log() -> PathBuf {
        Self::guard_dir().join("guard.log")
    }

    pub fn keeper_log() -> PathBuf {
        Self::keeper_dir().join("keeper.log")
    }

    pub fn keeper_heartbeat() -> PathBuf {
        Self::keeper_dir().join("heartbeat.txt")
    }

    pub fn guard_heartbeat() -> PathBuf {
        Self::guard_dir().join("heartbeat.txt")
    }

    pub fn guard_kick() -> PathBuf {
        Self::guard_dir().join("kick")
    }

    pub fn guard_rescue() -> PathBuf {
        Self::guard_dir().join("rescue")
    }

    pub fn continue_dir() -> PathBuf {
        Self::guard_dir().join("continue")
    }

    pub fn pacing_db() -> PathBuf {
        Self::root().join("pacing.db")
    }

    pub fn pause_file() -> PathBuf {
        Self::root().join("keeper.pause")
    }

    pub fn off_file() -> PathBuf {
        Self::lane_dir().join("opencode-keepr_off.json")
    }

    /// OpenCode's own data folder. OpenCode uses the XDG-style path on Windows too.
    pub fn opencode_data() -> PathBuf {
        home().join(".local").join("share").join("opencode")
    }

    pub fn opencode_log() -> PathBuf {
        Self::opencode_data().join("log").join("opencode.log")
    }

    /// The most recently written `opencode*.db`.
    #[allow(dead_code)] // used by the guard from M2 onwards
    pub fn opencode_db() -> PathBuf {
        let dir = Self::opencode_data();
        let mut best = dir.join("opencode.db");
        let mut best_time = 0u64;
        if let Ok(entries) = std::fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                let name = match path.file_name().and_then(|n| n.to_str()) {
                    Some(name) => name,
                    None => continue,
                };
                if !name.starts_with("opencode") || !name.ends_with(".db") {
                    continue;
                }
                let mut time = modified(&path);
                time = time.max(modified(&path.with_file_name(format!("{name}-wal"))));
                if time > best_time {
                    best_time = time;
                    best = path;
                }
            }
        }
        best
    }

    pub fn ensure() -> std::io::Result<()> {
        for dir in [
            Self::root(),
            Self::bin_dir(),
            Self::guard_dir(),
            Self::keeper_dir(),
            Self::lane_dir(),
        ] {
            std::fs::create_dir_all(dir)?;
        }
        Ok(())
    }
}

pub fn modified(path: &Path) -> u64 {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Age of a heartbeat file in seconds, or `None` when it does not exist.
pub fn heartbeat_age(path: &Path) -> Option<u64> {
    let mtime = modified(path);
    if mtime == 0 {
        return None;
    }
    Some(unix_now().saturating_sub(mtime))
}

/// Parse the first global IPv6 address out of `netsh interface ipv6 show addresses`.
pub fn first_global_v6(text: &str) -> Option<Ipv6Addr> {
    ipv6_tokens(text).find(|addr| {
        let first = addr.segments()[0];
        !addr.is_loopback()
            && !addr.is_multicast()
            && !addr.is_unspecified()
            && first & 0xffc0 != 0xfe80
            && first & 0xfe00 != 0xfc00
    })
}

/// Parse the first address in Cloudflare's own IPv6 ranges (`2606::/16`, `2a09::/16`).
pub fn first_cloudflare_v6(text: &str) -> Option<Ipv6Addr> {
    ipv6_tokens(text).find(is_cloudflare_v6)
}

pub fn is_cloudflare_v6(addr: &Ipv6Addr) -> bool {
    let first = addr.segments()[0];
    !addr.is_loopback() && !addr.is_multicast() && (first == 0x2606 || first == 0x2a09)
}

fn ipv6_tokens(text: &str) -> impl Iterator<Item = Ipv6Addr> + '_ {
    text.split_whitespace().filter_map(|token| {
        let token = token.trim_matches(|c: char| !c.is_ascii_hexdigit() && c != ':' && c != '%');
        let addr_part = token.split('%').next().unwrap_or(token);
        if addr_part.matches(':').count() < 2 {
            return None;
        }
        addr_part.parse::<Ipv6Addr>().ok()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_global_v6() {
        let text = "Addresses for interface CloudflareWARP\n\
                    fe80::1234:5678:9abc:def0%12  valid\n\
                    2606:4700:110:8a3e::1  valid\n";
        let addr = first_global_v6(text).unwrap();
        assert_eq!(addr.to_string(), "2606:4700:110:8a3e::1");
    }

    #[test]
    fn ignores_link_local_only() {
        assert!(first_global_v6("fe80::1%7 valid").is_none());
    }
}
