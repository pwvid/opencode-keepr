//! WARP guard: watches OpenCode's log for the free limit and rotates the WARP
//! /64 until a new address works again.
//!
//! Runs as `opencode-keepr --worker guard`. State, log, heartbeat, pause and
//! blacklist files are stable on disk, so a restart never loses what it learned.

use std::collections::BTreeMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::thread;
use std::time::Duration;

use crate::core::auto_resume;
use crate::core::egress;
use crate::core::ip_probe::{self, Verdict};
use crate::core::log;
use crate::core::mutex::NamedMutex;
use crate::core::opencode_db;
use crate::core::pacing;
use crate::core::paths::{self, Paths};
use crate::core::pause;
use crate::core::refusal::{self, RefusalKind};
use crate::core::state::GuardState;
use crate::warp;

const POLL_SECONDS: u64 = 10;
const COOLDOWN_SECONDS: i64 = 75;
const REWALL_SECONDS: i64 = 180;
const FAILED_HOPS_MAX: i64 = 15;
const HUNT_GAP_SECONDS: i64 = 12;
const BACKOFF_SECONDS: i64 = 3 * 60;
const MAX_HOP_TRIES: u32 = 8;
const BLACKLIST_MAX: usize = 200;
const MAX_READ_BYTES: u64 = 50_000_000;
const PENDING_MAX_AGE: f64 = 30.0 * 60.0;
const STUCK_LOOKBACK: u64 = 30 * 60;
const HELP_WINDOW: i64 = 3 * 3600;

const WALL_PATTERNS: &[&str] = &[
    "quotaexceeded",
    "quota exceeded",
    "quota_exceeded",
    "free usage limit",
    "free usage exceeded",
    "rate limit exceeded",
    "rate_limit_exceeded",
    "429 too many requests",
    "free-tier usage limit",
    "too many requests",
    "exceeded your current quota",
    "usage limit reached",
    "credits exhausted",
    "status=429",
    "status: 429",
    "status 429",
    "code=429",
    "resource_exhausted",
    "ratelimit",
];

/// Hold the keeper pause for the whole rotation, even on an early return.
struct PauseGuard;

impl PauseGuard {
    fn new() -> Self {
        pause::pause_for(300, "zen-guard");
        Self
    }
}

impl Drop for PauseGuard {
    fn drop(&mut self) {
        pause::clear();
    }
}

