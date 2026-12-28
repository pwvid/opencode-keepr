//! Background status collector for the GUI.
//!
//! Runs on its own thread so the egui frame never blocks on `warp-cli`,
//! `netsh` or the WARP trace endpoint.

use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use crate::core::egress;
use crate::core::opencode::{DesktopKind, find_desktop_install};
use crate::core::opencode_db::TokenBreakdown;
use crate::core::paths::{self, Paths};
use crate::core::settings::Settings;
use crate::core::state::GuardState;
use crate::warp;

const TICK: Duration = Duration::from_secs(2);
const WARP_CHECK: Duration = Duration::from_secs(12);
const IP_CHECK: Duration = Duration::from_secs(30);
const WORK_CHECK: Duration = Duration::from_secs(60);
/// The keeper writes every few seconds and the guard every 10 s, so a gap of
/// four minutes means trouble.
const KEEPER_FRESH: u64 = 240;
const GUARD_FRESH: u64 = 240;

#[derive(Clone, Debug)]
pub struct Snapshot {
    pub settings: Settings,
    pub guard: GuardState,
    pub keeper_alive: bool,
    pub guard_alive: bool,
    pub off: bool,
    pub warp_connected: bool,
    pub warp_mode: String,
    pub warp_v6: Option<String>,
    pub warp_checked: bool,
    pub warp_error: Option<String>,
    pub scope: String,
    pub egress_mode: String,
    /// Which OpenCode Desktop layout is installed, if any. The settings page
    /// uses this to mark the Electron-only brand switches on Rune installs.
    pub desktop_kind: Option<DesktopKind>,
    pub stuck_chats: usize,
    pub failed_continues: usize,
    pub sessions: i64,
    pub projects: i64,
    pub auto_continue: bool,
    /// Spent /64 prefixes still blocked, soonest reset first: (prefix, until).
    pub spent: Vec<(String, f64)>,
    pub tokens_total: TokenBreakdown,
    pub tokens_today: TokenBreakdown,
}

impl Default for Snapshot {
    fn default() -> Self {
        Self {
            settings: Settings::default(),
            guard: GuardState::default(),
            keeper_alive: false,
            guard_alive: false,
            off: false,
            warp_connected: false,
            warp_mode: String::new(),
            warp_v6: None,
            warp_checked: false,
            warp_error: None,
            scope: egress::DEFAULT_SCOPE.into(),
            egress_mode: "warp".into(),
            desktop_kind: None,
            stuck_chats: 0,
            failed_continues: 0,
            sessions: 0,
            projects: 0,
            auto_continue: true,
            spent: Vec::new(),
            tokens_total: TokenBreakdown::default(),
            tokens_today: TokenBreakdown::default(),
        }
    }
}

pub struct Monitor {
    rx: Receiver<Snapshot>,
}

impl Monitor {
    pub fn start(ctx: egui::Context) -> Self {
        let (tx, rx) = mpsc::channel();
        let _ = std::thread::Builder::new()
            .name("opencode-keepr-monitor".into())
            .spawn(move || {
                let mut cache = WarpCache::default();
                loop {
                    let snapshot = collect(&mut cache);
                    if tx.send(snapshot).is_err() {
                        break;
                    }
                    ctx.request_repaint();
                    std::thread::sleep(TICK);
                }
            });
        Self { rx }
    }

    /// Drain everything that arrived and return the freshest snapshot.
    pub fn try_latest(&self) -> Option<Snapshot> {
        let mut latest = None;
        while let Ok(snapshot) = self.rx.try_recv() {
            latest = Some(snapshot);
        }
        latest
    }
}

#[derive(Default)]
struct WarpCache {
    checked: Option<Instant>,
    ip_checked: Option<Instant>,
    work_checked: Option<Instant>,
    connected: bool,
    mode: String,
    v6: Option<String>,
    error: Option<String>,
    stuck_chats: usize,
    failed_continues: usize,
    sessions: i64,
    projects: i64,
    tokens_total: TokenBreakdown,
    tokens_today: TokenBreakdown,
    token_stamp: Option<(u64, u64)>,
}

