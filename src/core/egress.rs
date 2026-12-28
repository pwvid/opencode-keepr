//! Egress configuration in `lane/egress_mode.json`.
//!
//! Two modes: `warp` (scope `isolated` app-only via WARP's local SOCKS5
//! proxy on port 40000, or `tun` whole-PC via the WARP tunnel) and
//! `psiphon` (OpenCode goes through the Psiphon core's local HTTP proxy;
//! see `crate::core::psiphon`).

use std::io;
use std::path::PathBuf;

use serde_json::{Map, Value};

use crate::core::paths::Paths;

pub const DEFAULT_SCOPE: &str = "isolated";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Egress {
    pub mode: String,
    pub warp_scope: String,
}

impl Default for Egress {
    fn default() -> Self {
        Self {
            mode: "warp".into(),
            warp_scope: DEFAULT_SCOPE.into(),
        }
    }
}

impl Egress {
    pub fn isolated(&self) -> bool {
        self.warp_scope != "tun"
    }

    pub fn manual_warp(&self) -> bool {
        self.mode == "warp" || self.mode == "clean"
    }

    pub fn is_psiphon(&self) -> bool {
        self.mode == "psiphon"
    }
}

pub fn config_path() -> PathBuf {
    Paths::lane_dir().join("egress_mode.json")
}

pub fn load() -> Egress {
    let Ok(bytes) = std::fs::read(config_path()) else {
        return Egress::default();
    };
    let Ok(value) = serde_json::from_slice::<Value>(&bytes) else {
        return Egress::default();
    };
    let mut egress = Egress::default();
    if let Some(mode) = value.get("mode").and_then(Value::as_str) {
        egress.mode = mode.to_string();
    }
    if let Some(scope) = value.get("warp_scope").and_then(Value::as_str) {
        egress.warp_scope = if scope.eq_ignore_ascii_case("tun") {
            "tun".into()
        } else {
            DEFAULT_SCOPE.into()
        };
    }
    egress
}

pub fn scope() -> String {
    load().warp_scope
}

/// Switch to WARP, preserving the user's proxy preferences. Drops transient
/// auto-Tor keys on purpose.
pub fn set_warp(scope: &str) -> io::Result<()> {
    Paths::ensure()?;
    let old = read_raw().unwrap_or_default();
    let custom_proxy = old
        .get("custom_proxy")
        .and_then(Value::as_str)
        .unwrap_or("127.0.0.1:10808")
        .to_string();
    let custom_type = old
        .get("custom_type")
        .and_then(Value::as_str)
        .unwrap_or("socks5")
        .to_string();
    let scope = if scope.eq_ignore_ascii_case("tun") {
        "tun"
    } else {
        DEFAULT_SCOPE
    };

    let mut out = Map::new();
    out.insert("mode".into(), Value::String("warp".into()));
    out.insert("warp_scope".into(), Value::String(scope.into()));
    out.insert("custom_proxy".into(), Value::String(custom_proxy));
    out.insert("custom_type".into(), Value::String(custom_type));
    if let Some(vpn) = old.get("vpn_id") {
        out.insert("vpn_id".into(), vpn.clone());
    }

    let body = serde_json::to_vec_pretty(&Value::Object(out)).unwrap_or_default();
    std::fs::write(config_path(), body)?;
    let _ = std::fs::write(Paths::lane_dir().join("custom_proxy_index.txt"), "0");
    Ok(())
}

/// Switch egress to Psiphon, keeping the stored WARP scope for when the
/// user switches back.
pub fn set_psiphon() -> io::Result<()> {
    Paths::ensure()?;
    let old = read_raw().unwrap_or_default();
    let scope = old
        .get("warp_scope")
        .and_then(Value::as_str)
        .filter(|s| s.eq_ignore_ascii_case("tun"))
        .map(|_| "tun")
        .unwrap_or(DEFAULT_SCOPE);
    let mut out = Map::new();
    out.insert("mode".into(), Value::String("psiphon".into()));
    out.insert("warp_scope".into(), Value::String(scope.into()));
    if let Some(v) = old.get("custom_proxy") {
        out.insert("custom_proxy".into(), v.clone());
    }
    if let Some(v) = old.get("custom_type") {
        out.insert("custom_type".into(), v.clone());
    }
    if let Some(v) = old.get("vpn_id") {
        out.insert("vpn_id".into(), v.clone());
    }
    let body = serde_json::to_vec_pretty(&Value::Object(out)).unwrap_or_default();
    std::fs::write(config_path(), body)
}

