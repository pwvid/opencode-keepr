//! IP probe: test a fresh WARP address in a hidden chat before telling the
//! user's chats to continue.
//!
//! Since shared WARP addresses arrive with their free messages already used
//! up, sending "continue" after every rotation spams the user's chats with
//! dozens of continue messages the model then has to read. Instead, after a
//! rotation the guard sends one small message to its own archived test chat
//! (same model, same proxy path):
//!
//! - it answers  -> the address works: continue the user's chats (once each);
//! - free limit  -> the address is spent: blacklist it, user's chats untouched;
//! - can't tell  -> continue as before, so it never does worse.
//!
//! The test chat is created by OpenCode itself (`--archived`, reused) because
//! made-up session ids get a different limit. If two different addresses ever
//! report the same "back at" time, the test chat itself is the limited one:
//! that answer is ignored and a fresh test chat is made next time.
//! Ported from OpenHop's `ip_probe.py`.

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::Duration;

use rusqlite::{Connection, OpenFlags};
use serde_json::{Map, Value};

use crate::core::log;
use crate::core::opencode;
use crate::core::paths::{self, Paths};

const WAIT_SECONDS: u64 = 45;
const MAX_MESSAGES: u64 = 40;
const SAME_BACK_SECONDS: f64 = 5.0;
const TITLE: &str = "opencode-keepr · IP test";
const MESSAGE: &str = "hola (opencode-keepr IP test: reply only with ok)";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Works,
    Spent,
    Unknown,
}

fn state_file() -> PathBuf {
    Paths::guard_dir().join("ip_probe.json")
}

fn probe_dir() -> PathBuf {
    Paths::guard_dir().join("ip-test")
}

fn log_file() -> PathBuf {
    Paths::guard_dir().join("ip_probe.log")
}

#[derive(Clone, Debug, Default)]
struct ProbeState {
    sid: String,
    model: String,
    day: String,
    count: u64,
    drop: bool,
    last_spent_ip: String,
    last_spent_back_at: f64,
}

fn load_state() -> ProbeState {
    let Ok(bytes) = std::fs::read(state_file()) else {
        return ProbeState::default();
    };
    let Ok(value) = serde_json::from_slice::<Value>(&bytes) else {
        return ProbeState::default();
    };
    let get_str = |key: &str| {
        value
            .get(key)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    };
    let last_spent = value.get("last_spent").cloned().unwrap_or(Value::Null);
    ProbeState {
        sid: get_str("sid"),
        model: get_str("model"),
        day: get_str("day"),
        count: value.get("count").and_then(Value::as_u64).unwrap_or(0),
        drop: value.get("drop").and_then(Value::as_bool).unwrap_or(false),
        last_spent_ip: last_spent
            .get("ip")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        last_spent_back_at: last_spent
            .get("back_at")
            .and_then(Value::as_f64)
            .unwrap_or(0.0),
    }
}

fn save_state(state: &ProbeState) {
    let mut map = Map::new();
    map.insert("sid".into(), Value::String(state.sid.clone()));
    map.insert("model".into(), Value::String(state.model.clone()));
    map.insert("day".into(), Value::String(state.day.clone()));
    if state.count > 0 {
        map.insert("count".into(), Value::Number(state.count.into()));
    }
    if state.drop {
        map.insert("drop".into(), Value::Bool(true));
    }
    if !state.last_spent_ip.is_empty() || state.last_spent_back_at > 0.0 {
        let mut last = Map::new();
        last.insert("ip".into(), Value::String(state.last_spent_ip.clone()));
        if let Some(n) = serde_json::Number::from_f64(state.last_spent_back_at) {
            last.insert("back_at".into(), Value::Number(n));
        }
        map.insert("last_spent".into(), Value::Object(last));
    }
    let _ = Paths::ensure();
    let _ = std::fs::write(
        state_file(),
        serde_json::to_vec_pretty(&Value::Object(map)).unwrap_or_default(),
    );
}