fn collect(cache: &mut WarpCache) -> Snapshot {
    let now = Instant::now();
    let config = egress::load();
    let due = cache
        .checked
        .map(|last| now.duration_since(last) >= WARP_CHECK)
        .unwrap_or(true);

    if config.is_psiphon() {
        let connected =
            crate::core::psiphon::installed() && crate::core::psiphon::exit_ip().is_some();
        cache.connected = connected;
        cache.mode = "psiphon".into();
        cache.error = None;
        cache.checked = Some(now);
        let ip_due = cache
            .ip_checked
            .map(|last| now.duration_since(last) >= IP_CHECK)
            .unwrap_or(true)
            && cache.connected;
        if ip_due {
            cache.v6 = crate::core::psiphon::exit_ip();
            cache.ip_checked = Some(now);
        }
    } else {
        if due {
            match warp::status() {
                Ok(status) => {
                    cache.connected = status.connected;
                    cache.mode = status.mode;
                    cache.error = None;
                }
                Err(err) => {
                    cache.connected = false;
                    cache.mode.clear();
                    cache.error = Some(err);
                }
            }
            cache.checked = Some(now);
        }

        let ip_due = cache
            .ip_checked
            .map(|last| now.duration_since(last) >= IP_CHECK)
            .unwrap_or(true)
            && cache.connected;
        if ip_due {
            // In app-only mode WARP's adapter has no IPv6 address; the egress IP is
            // the one Cloudflare reports through the local SOCKS5 proxy.
            cache.v6 = warp::egress_ip(&config.warp_scope, 6)
                .or_else(|| warp::local_v6().map(|addr| addr.to_string()));
            cache.ip_checked = Some(now);
        }
    }
    if !cache.connected {
        cache.v6 = None;
    }

    let work_due = cache
        .work_checked
        .map(|last| now.duration_since(last) >= WORK_CHECK)
        .unwrap_or(true);
    if work_due {
        let stats = crate::core::opencode_db::work_stats();
        cache.sessions = stats.sessions;
        cache.projects = stats.projects;
        let db = Paths::opencode_db();
        let stamp = (
            paths::modified(&db),
            std::fs::metadata(&db).map(|m| m.len()).unwrap_or(0),
        );
        if cache.token_stamp != Some(stamp) {
            let tokens = crate::core::opencode_db::token_stats();
            cache.tokens_total = tokens.total;
            cache.tokens_today = tokens.today;
            cache.token_stamp = Some(stamp);
        }
        let failed = if crate::core::auto_resume::is_enabled() {
            crate::core::auto_resume::failed_resumes(15.0 * 60.0)
        } else {
            Vec::new()
        };
        cache.failed_continues = failed.len();
        cache.stuck_chats = if crate::core::auto_resume::is_enabled() {
            let now = paths::unix_now();
            // A limit hit seconds ago is still the guard's job; wait until it
            // has had a chance before warning the user.
            let stuck = crate::core::opencode_db::stuck_sessions(30 * 60, 90);
            if stuck.is_empty() {
                0
            } else {
                let stale = crate::core::opencode_db::stale_chats(&stuck, now);
                stuck
                    .iter()
                    .filter(|sid| {
                        !stale.contains(*sid)
                            && !failed.iter().any(|(failed_sid, _)| failed_sid == *sid)
                    })
                    .count()
            }
        } else {
            0
        };
        cache.work_checked = Some(now);
    }

    let keeper_age = paths::heartbeat_age(&Paths::keeper_heartbeat());
    let guard_age = paths::heartbeat_age(&Paths::guard_heartbeat());

    let guard = GuardState::load();
    let now_unix = paths::unix_now() as f64;
    let mut spent: Vec<(String, f64)> = guard
        .burnt_until
        .iter()
        .filter(|(_, until)| **until > now_unix)
        .map(|(prefix, until)| (prefix.clone(), *until))
        .collect();
    spent.sort_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal));

    Snapshot {
        settings: Settings::load(),
        guard,
        keeper_alive: keeper_age.map(|age| age <= KEEPER_FRESH).unwrap_or(false),
        guard_alive: guard_age.map(|age| age <= GUARD_FRESH).unwrap_or(false),
        off: Paths::off_file().is_file(),
        warp_connected: cache.connected,
        warp_mode: cache.mode.clone(),
        warp_v6: cache.v6.clone(),
        warp_checked: cache.checked.is_some(),
        warp_error: cache.error.clone(),
        scope: config.warp_scope.clone(),
        egress_mode: config.mode.clone(),
        desktop_kind: find_desktop_install().map(|desktop| desktop.kind),
        stuck_chats: cache.stuck_chats,
        failed_continues: cache.failed_continues,
        sessions: cache.sessions,
        projects: cache.projects,
        auto_continue: crate::core::auto_resume::is_enabled(),
        spent,
        tokens_total: cache.tokens_total,
        tokens_today: cache.tokens_today,
    }
}