fn read_raw() -> Option<Map<String, Value>> {
    let bytes = std::fs::read(config_path()).ok()?;
    let value: Value = serde_json::from_slice(&bytes).ok()?;
    value.as_object().cloned()
}

pub fn epoch_file() -> PathBuf {
    Paths::lane_dir().join("egress_epoch")
}

/// Bumped whenever the tunnel exits on a new address, so open tunnels can be
/// closed and OpenCode reconnects on the new IP.
pub fn epoch() -> u64 {
    std::fs::metadata(epoch_file())
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0)
}

pub fn bump_epoch() {
    let _ = std::fs::write(epoch_file(), crate::core::paths::unix_now().to_string());
}

pub fn leak_file() -> PathBuf {
    Paths::lane_dir().join("warp_leak.json")
}

pub fn record_path(info: &crate::warp::Trace) {
    let body = serde_json::json!({
        "checked": crate::core::paths::unix_now(),
        "warp": info.warp,
        "leak": info.warp == "off",
    });
    let _ = std::fs::write(leak_file(), serde_json::to_vec(&body).unwrap_or_default());
}

pub fn path_leaking(max_age: u64) -> bool {
    let Ok(bytes) = std::fs::read(leak_file()) else {
        return false;
    };
    let Ok(value) = serde_json::from_slice::<Value>(&bytes) else {
        return false;
    };
    let leak = value.get("leak").and_then(Value::as_bool).unwrap_or(false);
    let checked = value.get("checked").and_then(Value::as_f64).unwrap_or(0.0) as u64;
    leak && crate::core::paths::unix_now().saturating_sub(checked) <= max_age
}

/// Pure freshness check behind `path_proven` (unit-tested without touching disk).
fn proven(checked: u64, warp: &str, leak: bool, now: u64, max_age: u64) -> bool {
    !leak && (warp == "on" || warp == "plus") && now.saturating_sub(checked) <= max_age
}

/// True only with a fresh trace record proving traffic leaves through WARP.
/// A missing, corrupt, or stale record does not count as proven.
pub fn path_proven(max_age: u64) -> bool {
    let Ok(bytes) = std::fs::read(leak_file()) else {
        return false;
    };
    let Ok(value) = serde_json::from_slice::<Value>(&bytes) else {
        return false;
    };
    let checked = value.get("checked").and_then(Value::as_f64).unwrap_or(0.0) as u64;
    let leak = value.get("leak").and_then(Value::as_bool).unwrap_or(false);
    let warp = value.get("warp").and_then(Value::as_str).unwrap_or("");
    proven(checked, warp, leak, crate::core::paths::unix_now(), max_age)
}

/// The block OpenCode tracks its free limit by: an IPv6 address's /64 prefix,
/// or an IPv4 address unchanged. Returns an empty string for invalid input.
pub fn normalize_v6_64(addr: &str) -> String {
    use std::net::{Ipv4Addr, Ipv6Addr};
    let clean = addr.trim().split('%').next().unwrap_or("").trim();
    if clean.is_empty() {
        return String::new();
    }
    if !clean.contains(':') {
        return clean
            .parse::<Ipv4Addr>()
            .map(|ip| ip.to_string())
            .unwrap_or_default();
    }
    match clean.parse::<Ipv6Addr>() {
        Ok(ip) => {
            let mut segments = ip.segments();
            segments[4..].fill(0);
            Ipv6Addr::from(segments).to_string()
        }
        Err(_) => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_scope_and_defaults() {
        let egress: Egress = Egress {
            mode: "warp".into(),
            warp_scope: "tun".into(),
        };
        assert!(!egress.isolated());
        assert_eq!(Egress::default().warp_scope, "isolated");
    }

    #[test]
    fn proven_requires_a_fresh_warp_on_record() {
        // Fresh warp=on/plus proves the path; the age boundary itself counts.
        assert!(proven(1_000, "on", false, 1_120, 120));
        assert!(proven(1_000, "plus", false, 1_000, 120));
        // Stale, leaking, warp=off, and missing (checked=0) never prove it.
        assert!(!proven(1_000, "on", false, 1_121, 120));
        assert!(!proven(1_000, "on", true, 1_000, 120));
        assert!(!proven(1_000, "off", false, 1_000, 120));
        assert!(!proven(0, "on", false, 1_000, 120));
    }
}