fn today_utc() -> String {
    // Days since epoch -> YYYY-MM-DD without chrono.
    let days = (paths::unix_now() / 86400) as i64;
    let (y, m, d) = civil_from_days(days);
    format!("{y:04}-{m:02}-{d:02}")
}

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    // Walk whole 400-year cycles (146097 days), then years, then months.
    let mut year = 1970;
    let mut days = z;
    while days >= 146_097 {
        days -= 146_097;
        year += 400;
    }
    loop {
        let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
        let year_days = if leap { 366 } else { 365 };
        if days < year_days {
            break;
        }
        days -= year_days;
        year += 1;
    }
    let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    let month_days = [
        31,
        if leap { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    let mut month = 1u32;
    for len in month_days {
        if days < len {
            break;
        }
        days -= len;
        month += 1;
    }
    (year, month, (days + 1) as u32)
}

fn open_db_read() -> Option<Connection> {
    let db = Paths::opencode_db();
    if !db.is_file() {
        return None;
    }
    let conn = Connection::open_with_flags(
        &db,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .ok()?;
    let _ = conn.busy_timeout(Duration::from_secs(3));
    Some(conn)
}

fn last_seq(conn: &Connection, sid: &str) -> i64 {
    if sid.is_empty() {
        return -1;
    }
    conn.query_row(
        "SELECT MAX(seq) FROM session_message WHERE session_id = ?1",
        [sid],
        |row| row.get::<_, Option<i64>>(0),
    )
    .ok()
    .flatten()
    .unwrap_or(-1)
}

/// (verdict, back_at_unix_seconds, note) from the first assistant answer in
/// the test chat after `since_ms` and after message `after_seq`.
fn answer(
    conn: &Connection,
    sid: &str,
    since_ms: i64,
    after_seq: i64,
) -> Option<(Verdict, f64, String)> {
    let mut stmt = conn
        .prepare(
            "SELECT time_created, data FROM session_message
             WHERE session_id = ?1 AND type = 'assistant' AND time_created >= ?2 AND seq > ?3
             ORDER BY seq",
        )
        .ok()?;
    let rows = stmt
        .query_map(
            [sid, &since_ms.to_string(), &after_seq.to_string()],
            |row| {
                Ok((
                    row.get::<_, i64>(0).unwrap_or(0),
                    row.get::<_, Option<String>>(1)?.unwrap_or_default(),
                ))
            },
        )
        .ok()?;
    let rows: Vec<(i64, String)> = rows.flatten().collect();
    for (created, data) in rows {
        let Ok(value) = serde_json::from_str::<Value>(&data) else {
            continue;
        };
        let err = value.get("error");
        if let Some(err) = err.filter(|e| !e.is_null()) {
            if is_free_limit_error(err) {
                let wait = free_limit_wait_seconds(err, &value);
                let back_at = if wait > 0.0 {
                    created as f64 / 1000.0 + wait
                } else {
                    0.0
                };
                return Some((Verdict::Spent, back_at, String::new()));
            }
            let note = err
                .get("type")
                .and_then(Value::as_str)
                .or_else(|| err.get("message").and_then(Value::as_str))
                .unwrap_or("another error")
                .chars()
                .take(120)
                .collect();
            return Some((Verdict::Unknown, 0.0, note));
        }
        let has_content = value
            .get("content")
            .map(|c| {
                !c.is_null() && c.as_array().is_none_or(|a| !a.is_empty())
                    || c.as_str().is_some_and(|s| !s.is_empty())
            })
            .unwrap_or(false);
        let out_tokens = value
            .get("tokens")
            .and_then(|t| t.get("output"))
            .and_then(Value::as_f64)
            .unwrap_or(0.0);
        if has_content || out_tokens > 0.0 {
            return Some((Verdict::Works, 0.0, String::new()));
        }
    }
    None
}

fn is_free_limit_error(err: &Value) -> bool {
    let text = err.to_string().to_ascii_lowercase();
    text.contains("free-limit")
        || text.contains("free limit")
        || text.contains("provider.free-limit")
}

fn free_limit_wait_seconds(err: &Value, message: &Value) -> f64 {
    let ms = err
        .get("retryAfterMs")
        .and_then(Value::as_f64)
        .or_else(|| message.get("retryAfterMs").and_then(Value::as_f64))
        .unwrap_or(0.0);
    ms / 1000.0
}

fn find_session_id_in_log() -> Option<String> {
    let text = std::fs::read_to_string(log_file()).ok()?;
    let marker = "\"sessionID\"";
    let start = text.find(marker)?;
    let rest = &text[start + marker.len()..];
    let quoted = rest.trim_start_matches([':', ' ', '\t']);
    let quoted = quoted.strip_prefix('"')?;
    let end = quoted.find('"')?;
    let sid = &quoted[..end];
    sid.starts_with("ses_").then(|| sid.to_string())
}

fn kill_child(child: &mut std::process::Child) {
    let _ = child.kill();
}

fn probe_env() -> Vec<(String, String)> {
    let proxy = format!("http://127.0.0.1:{}", paths::service_proxy_port());
    vec![
        ("HTTPS_PROXY".into(), proxy.clone()),
        ("HTTP_PROXY".into(), proxy.clone()),
        ("https_proxy".into(), proxy.clone()),
        ("http_proxy".into(), proxy),
        ("NO_PROXY".into(), "127.0.0.1,localhost,::1".into()),
        ("no_proxy".into(), "127.0.0.1,localhost,::1".into()),
    ]
}

/// Send the test message through the fresh address. Pure-ish helper used by
/// the guard after a successful rotation; anything inconclusive is Unknown.
pub fn check_ip(model: &str, ip: &str) -> (Verdict, String) {
    if model.is_empty() {
        return (Verdict::Unknown, "no model to test with".into());
    }
    let Some(cli) = opencode::find_cli().filter(|p| !opencode::is_desktop_binary(p)) else {
        return (Verdict::Unknown, "OpenCode CLI not found".into());
    };
    let probe_dir = probe_dir();
    if std::fs::create_dir_all(&probe_dir).is_err() {
        return (Verdict::Unknown, "can't make the test chat's folder".into());
    }

    let mut state = load_state();
    let day = today_utc();
    let reusable = !state.sid.is_empty()
        && state.model == model
        && state.day == day
        && state.count < MAX_MESSAGES
        && !state.drop;
    let mut sid = if reusable {
        state.sid.clone()
    } else {
        String::new()
    };

    let after_seq = open_db_read()
        .map(|conn| last_seq(&conn, &sid))
        .unwrap_or(-1);
    let since_ms = paths::unix_now() as i64 * 1000 - 1500;

    let mut cmd = Command::new(&cli);
    cmd.args(["run", "--format", "json", "--model", model]);
    if !sid.is_empty() {
        cmd.args(["--session", &sid]);
    } else {
        cmd.args(["--archived", "--title", TITLE]);
    }
    cmd.arg(MESSAGE)
        .current_dir(&probe_dir)
        .envs(probe_env())
        .stdin(Stdio::null())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }

    let log_path = log_file();
    match std::fs::File::create(&log_path) {
        Ok(file) => {
            cmd.stdout(file);
        }
        Err(_) => {
            cmd.stdout(Stdio::null());
        }
    }
    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(err) => return (Verdict::Unknown, format!("couldn't start OpenCode: {err}")),
    };

    let deadline = std::time::Instant::now() + Duration::from_secs(WAIT_SECONDS);
    let mut found: Option<(Verdict, f64, String)> = None;
    let mut ended_at: Option<std::time::Instant> = None;
    while std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_secs(1));
        if sid.is_empty() {
            if let Some(found_sid) = find_session_id_in_log() {
                sid = found_sid;
                state.sid = sid.clone();
                state.model = model.to_string();
                state.day = day.clone();
                state.count = 0;
                state.drop = false;
                save_state(&state);
            }
        }
        if let Some(conn) = open_db_read() {
            found = answer(&conn, &sid, since_ms, after_seq);
        }
        if found.is_some() {
            break;
        }
        if child.try_wait().ok().flatten().is_some() {
            let ended = ended_at.get_or_insert_with(std::time::Instant::now);
            if ended.elapsed() > Duration::from_secs(3) {
                break;
            }
        }
    }
    kill_child(&mut child);
    let _ = child.wait();

    state = load_state();
    state.count = state.count.saturating_add(1);

    let Some((verdict, back_at, note)) = found else {
        save_state(&state);
        let tail = std::fs::read_to_string(&log_path)
            .map(|text| {
                text.lines()
                    .rfind(|line| !line.trim().is_empty())
                    .unwrap_or_default()
                    .chars()
                    .take(160)
                    .collect::<String>()
            })
            .unwrap_or_default();
        return (
            Verdict::Unknown,
            if tail.is_empty() {
                "no answer in time".into()
            } else {
                tail
            },
        );
    };

    if verdict == Verdict::Spent {
        let same_back = !ip.is_empty()
            && !state.last_spent_ip.is_empty()
            && state.last_spent_ip != ip
            && back_at > 0.0
            && state.last_spent_back_at > 0.0
            && (state.last_spent_back_at - back_at).abs() <= SAME_BACK_SECONDS;
        if same_back {
            // Different addresses, same "back at": the test chat itself is
            // limited. Ignore it and make a fresh test chat next time.
            state.drop = true;
            state.last_spent_ip.clear();
            state.last_spent_back_at = 0.0;
            save_state(&state);
            return (
                Verdict::Unknown,
                "the test chat itself is limited (a new one is made next time)".into(),
            );
        }
        state.last_spent_ip = ip.to_string();
        state.last_spent_back_at = back_at;
        save_state(&state);
        let back = if back_at > 0.0 {
            format!(" (back around unix {back_at:.0})")
        } else {
            String::new()
        };
        return (
            Verdict::Spent,
            format!("its free messages are used up{back}"),
        );
    }

    state.last_spent_ip.clear();
    state.last_spent_back_at = 0.0;
    save_state(&state);
    (
        verdict,
        if note.is_empty() {
            if verdict == Verdict::Works {
                "it answered".into()
            } else {
                String::new()
            }
        } else {
            note
        },
    )
}

pub fn log_probe(verdict: Verdict, note: &str) {
    let label = match verdict {
        Verdict::Works => "works",
        Verdict::Spent => "spent",
        Verdict::Unknown => "unknown",
    };
    log::append(&Paths::guard_log(), format!("[ip-probe] {label}: {note}"));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_dates_are_sane() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(19_775), (2024, 2, 22));
        assert_eq!(civil_from_days(19_782), (2024, 2, 29)); // leap day
        assert_eq!(civil_from_days(20_089), (2025, 1, 1));
        assert_eq!(today_utc().len(), 10);
    }

    #[test]
    fn free_limit_detection_is_textual() {
        let err = serde_json::json!({"type": "provider.free-limit", "retryAfterMs": 60000});
        assert!(is_free_limit_error(&err));
        assert!(!is_free_limit_error(&serde_json::json!({"type": "other"})));
        assert_eq!(free_limit_wait_seconds(&err, &serde_json::json!({})), 60.0);
    }
}