pub fn run() -> anyhow::Result<()> {
    Paths::ensure()?;
    if Paths::off_file().is_file() {
        return Ok(());
    }
    let Some(_mutex) = NamedMutex::acquire(crate::workers::mutex_name(crate::workers::GUARD))
    else {
        return Ok(());
    };

    let warp_bin = warp::find_warp_cli();
    let mut state = initial_state();
    let mut previous_mode = egress::load().mode;
    log::append(
        &Paths::guard_log(),
        format!(
            "guard up (poll {POLL_SECONDS}s, cooldown {COOLDOWN_SECONDS}s, warp={}, native)",
            if warp_bin.is_some() { "found" } else { "none" }
        ),
    );
    heartbeat();
    rescue_stuck_at_start(&mut state, warp_bin.as_deref(), false);

    let mut stale_checked = 0i64;
    'main: loop {
        for _ in 0..POLL_SECONDS {
            thread::sleep(Duration::from_secs(1));
            if Paths::off_file().is_file() {
                log::append(&Paths::guard_log(), "guard: protection turned off, exiting");
                break 'main;
            }
        }
        heartbeat();

        let now = paths::unix_now() as i64;
        let mode = egress::load().mode;
        if mode != previous_mode {
            if mode == "custom" || previous_mode == "custom" {
                state.backoff_until = 0.0;
                state.failed_hops = 0;
                state.hop_counted = 0;
                state.pause_started = 0.0;
                state.probe_spent = 0.0;
                state.wait_back_until = 0.0;
                state.wait_back_hop = 0.0;
                state.remove_extra("hops_max");
                state.last_ok_hop = 0.0;
                state.last_hop = 0;
                state.remove_extra("custom_reconnect");
                state.save();
            }
            previous_mode = mode.clone();
        }
        if !warp_mode(&mode) {
            read_new_log_bytes(&mut state, false);
            continue;
        }

        // "Try now" / "Try Tor" in the app: end the pause right away.
        if Paths::guard_kick().is_file() {
            let _ = std::fs::remove_file(Paths::guard_kick());
            if state.backoff_until as i64 > now {
                log::append(&Paths::guard_log(), "the user asked to try again now");
                state.backoff_until = now as f64;
            }
        }
        // "Chats are stopped at the free limit" fix in the app.
        if Paths::guard_rescue().is_file() {
            let _ = std::fs::remove_file(Paths::guard_rescue());
            rescue_stuck_at_start(&mut state, warp_bin.as_deref(), true);
            continue;
        }

        forget_stale_waiting(&mut state, &mut stale_checked, now);
        end_pause(&mut state, warp_bin.as_deref(), now);
        retry_waiting_address(&mut state, warp_bin.as_deref(), now);

        let (wall, sessions) = read_new_log_bytes(&mut state, true);
        if check_wait_for_back(&mut state, now, &sessions) {
            continue;
        }

        // An earlier IP test found this address used up: same as the limit
        // coming back right after the change.
        let mut probe_wall = ip_known_spent(&state);
        if probe_wall && !wall && state.pending.is_empty() {
            state.probe_spent = 0.0;
            state.save();
            log::append(
                &Paths::guard_log(),
                "no chat is waiting any more — not looking for another address",
            );
            probe_wall = false;
        }
        let wall = wall || probe_wall;
        if !wall {
            continue;
        }

        if note_wall(&mut state, now) {
            state.probe_spent = 0.0; // counted once; the pause takes it from here
            state.save();
            continue;
        }

        add_pending(&mut state, &sessions, now);
        state.save();

        // Refusal class (opencode-hop): the anonymous free tier cannot be
        // moved by a new address, so don't burn the pool spinning on it.
        if !state.pending.is_empty() && !probe_wall {
            let (model, error_text) = newest_refusal(&state);
            if refusal::classify(&model, &error_text) == RefusalKind::FreeTier {
                log::append(
                    &Paths::guard_log(),
                    "that chat is on OpenCode's anonymous free tier, which a new \
                     address can't unlock — leaving it until the daily reset instead \
                     of rotating through the pool",
                );
                continue;
            }
        }

        if state.next_address_at > 0.0 {
            continue;
        }

        let last_hop = state.last_hop;
        let age = now - last_hop;
        // The new IP was already used up: look for the next one now, not after
        // the normal cooldown.
        let hunting = state.failed_hops > 0 && now - state.last_ok_hop as i64 <= REWALL_SECONDS;
        if age >= COOLDOWN_SECONDS || (hunting && age >= HUNT_GAP_SECONDS) {
            if hunting && age < COOLDOWN_SECONDS {
                log::append(
                    &Paths::guard_log(),
                    "that address was already used up — trying the next one right away",
                );
            }
            state.probe_spent = 0.0; // one test result = one limit
            rotate(&mut state, warp_bin.as_deref());
        } else if probe_wall {
            log::append(
                &Paths::guard_log(),
                format!(
                    "that address was already used up — trying the next one in {}s",
                    (HUNT_GAP_SECONDS - age).max(1)
                ),
            );
        } else if !resumable(&state, now).is_empty() {
            // Other tabs cut off by the same wall: the new IP is fresh, so just
            // send them 'continue' too, once each.
            let count = resumable(&state, now).len();
            log::append(
                &Paths::guard_log(),
                format!(
                    "{count} more chat(s) hit the limit around the last IP change \
                     ({age}s ago) — sending them 'continue'"
                ),
            );
            dispatch_auto_resume(&mut state);
        } else {
            log::append(
                &Paths::guard_log(),
                format!("wall seen but in cooldown ({age}s < {COOLDOWN_SECONDS}s) — waiting"),
            );
        }
    }
    Ok(())
}

fn warp_mode(mode: &str) -> bool {
    mode == "warp" || mode == "clean"
}

fn initial_state() -> GuardState {
    if Paths::guard_state().is_file() {
        return GuardState::load();
    }
    let state = GuardState {
        offset: std::fs::metadata(Paths::opencode_log())
            .map(|meta| meta.len() as i64)
            .unwrap_or(0),
        ..GuardState::default()
    };
    state.save();
    state
}

fn heartbeat() {
    let _ = std::fs::write(Paths::guard_heartbeat(), paths::unix_now().to_string());
}

fn next_free_reset(now: i64) -> i64 {
    (now / 86400 + 1) * 86400 + 3900
}

fn add_pending(state: &mut GuardState, sessions: &[String], now: i64) {
    for sid in sessions {
        if !sid.is_empty() {
            state.pending.entry(sid.clone()).or_insert(now as f64);
        }
    }
}

