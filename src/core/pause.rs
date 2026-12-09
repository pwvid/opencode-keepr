//! The keeper pause file (`%LOCALAPPDATA%\opencode-keepr\keeper.pause`).
//!
//! The guard or a manual hop writes JSON with an `until` timestamp while WARP
//! rotates. Expired locks are ignored and cleaned up.

use serde_json::Value;

use crate::core::paths::{self, Paths};

pub fn is_paused() -> bool {
    let path = Paths::pause_file();
    let Ok(bytes) = std::fs::read(&path) else {
        return false;
    };
    let Ok(value) = serde_json::from_slice::<Value>(&bytes) else {
        return false;
    };
    let until = value.get("until").and_then(Value::as_f64).unwrap_or(0.0);
    if (paths::unix_now() as f64) < until {
        return true;
    }
    let _ = std::fs::remove_file(path);
    false
}

pub fn pause_for(seconds: u64, reason: &str) {
    let _ = Paths::ensure();
    let body = serde_json::json!({
        "until": paths::unix_now() + seconds,
        "reason": reason,
        "pid": std::process::id(),
    });
    let _ = std::fs::write(
        Paths::pause_file(),
        serde_json::to_vec(&body).unwrap_or_default(),
    );
}

pub fn clear() {
    let _ = std::fs::remove_file(Paths::pause_file());
}
