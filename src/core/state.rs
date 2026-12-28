//! Read-only view of the guard's `guard/state.json`.
//!
//! The guard owns writes; the UI and other processes read the same layout.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::paths::Paths;

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct GuardState {
    pub blacklist: Vec<String>,
    pub offset: i64,
    pub last_hop: i64,
    pub hops: i64,
    pub good_hops: i64,
    pub hops_max: i64,
    pub current: String,
    pub pending: BTreeMap<String, f64>,
    pub resumed: BTreeMap<String, f64>,
    pub failed_hops: i64,
    pub backoff_until: f64,
    pub hop_counted: i64,
    pub backoff_logged: f64,
    pub pause_started: f64,
    pub day_key: i64,
    pub day_hops: i64,
    pub last_ok_hop: f64,
    pub good_hop_at: f64,
    pub good_unverified: f64,
    pub next_address_at: f64,
    pub probe_spent: f64,
    pub wait_back_until: f64,
    pub wait_back_hop: f64,
    pub pace_logged: f64,
    pub burnt_until: BTreeMap<String, f64>,
    /// Sessions already continued once on the fallback model during the
    /// current stuck episode (session id -> unix time of the attempt).
    pub fallback_tried: BTreeMap<String, f64>,
    /// Consecutive failed rotations in the current stuck episode.
    pub fallback_streak: i64,
    /// Estimated tokens used through each /64 prefix, credited at hop time.
    pub tokens_by_ip: BTreeMap<String, i64>,
    /// Total token count when the last hop attribution ran.
    pub token_total_at_last_hop: i64,
    /// Prefix that token deltas are currently credited to.
    pub token_ip: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl GuardState {
    pub fn load() -> Self {
        let Ok(text) = std::fs::read_to_string(Paths::guard_state()) else {
            return Self::default();
        };
        let Ok(raw) = serde_json::from_str::<Value>(&text) else {
            return Self::default();
        };
        // Older state files didn't count the addresses that worked. Estimate it
        // once from the guard log.
        let had_good_hops = raw.get("good_hops").is_some();
        let mut state: GuardState = serde_json::from_value(raw).unwrap_or_default();
        if !had_good_hops {
            state.good_hops = state.estimated_good_hops();
        }
        state
    }

    fn estimated_good_hops(&self) -> i64 {
        let failed = std::fs::read_to_string(Paths::guard_log())
            .map(|text| {
                text.lines()
                    .filter(|line| line.contains("after the last IP change (failed attempt"))
                    .count() as i64
            })
            .unwrap_or(0);
        (self.hops - failed).max(0)
    }

    /// Write the file back in the guard's shape. Unknown keys read from an
    /// older/newer version survive through `extra`.
    pub fn save(&self) {
        let _ = std::fs::create_dir_all(Paths::guard_dir());
        if let Ok(body) = serde_json::to_vec(self) {
            let _ = std::fs::write(Paths::guard_state(), body);
        }
    }

    pub fn remove_extra(&mut self, key: &str) {
        self.extra.remove(key);
    }

    /// Number of addresses the UI should show ("new IPs so far").
    pub fn hop_count(&self) -> i64 {
        if self.good_hops > 0 {
            self.good_hops
        } else {
            self.hops
        }
    }

    pub fn is_backing_off(&self) -> bool {
        self.backoff_until > super::paths::unix_now() as f64
    }

    pub fn pending_count(&self) -> usize {
        if self.pending.is_empty() {
            return 0;
        }
        // Archived chats (the hidden IP-probe test chat included) are not
        // waiting on us; they must not hold the dashboard on
        // "Fixing the free limit" forever.
        let sids: Vec<String> = self.pending.keys().cloned().collect();
        let archived = super::opencode_db::archived_chats(&sids);
        sids.iter().filter(|sid| !archived.contains(*sid)).count()
    }

    /// Forget every spent address so the guard may try them again.
    pub fn forget_spent(&mut self) {
        self.burnt_until.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_guard_shape() {
        let text = r#"{
            "blacklist": ["2606:4700::1"],
            "offset": 3,
            "last_hop": 1712345678,
            "hops": 7,
            "good_hops": 6,
            "hops_max": 20,
            "current": "2606:4700:110::1",
            "pending": {"ses_abc": 1712345678.25},
            "resumed": {},
            "failed_hops": 1,
            "backoff_until": 0,
            "day_hops": 4,
            "something_new": true
        }"#;
        let state: GuardState = serde_json::from_str(text).unwrap();
        assert_eq!(state.hop_count(), 6);
        assert_eq!(state.pending_count(), 1);
        assert!(state.extra.contains_key("something_new"));
    }

    #[test]
    fn pending_count_ignores_archived_chats() {
        // Pure filter behind pending_count: archived chats (the hidden
        // IP-probe test chat included) don't hold the dashboard on
        // "Fixing the free limit".
        let pending: BTreeMap<String, f64> =
            [("ses_user".to_string(), 1.0), ("ses_test".to_string(), 2.0)]
                .into_iter()
                .collect();
        let archived: std::collections::HashSet<String> =
            ["ses_test".to_string()].into_iter().collect();
        let visible = pending
            .keys()
            .filter(|sid| !archived.contains(*sid))
            .count();
        assert_eq!(visible, 1);
    }
}