fn prune(state: &mut GuardState, now: i64) {
    let cutoff = now as f64 - PENDING_MAX_AGE;
    state.pending.retain(|_, at| *at >= cutoff);
    state.resumed.retain(|_, at| *at >= cutoff);
    state.fallback_tried.retain(|_, at| *at >= cutoff);
}

fn resumable(state: &GuardState, now: i64) -> Vec<String> {
    let last_hop = state.last_ok_hop;
    let sids: Vec<String> = state
        .pending
        .iter()
        .filter(|(sid, _)| {
            !sid.is_empty() && state.resumed.get(*sid).copied().unwrap_or(0.0) < last_hop
        })
        .map(|(sid, _)| sid.clone())
        .collect();
    if sids.is_empty() {
        return sids;
    }
    let archived = opencode_db::archived_chats(&sids);
    let stale = opencode_db::stale_chats(&sids, now as u64);
    sids.into_iter()
        .filter(|sid| !archived.contains(sid) && !stale.contains(sid))
        .collect()
}

fn forget_stale_waiting(state: &mut GuardState, checked: &mut i64, now: i64) {
    if state.pending.is_empty() || now - *checked < 60 {
        return;
    }
    *checked = now;
    let sids: Vec<String> = state.pending.keys().cloned().collect();
    let stale = opencode_db::stale_chats(&sids, now as u64);
    if stale.is_empty() {
        return;
    }
    for sid in &stale {
        state.pending.remove(sid);
    }
    if state.pending.is_empty() {
        state.next_address_at = 0.0;
        state.probe_spent = 0.0;
    }
    state.save();
    log::append(
        &Paths::guard_log(),
        format!(
            "stopped helping {} chat(s) nobody has used for {} h — no more new IPs or 'continue' for them",
            stale.len(),
            HELP_WINDOW / 3600
        ),
    );
}

fn end_pause(state: &mut GuardState, warp_bin: Option<&Path>, now: i64) -> bool {
    if state.backoff_until == 0.0 || now < state.backoff_until as i64 {
        return false;
    }
    state.backoff_until = 0.0;
    state.failed_hops = 0;
    state.backoff_logged = 0.0;
    state.hop_counted = 0;
    state.save();
    log::append(&Paths::guard_log(), "rotation pause is over");
    if state.pending.is_empty() {
        return false;
    }
    log::append(
        &Paths::guard_log(),
        format!(
            "trying a fresh IP for {} chat(s) that are still waiting",
            state.pending.len()
        ),
    );
    rotate(state, warp_bin);
    true
}

fn retry_waiting_address(state: &mut GuardState, warp_bin: Option<&Path>, now: i64) {
    let retry_at = state.next_address_at as i64;
    if retry_at == 0 || now < retry_at {
        return;
    }
    if state.pending.is_empty() {
        state.next_address_at = 0.0;
        state.save();
    } else if now >= state.backoff_until as i64 {
        rotate(state, warp_bin);
    }
}

fn check_wait_for_back(state: &mut GuardState, now: i64, sessions: &[String]) -> bool {
    let until = state.wait_back_until as i64;
    if until == 0 {
        return false;
    }
    if state.wait_back_hop != state.last_ok_hop {
        state.wait_back_until = 0.0;
        state.wait_back_hop = 0.0;
        state.save();
        return false;
    }
    if !sessions.is_empty() {
        add_pending(state, sessions, now);
        state.save();
    }
    if now < until {
        return true;
    }
    state.wait_back_until = 0.0;
    state.wait_back_hop = 0.0;
    state.save();
    log::append(
        &Paths::guard_log(),
        "the address should have its free messages back now — testing it again",
    );
    dispatch_auto_resume(state);
    true
}

fn ip_known_spent(state: &GuardState) -> bool {
    state.probe_spent != 0.0 && state.probe_spent == state.last_ok_hop
}

fn note_wall(state: &mut GuardState, now: i64) -> bool {
    let backoff_until = state.backoff_until as i64;
    if backoff_until != 0 && now >= backoff_until {
        state.backoff_until = 0.0;
        state.failed_hops = 0;
        log::append(
            &Paths::guard_log(),
            "rotation pause is over — trying again on the next limit",
        );
    }
    if now < state.backoff_until as i64 {
        if now - state.backoff_logged as i64 >= 60 {
            state.backoff_logged = now as f64;
            state.save();
            let left = (state.backoff_until as i64 - now) / 60;
            log::append(
                &Paths::guard_log(),
                format!(
                    "limit seen again, but auto-rotation is paused for ~{left} more min \
                     (new IPs kept hitting the limit immediately)"
                ),
            );
        }
        return true;
    }

    let hops_max = FAILED_HOPS_MAX;
    state.hops_max = hops_max; // the app shows "address N of up to <this>"
    let last_hop = state.last_ok_hop as i64;
    if last_hop != 0 && now - last_hop <= REWALL_SECONDS {
        if state.hop_counted != last_hop {
            state.hop_counted = last_hop;
            state.failed_hops += 1;
            uncount_unverified_ip(state);
            log::append(
                &Paths::guard_log(),
                format!(
                    "limit came back {}s after the last IP change (failed attempt {} of {hops_max})",
                    now - last_hop,
                    state.failed_hops
                ),
            );
        }
    } else if last_hop != 0 {
        // The previous IP lasted long enough: this isn't a rotation loop.
        state.failed_hops = 0;
    }

    if state.failed_hops >= hops_max {
        state.backoff_until = (now + BACKOFF_SECONDS) as f64;
        state.backoff_logged = now as f64;
        state.pause_started = now as f64;
        log::append(
            &Paths::guard_log(),
            format!(
                "pausing auto-rotation for {} min: the last {hops_max} new addresses hit the limit again \
                 immediately. It will try one more address by itself after that; you can also press \
                 'Get a new IP'.",
                BACKOFF_SECONDS / 60
            ),
        );
        log::append(&Paths::guard_log(), used_up_line(now));
    }
    state.save();
    now < state.backoff_until as i64
}

fn used_up_line(now: i64) -> String {
    let (at, to) = free_limit_back(now);
    let clock = clock_local(at);
    if to > 0 {
        format!(
            "every address tried today is used up. OpenCode refills them between {clock} and {} (your time). \
             opencode-keepr keeps trying.",
            clock_local(to)
        )
    } else {
        format!(
            "every address tried today is used up. OpenCode refills them around {clock} (your time). \
             opencode-keepr keeps trying."
        )
    }
}

/// `HH:MM` in the PC's current time zone.
fn clock_local(at: i64) -> String {
    const UNIX_TO_FILETIME: i64 = 11_644_473_600;
    let ticks = (at.saturating_add(UNIX_TO_FILETIME)).saturating_mul(10_000_000);
    let filetime = windows::Win32::Foundation::FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    let mut utc = windows::Win32::Foundation::SYSTEMTIME::default();
    let mut local = windows::Win32::Foundation::SYSTEMTIME::default();
    let converted = unsafe {
        windows::Win32::System::Time::FileTimeToSystemTime(&filetime, &mut utc).is_ok()
            && windows::Win32::System::Time::SystemTimeToTzSpecificLocalTime(None, &utc, &mut local)
                .is_ok()
    };
    if converted {
        format!("{:02}:{:02}", local.wHour, local.wMinute)
    } else {
        let day = at.rem_euclid(86400);
        format!("{:02}:{:02}", day / 3600, (day % 3600) / 60)
    }
}

/// (model, error text) of the newest free-limit refusal among pending
/// chats, for refusal classification. Empty strings when unknown.
fn newest_refusal(state: &GuardState) -> (String, String) {
    let db = Paths::opencode_db();
    let Ok(conn) = rusqlite::Connection::open_with_flags(
        &db,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    ) else {
        return (String::new(), String::new());
    };
    let _ = conn.busy_timeout(Duration::from_secs(3));
    let sids: Vec<&String> = state.pending.keys().collect();
    let mut best: Option<(i64, String, String)> = None;
    for sid in sids {
        let model = opencode_db::model_for(sid);
        let query = conn.prepare(
            "SELECT time_created, data FROM session_message
             WHERE session_id = ?1 AND data LIKE '%free-limit%'
             ORDER BY time_created DESC LIMIT 1",
        );
        let Ok(mut stmt) = query else { continue };
        let hit = stmt.query_row([sid.as_str()], |row| {
            Ok((
                row.get::<_, i64>(0).unwrap_or(0),
                row.get::<_, Option<String>>(1)?.unwrap_or_default(),
            ))
        });
        if let Ok((created, data)) = hit
            && best.as_ref().is_none_or(|(at, _, _)| created >= *at)
        {
            best = Some((created, model, data));
        }
    }
    best.map(|(_, model, data)| (model, data))
        .unwrap_or_default()
}

/// When the newest free-limit error says its address comes back, else the
/// daily reset window (00:00–01:00 UTC).
fn free_limit_back(now: i64) -> (i64, i64) {
    let db = Paths::opencode_db();
    if db.is_file()
        && let Ok(conn) = rusqlite::Connection::open_with_flags(
            &db,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
    {
        let _ = conn.busy_timeout(Duration::from_secs(3));
        let rows = conn
            .prepare(
                "SELECT time_created, data FROM session_message
                     WHERE data LIKE '%provider.free-limit%'
                     ORDER BY time_created DESC LIMIT 5",
            )
            .and_then(|mut stmt| {
                stmt.query_map([], |row| {
                    Ok((
                        row.get::<_, i64>(0).unwrap_or(0),
                        row.get::<_, Option<String>>(1)?.unwrap_or_default(),
                    ))
                })
                .map(|rows| rows.flatten().collect::<Vec<_>>())
            });
        if let Ok(rows) = rows {
            for (created, data) in rows {
                let Ok(value) = serde_json::from_str::<serde_json::Value>(&data) else {
                    continue;
                };
                let ms = value
                    .get("error")
                    .and_then(|err| err.get("retryAfterMs"))
                    .or_else(|| value.get("retryAfterMs"))
                    .and_then(serde_json::Value::as_f64)
                    .unwrap_or(0.0);
                if ms > 0.0 {
                    let at = created / 1000 + ms as i64 / 1000;
                    if now < at && at < now + 26 * 3600 {
                        return (at, 0);
                    }
                }
            }
        }
    }
    let mut day = now / 86400 * 86400;
    if now >= day + 3600 {
        day += 86400;
    }
    (day.max(now), day + 3600)
}

fn uncount_unverified_ip(state: &mut GuardState) {
    let hop = state.good_unverified;
    if hop != 0.0 && hop == state.last_ok_hop {
        state.good_hops = (state.good_hops - 1).max(0);
        pacing::forget_working(hop as i64);
        state.good_unverified = 0.0;
        state.good_hop_at = 0.0;
    }
}

fn count_good_ip(state: &mut GuardState, verified: bool) {
    let hop = state.last_ok_hop;
    if state.good_hop_at != hop {
        state.good_hop_at = hop;
        state.good_hops += 1;
        if hop > 0.0 {
            pacing::note_working(hop as i64);
        }
        if !verified {
            state.good_unverified = hop;
            return;
        }
    }
    if verified {
        state.good_unverified = 0.0;
    }
}

fn count_new_ip(state: &mut GuardState, now: i64) {
    let day = next_free_reset(now);
    if state.day_key != day {
        state.day_key = day;
        state.day_hops = 0;
    }
    state.day_hops += 1;
}

fn blacklist_add(state: &mut GuardState, addr: &str, now: i64) {
    let prefix = egress::normalize_v6_64(addr);
    if prefix.is_empty() {
        return;
    }
    let until = next_free_reset(now);
    let mut burnt: BTreeMap<String, f64> = state
        .burnt_until
        .iter()
        .filter(|(_, expires)| **expires > now as f64)
        .map(|(key, value)| (key.clone(), *value))
        .collect();
    burnt.remove(&prefix); // re-insert at the end: newest last
    burnt.insert(prefix, until as f64);
    if burnt.len() > BLACKLIST_MAX {
        let keep_from = burnt.len() - BLACKLIST_MAX;
        burnt = burnt.into_iter().skip(keep_from).collect();
    }
    state.blacklist = burnt.keys().cloned().collect();
    state.burnt_until = burnt;
}

fn is_burnt(state: &GuardState, addr: &str) -> bool {
    let prefix = egress::normalize_v6_64(addr);
    if prefix.is_empty() {
        return false;
    }
    if state.burnt_until.get(&prefix).copied().unwrap_or(0.0) > paths::unix_now() as f64 {
        return true;
    }
    false
}

fn read_new_log_bytes(state: &mut GuardState, scan: bool) -> (bool, Vec<String>) {
    let path = Paths::opencode_log();
    let Ok(meta) = std::fs::metadata(&path) else {
        return (false, Vec::new());
    };
    let size = meta.len();
    let mut offset = state.offset.max(0) as u64;
    if !scan {
        if size != offset {
            state.offset = size as i64;
            state.save();
        }
        return (false, Vec::new());
    }
    if size < offset {
        offset = 0;
    }
    let delta = size - offset;
    let mut wall = false;
    let mut sessions: Vec<String> = Vec::new();
    if delta > 0
        && delta < MAX_READ_BYTES
        && let Ok(mut file) = std::fs::File::open(&path)
        && file.seek(SeekFrom::Start(offset)).is_ok()
    {
        let mut bytes = Vec::with_capacity(delta as usize);
        if file.read_to_end(&mut bytes).is_ok() {
            let chunk = String::from_utf8_lossy(&bytes).into_owned();
            let lower = chunk.to_ascii_lowercase();
            if WALL_PATTERNS.iter().any(|pattern| lower.contains(pattern)) {
                for line in chunk.lines() {
                    let low = line.to_ascii_lowercase();
                    if !WALL_PATTERNS.iter().any(|pattern| low.contains(pattern)) {
                        continue;
                    }
                    wall = true;
                    if let Some(sid) = session_id_in(line)
                        && !sessions.contains(&sid)
                    {
                        sessions.push(sid);
                    }
                }
            }
        }
    }
    state.offset = size as i64;
    state.save();
    (wall, sessions)
}

fn session_id_in(line: &str) -> Option<String> {
    let start = line.find("sessionID=")? + "sessionID=".len();
    let rest = &line[start..];
    let id: String = rest
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
        .collect();
    if id.starts_with("ses_") && id.len() > 4 {
        Some(id)
    } else {
        None
    }
}

fn rotate(state: &mut GuardState, warp_bin: Option<&Path>) {
    let mode = egress::load().mode;
    if !warp_mode(&mode) {
        return;
    }
    let now = paths::unix_now() as i64;
    let wait_until = pacing::next_address_at(&mode, now);
    if wait_until > 0 {
        if state.pace_logged as i64 != wait_until {
            state.pace_logged = wait_until as f64;
            log::append(
                &Paths::guard_log(),
                format!(
                    "next new address in ~{} min (spreading use of the shared addresses)",
                    ((wait_until - now + 59) / 60).max(1)
                ),
            );
        }
        if !state.pending.is_empty() {
            state.next_address_at = wait_until.min(now + 60) as f64;
        }
        state.save();
        return;
    }
    if state.next_address_at != 0.0 {
        state.next_address_at = 0.0;
        state.save();
    }
    rotate_connection(state, warp_bin);
}

fn rotate_connection(state: &mut GuardState, warp_bin: Option<&Path>) {
    let now = paths::unix_now() as i64;
    heartbeat();
    let Some(_warp_bin) = warp_bin else {
        log::append(
            &Paths::guard_log(),
            "wall detected but warp-cli is not installed for WARP rotation",
        );
        return;
    };

    let scope = egress::scope();
    let old_v6 = current_warp_ip(&scope);
    let old_prefix = egress::normalize_v6_64(&old_v6);
    log::append(
        &Paths::guard_log(),
        format!(
            "wall detected — rotating WARP /64 (was: {})",
            if old_v6.is_empty() { "?" } else { &old_v6 }
        ),
    );
    blacklist_add(state, &old_v6, now);
    state.save();

    let _pause = PauseGuard::new();
    let mut new_v6 = String::new();
    for attempt in 1..=MAX_HOP_TRIES {
        heartbeat();
        match warp::hop_once(&scope, 3) {
            None => {
                if egress::path_leaking(60) {
                    // WARP says Connected but sends traffic out with the user's
                    // own IP. More hops won't change that.
                    log::append(
                        &Paths::guard_log(),
                        format!(
                            "try {attempt}: WARP is connected but traffic leaves with your own IP — \
                             not rotating further; OpenCode stays blocked until WARP is repaired"
                        ),
                    );
                    break;
                }
                log::append(
                    &Paths::guard_log(),
                    format!("try {attempt}: tunnel repair failed"),
                );
            }
            Some(cand) => {
                if !old_prefix.is_empty() && egress::normalize_v6_64(&cand) == old_prefix {
                    log::append(
                        &Paths::guard_log(),
                        format!(
                            "try {attempt}: WARP returned the same address again ({cand}) — not a new IP"
                        ),
                    );
                    continue;
                }
                if is_burnt(state, &cand) {
                    log::append(
                        &Paths::guard_log(),
                        format!(
                            "try {attempt}: cloudflare returned a blacklisted /64 ({cand}) — again"
                        ),
                    );
                    continue;
                }
                new_v6 = cand;
                break;
            }
        }
    }
    if new_v6.is_empty() && !egress::path_leaking(60) {
        log::append(
            &Paths::guard_log(),
            "everything blacklisted — recycling oldest block",
        );
        if let Some(cand) = warp::hop_once(&scope, 3) {
            new_v6 = cand;
        }
    }
    drop(_pause);

    state.last_hop = now;
    let same_address = !old_prefix.is_empty()
        && !new_v6.is_empty()
        && egress::normalize_v6_64(&new_v6) == old_prefix;
    if !new_v6.is_empty() && !same_address {
        state.current = new_v6.clone();
        state.hops += 1;
        count_new_ip(state, now);
        state.save();
        log::append(
            &Paths::guard_log(),
            format!("rotated #{}: {old_v6} -> {new_v6} ✓", state.hops),
        );
        let _ = std::fs::write(
            Paths::lane_dir().join("edge_reroll"),
            paths::unix_now().to_string(),
        );
        state.last_ok_hop = paths::unix_now() as f64;
        // Credit the tokens used through the previous address to it.
        let total_tokens = opencode_db::token_total();
        if state.token_total_at_last_hop == 0 {
            state.token_total_at_last_hop = total_tokens;
        } else if total_tokens > state.token_total_at_last_hop {
            let delta = total_tokens - state.token_total_at_last_hop;
            if !state.token_ip.is_empty() {
                *state
                    .tokens_by_ip
                    .entry(state.token_ip.clone())
                    .or_insert(0) += delta;
            }
            state.token_total_at_last_hop = total_tokens;
        }
        state.token_ip = egress::normalize_v6_64(&new_v6);
        state.fallback_streak = 0;
        state.save();
        dispatch_auto_resume(state);
    } else if same_address {
        // Don't send "continue" to the same limited IP: that is exactly the
        // loop users were seeing.
        state.last_ok_hop = paths::unix_now() as f64;
        state.hop_counted = state.last_ok_hop as i64;
        state.failed_hops += 1;
        state.fallback_streak += 1;
        state.save();
        log::append(
            &Paths::guard_log(),
            format!(
                "rotation ended on the same address ({new_v6}) - chat left paused instead of looping"
            ),
        );
        maybe_fallback_resume(state);
    } else {
        state.fallback_streak += 1;
        state.save();
        log::append(
            &Paths::guard_log(),
            "rotation failed - keeper will keep the tunnel alive, retrying next wall",
        );
        maybe_fallback_resume(state);
    }
}

fn current_warp_ip(scope: &str) -> String {
    if let Some(ip) = warp::egress_ip(scope, 8) {
        return ip;
    }
    if let Some(addr) = warp::local_v6()
        && paths::is_cloudflare_v6(&addr)
    {
        return addr.to_string();
    }
    String::new()
}

/// When rotation keeps failing in the same stuck episode and a fallback
/// model is configured, continue the waiting chats once on that model
/// instead of leaving them stopped. Each chat gets one fallback attempt
/// per episode; a successful normal rotation resets the streak and the
/// per-chat marks.
fn maybe_fallback_resume(state: &mut GuardState) {
    if state.fallback_streak < 3 || state.pending.is_empty() {
        return;
    }
    if !warp_mode(&egress::load().mode) {
        return;
    }
    if !auto_resume::is_enabled() {
        return;
    }
    let Some(model) = auto_resume::fallback_model() else {
        return;
    };
    let sids: Vec<String> = state
        .pending
        .keys()
        .filter(|sid| !state.fallback_tried.contains_key(*sid))
        .cloned()
        .collect();
    if sids.is_empty() {
        return;
    }
    let now = paths::unix_now() as f64;
    for sid in &sids {
        state.fallback_tried.insert(sid.clone(), now);
    }
    state.save();
    thread::sleep(Duration::from_secs(3));
    let (sent, message) = auto_resume::resume_after_rotation_with_model(&sids, Some(&model));
    let quota_note = if auto_resume::is_quota_error(&message) {
        " (fallback quota also exhausted)"
    } else {
        ""
    };
    log::append(
        &Paths::guard_log(),
        format!(
            "[fallback] no fresh address after {} failed rotations; continued {sent} chat(s) on {model}{quota_note}: {message}",
            state.fallback_streak
        ),
    );
    for sid in &sids {
        state.resumed.insert(sid.clone(), now);
        state.pending.remove(sid);
    }
    prune(state, paths::unix_now() as i64);
    state.save();
}

/// Test the fresh address in the hidden probe chat before the user's
/// chats are told to continue. Returns true when the address is spent:
/// the caller then blacklists it and keeps rotating instead of resuming.
fn probe_fresh_ip(state: &mut GuardState, sids: &[String]) -> bool {
    if !auto_resume::is_enabled() || sids.is_empty() {
        return false;
    }
    let model = sids
        .first()
        .map(|sid| opencode_db::model_for(sid))
        .unwrap_or_default();
    if model.is_empty() || model.starts_with("opencode/") {
        // The probe chat shares the stopped chat's model family; the
        // anonymous free tier is handled by refusal classification.
        return false;
    }
    let (verdict, note) = ip_probe::check_ip(&model, &state.current);
    ip_probe::log_probe(verdict, &note);
    match verdict {
        Verdict::Spent => {
            let now = paths::unix_now() as i64;
            let spent_ip = state.current.clone();
            blacklist_add(state, &spent_ip, now);
            state.probe_spent = state.last_ok_hop;
            state.current.clear();
            state.save();
            true
        }
        Verdict::Works | Verdict::Unknown => false,
    }
}

fn dispatch_auto_resume(state: &mut GuardState) {
    let mode = egress::load().mode;
    if !warp_mode(&mode) {
        return;
    }
    let sids = resumable(state, paths::unix_now() as i64);
    if probe_fresh_ip(state, &sids) {
        // Address already spent: leave pending intact so the next wall
        // (probe_wall) rotates again without touching the user's chats.
        return;
    }
    if !auto_resume::is_enabled() {
        let cleared = opencode_db::clear_free_limit();
        if cleared > 0 {
            log::append(
                &Paths::guard_log(),
                format!("[auto-resume] cleared {cleared} rate limit entries from database"),
            );
        }
        count_good_ip(state, false);
        log::append(
            &Paths::guard_log(),
            "[auto-resume] auto-resume is disabled in the app",
        );
    } else {
        // The proxy closes OpenCode's old tunnels within ~2 s of the IP change.
        thread::sleep(Duration::from_secs(3));
        let (sent, message) = auto_resume::resume_after_rotation(&sids);
        count_good_ip(state, false);
        let status = if sent > 0 {
            "request started"
        } else {
            "request not started"
        };
        log::append(
            &Paths::guard_log(),
            format!("[auto-resume] {status}: {message}"),
        );
    }
    let now = paths::unix_now() as f64;
    for sid in &sids {
        state.resumed.insert(sid.clone(), now);
        state.pending.remove(sid);
        state.fallback_tried.remove(sid);
    }
    prune(state, paths::unix_now() as i64);
    state.save();
}

fn rescue_stuck_at_start(state: &mut GuardState, warp_bin: Option<&Path>, asked: bool) {
    let now = paths::unix_now() as i64;
    let mode = egress::load().mode;
    if !warp_mode(&mode) {
        return;
    }
    if asked && now < state.backoff_until as i64 {
        state.backoff_until = 0.0;
        state.failed_hops = 0;
        state.backoff_logged = 0.0;
        state.hop_counted = 0;
    } else if !asked && now < state.backoff_until as i64 {
        return;
    }

    let mut stuck = opencode_db::stuck_sessions(STUCK_LOOKBACK, 0);
    let stale = opencode_db::stale_chats(&stuck, now as u64);
    stuck.retain(|sid| !stale.contains(sid));

    if !asked && !stuck.is_empty() && now - state.last_hop < COOLDOWN_SECONDS {
        return;
    }
    if stuck.is_empty() {
        if asked {
            log::append(
                &Paths::guard_log(),
                "asked to help chats stopped at the free limit, but none are stopped now",
            );
        }
        return;
    }
    if asked {
        log::append(
            &Paths::guard_log(),
            format!(
                "the user asked to help {} chat(s) stopped at the free limit — getting a new IP and \
                 sending them 'continue'",
                stuck.len()
            ),
        );
    } else {
        log::append(
            &Paths::guard_log(),
            format!(
                "{} chat(s) were already stuck on the free limit when the guard started — getting a \
                 new IP and sending them 'continue'",
                stuck.len()
            ),
        );
    }
    add_pending(state, &stuck, now);
    state.save();
    rotate(state, warp_bin);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_session_ids() {
        assert_eq!(
            session_id_in("error sessionID=ses_abc123 quota").as_deref(),
            Some("ses_abc123")
        );
        assert_eq!(session_id_in("no session here"), None);
        assert_eq!(session_id_in("sessionID=nope"), None);
    }

    #[test]
    fn wall_patterns_match_known_logs() {
        assert!(WALL_PATTERNS.contains(&"quota exceeded"));
        assert!(WALL_PATTERNS.contains(&"resource_exhausted"));
    }

    #[test]
    fn next_reset_is_after_one_utc() {
        let day = 1_700_006_400;
        assert_eq!(next_free_reset(day + 100), day + 86400 + RESET_SHAPE);
        assert_eq!(next_free_reset(day + 4000), day + 86400 + RESET_SHAPE);
    }

    const RESET_SHAPE: i64 = 3900;
}
