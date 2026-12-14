//! Small, read-mostly helpers around OpenCode's SQLite databases.
//!
//! The guard needs to know which chats are still stuck on the free limit, which
//! ones nobody is using any more, and how to send `continue` to them. OpenCode
//! stores all of that in `opencode.db` (or a channel-specific `opencode-*.db`)
//! and in `drafts.sqlite`, so the guard reads the same data OpenCode itself
//! uses.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{Connection, OpenFlags, params, params_from_iter, types::Value};
use serde_json::Value as Json;

use crate::core::paths::{self, Paths};

#[derive(Clone, Debug, Default)]
pub struct SessionInfo {
    pub id: String,
    pub directory: String,
    pub title: String,
}

#[derive(Clone, Debug, Default)]
pub struct WorkStats {
    pub projects: i64,
    pub sessions: i64,
}

/// Row counts for the status card.
pub fn work_stats() -> WorkStats {
    let db = Paths::opencode_db();
    let Some(conn) = open_read(&db) else {
        return WorkStats::default();
    };
    let count = |table: &str| -> i64 {
        conn.query_row(&format!("SELECT count(*) FROM {table}"), [], |row| {
            row.get::<_, i64>(0)
        })
        .unwrap_or(0)
    };
    WorkStats {
        projects: count("project"),
        sessions: count("session_v2"),
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct TokenBreakdown {
    pub input: i64,
    pub output: i64,
    pub reasoning: i64,
    pub cache_read: i64,
    pub cache_write: i64,
}

impl TokenBreakdown {
    /// Input + output + reasoning (cache excluded).
    pub fn tokens(&self) -> i64 {
        self.input + self.output + self.reasoning
    }

    pub fn cache(&self) -> i64 {
        self.cache_read + self.cache_write
    }

    fn add(&mut self, other: &TokenBreakdown) {
        self.input += other.input;
        self.output += other.output;
        self.reasoning += other.reasoning;
        self.cache_read += other.cache_read;
        self.cache_write += other.cache_write;
    }
}

#[derive(Clone, Debug, Default)]
pub struct TokenStats {
    pub total: TokenBreakdown,
    pub today: TokenBreakdown,
}

/// Token usage from OpenCode's database, broken down by kind. Defensive
/// about schema changes: newer builds keep per-session totals in
/// `session_v2`, older ones only have per-message rows.
pub fn token_stats() -> TokenStats {
    let db = Paths::opencode_db();
    let Some(conn) = open_read(&db) else {
        return TokenStats::default();
    };
    stats_conn(&conn, today_start_unix())
}

/// All-time token total only (input+output+reasoning; cheap: one aggregate
/// over per-session rows).
pub fn token_total() -> i64 {
    let db = Paths::opencode_db();
    let Some(conn) = open_read(&db) else {
        return 0;
    };
    total_breakdown_conn(&conn).tokens()
}

fn stats_conn(conn: &Connection, today_start: i64) -> TokenStats {
    TokenStats {
        total: total_breakdown_conn(conn),
        today: today_breakdown_conn(conn, today_start),
    }
}

fn total_breakdown_conn(conn: &Connection) -> TokenBreakdown {
    for table in ["session_v2", "session"] {
        // Older builds may not have the cache columns yet; retry without.
        let five = format!(
            "SELECT COALESCE(SUM(COALESCE(tokens_input,0)),0), \
             COALESCE(SUM(COALESCE(tokens_output,0)),0), \
             COALESCE(SUM(COALESCE(tokens_reasoning,0)),0), \
             COALESCE(SUM(COALESCE(tokens_cache_read,0)),0), \
             COALESCE(SUM(COALESCE(tokens_cache_write,0)),0) FROM {table}"
        );
        if let Ok(row) = conn.query_row(&five, [], |row| {
            Ok(TokenBreakdown {
                input: row.get(0)?,
                output: row.get(1)?,
                reasoning: row.get(2)?,
                cache_read: row.get(3)?,
                cache_write: row.get(4)?,
            })
        }) {
            return row;
        }
        let three = format!(
            "SELECT COALESCE(SUM(COALESCE(tokens_input,0)),0), \
             COALESCE(SUM(COALESCE(tokens_output,0)),0), \
             COALESCE(SUM(COALESCE(tokens_reasoning,0)),0) FROM {table}"
        );
        if let Ok(row) = conn.query_row(&three, [], |row| {
            Ok(TokenBreakdown {
                input: row.get(0)?,
                output: row.get(1)?,
                reasoning: row.get(2)?,
                ..TokenBreakdown::default()
            })
        }) {
            return row;
        }
    }
    sum_message_breakdown(conn, None).unwrap_or_default()
}

fn today_breakdown_conn(conn: &Connection, today_start: i64) -> TokenBreakdown {
    for table in ["session_message", "message"] {
        if let Some(total) = sum_message_breakdown(conn, Some((table, today_start))) {
            return total;
        }
    }
    TokenBreakdown::default()
}

/// Sum token kinds over message rows. `window` filters by `time_created`
/// (seconds or milliseconds, normalized in SQL). Returns None when the
/// table or columns do not exist in this schema.
fn sum_message_breakdown(conn: &Connection, window: Option<(&str, i64)>) -> Option<TokenBreakdown> {
    let (sql, start) = match window {
        Some((table, start)) => (
            format!(
                "SELECT data FROM {table} WHERE CASE WHEN time_created > 100000000000 \
                 THEN time_created / 1000 ELSE time_created END >= ?1"
            ),
            Some(start),
        ),
        None => ("SELECT data FROM message".to_string(), None),
    };
    let mut stmt = conn.prepare(&sql).ok()?;
    let mut rows = match start {
        Some(start) => stmt.query(params![start]).ok()?,
        None => stmt.query([]).ok()?,
    };
    let mut total = TokenBreakdown::default();
    while let Some(row) = rows.next().ok().flatten() {
        if let Ok(Some(data)) = row.get::<_, Option<String>>(0) {
            total.add(&message_breakdown(&data));
        }
    }
    Some(total)
}

fn message_breakdown(data: &str) -> TokenBreakdown {
    let Ok(Json::Object(map)) = serde_json::from_str::<Json>(data) else {
        return TokenBreakdown::default();
    };
    let Some(tokens) = map.get("tokens").and_then(Json::as_object) else {
        return TokenBreakdown::default();
    };
    let get = |key: &str| tokens.get(key).and_then(Json::as_i64).unwrap_or(0);
    let cache = tokens.get("cache").and_then(Json::as_object);
    TokenBreakdown {
        input: get("input"),
        output: get("output"),
        reasoning: get("reasoning"),
        cache_read: cache
            .and_then(|c| c.get("read"))
            .and_then(Json::as_i64)
            .unwrap_or(0),
        cache_write: cache
            .and_then(|c| c.get("write"))
            .and_then(Json::as_i64)
            .unwrap_or(0),
    }
}

/// Start of the local day containing now, as a Unix timestamp in seconds.
fn today_start_unix() -> i64 {
    let now = paths::unix_now() as i64;
    let local = now + local_offset_seconds(now);
    local - local.rem_euclid(86_400)
}

#[cfg(windows)]
fn local_offset_seconds(at: i64) -> i64 {
    const UNIX_TO_FILETIME: i64 = 11_644_473_600;
    let ticks = at
        .saturating_add(UNIX_TO_FILETIME)
        .saturating_mul(10_000_000);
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
    if !converted {
        return 0;
    }
    let days = days_from_civil(local.wYear as i64, local.wMonth as u32, local.wDay as u32);
    let naive = days * 86_400
        + local.wHour as i64 * 3600
        + local.wMinute as i64 * 60
        + local.wSecond as i64;
    naive - at
}

#[cfg(not(windows))]
fn local_offset_seconds(_at: i64) -> i64 {
    0
}

/// Days since 1970-01-01 for a civil date (Hinnant's algorithm).
fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = if month > 2 { month - 3 } else { month + 9 } as i64;
    let doy = (153 * mp + 2) / 5 + day as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn open_read(path: &Path) -> Option<Connection> {
    if !path.is_file() {
        return None;
    }
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .ok()?;
    let _ = conn.busy_timeout(Duration::from_secs(3));
    Some(conn)
}

fn open_write(path: &Path) -> Option<Connection> {
    if !path.is_file() {
        return None;
    }
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .ok()?;
    let _ = conn.busy_timeout(Duration::from_secs(3));
    Some(conn)
}

fn placeholders(n: usize) -> String {
    vec!["?"; n].join(",")
}

/// Chats whose latest row is an `idle` row carrying the free-limit error: still
/// waiting for help, even if the limit happened before the guard started.
pub fn stuck_sessions(max_age: u64, min_age: u64) -> Vec<String> {
    let db = Paths::opencode_db();
    let Some(conn) = open_read(&db) else {
        return Vec::new();
    };
    let now_ms = paths::unix_now().saturating_mul(1000) as i64;
    let cutoff = now_ms - (max_age as i64) * 1000;
    let end = now_ms - (min_age as i64) * 1000;
    let sql = "SELECT m.session_id, m.data FROM session_message m JOIN (
            SELECT session_id, MAX(seq) AS s FROM session_message WHERE session_id IN (
                SELECT DISTINCT session_id FROM session_message WHERE type = 'idle' AND time_created >= ?1
            ) GROUP BY session_id
        ) last ON m.session_id = last.session_id AND m.seq = last.s
        WHERE m.type = 'idle' AND m.time_created >= ?1 AND m.time_created <= ?2
        AND m.session_id NOT IN (SELECT id FROM session_v2 WHERE time_archived IS NOT NULL)";
    let Ok(mut stmt) = conn.prepare(sql) else {
        return Vec::new();
    };
    let rows = stmt.query_map(params![cutoff, end], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, Option<String>>(1)?.unwrap_or_default(),
        ))
    });
    let Ok(rows) = rows else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for row in rows.flatten() {
        if row.0.is_empty() {
            continue;
        }
        if row.1.contains("provider.free-limit") && !out.contains(&row.0) {
            out.push(row.0);
        }
    }
    out
}

/// Chats among `sids` that are archived (put away by the user, or test runs).
pub fn archived_chats(sids: &[String]) -> HashSet<String> {
    let mut out = HashSet::new();
    if sids.is_empty() {
        return out;
    }
    let db = Paths::opencode_db();
    let Some(conn) = open_read(&db) else {
        return out;
    };
    let sql = format!(
        "SELECT id FROM session_v2 WHERE time_archived IS NOT NULL AND id IN ({})",
        placeholders(sids.len())
    );
    let Ok(mut stmt) = conn.prepare(&sql) else {
        return out;
    };
    let values = sids.iter().cloned().map(Value::Text).collect::<Vec<_>>();
    if let Ok(rows) = stmt.query_map(params_from_iter(values), |row| row.get::<_, String>(0)) {
        out.extend(rows.flatten());
    }
    out
}

/// Chats nobody is using any more: no real user message and no successful run
/// in the last three hours. A chat missing from the database is kept.
pub fn stale_chats(sids: &[String], now: u64) -> HashSet<String> {
    const HELP_WINDOW: u64 = 3 * 3600;
    let mut out = HashSet::new();
    if sids.is_empty() {
        return out;
    }
    let db = Paths::opencode_db();
    let Some(conn) = open_read(&db) else {
        return out;
    };
    let sql = format!(
        "SELECT session_id, MAX(time_created) FROM session_message WHERE session_id IN ({}) AND (
            (type = 'user' AND REPLACE(data, ' ', '') NOT LIKE '%\"text\":\"continue\"%')
            OR (type = 'idle' AND REPLACE(data, ' ', '') LIKE '%\"outcome\":\"succeeded\"%')
        ) GROUP BY session_id",
        placeholders(sids.len())
    );
    let Ok(mut stmt) = conn.prepare(&sql) else {
        return out;
    };
    let values = sids.iter().cloned().map(Value::Text).collect::<Vec<_>>();
    let Ok(rows) = stmt.query_map(params_from_iter(values), |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, Option<i64>>(1)?.unwrap_or(0),
        ))
    }) else {
        return out;
    };
    let cutoff = ((now.saturating_sub(HELP_WINDOW)) * 1000) as i64;
    for (sid, last) in rows.flatten() {
        if last != 0 && last < cutoff {
            out.insert(sid);
        }
    }
    out
}

pub fn latest_session() -> Option<SessionInfo> {
    let db = Paths::opencode_db();
    let conn = open_read(&db)?;
    let mut stmt = conn
        .prepare(
            "SELECT id, directory, title FROM session_v2
             WHERE time_archived IS NULL ORDER BY time_updated DESC LIMIT 1",
        )
        .ok()?;
    stmt.query_row([], |row| {
        Ok(SessionInfo {
            id: row.get::<_, String>(0).unwrap_or_default(),
            directory: row.get::<_, Option<String>>(1)?.unwrap_or_default(),
            title: row.get::<_, Option<String>>(2)?.unwrap_or_default(),
        })
    })
    .ok()
    .filter(|info| !info.id.is_empty())
}

pub fn session_directory(session_id: &str) -> String {
    let db = Paths::opencode_db();
    let Some(conn) = open_read(&db) else {
        return String::new();
    };
    conn.query_row(
        "SELECT directory FROM session_v2 WHERE id = ?1",
        [session_id],
        |row| row.get::<_, Option<String>>(0),
    )
    .ok()
    .flatten()
    .unwrap_or_default()
}

/// The chat's model as `provider/model#variant`, when the database has it.
#[allow(dead_code)] // used by the hidden IP test in v1.1
pub fn model_for(session_id: &str) -> String {
    let db = Paths::opencode_db();
    let Some(conn) = open_read(&db) else {
        return String::new();
    };
    let raw: Option<String> = conn
        .query_row(
            "SELECT model FROM session_v2 WHERE id = ?1",
            [session_id],
            |row| row.get::<_, Option<String>>(0),
        )
        .ok()
        .flatten();
    let Some(raw) = raw else {
        return String::new();
    };
    let Ok(model) = serde_json::from_str::<Json>(&raw) else {
        return String::new();
    };
    let provider = model
        .get("providerID")
        .and_then(Json::as_str)
        .unwrap_or_default();
    let id = model.get("id").and_then(Json::as_str).unwrap_or_default();
    if provider.is_empty() || id.is_empty() {
        return String::new();
    }
    let mut out = format!("{provider}/{id}");
    if let Some(variant) = model.get("variant").and_then(Json::as_str)
        && !variant.is_empty()
        && variant != "default"
    {
        out.push('#');
        out.push_str(variant);
    }
    out
}

/// Delete the client-side free-limit / upsell lockout rows OpenCode Desktop
/// keeps in `drafts.sqlite`. Even after an IP rotation the UI stays blocked
/// until these timestamps are purged.
pub fn clear_free_limit() -> usize {
    clear_free_limit_at(&drafts_paths())
}

fn clear_free_limit_at(candidates: &[PathBuf]) -> usize {
    let mut deleted = 0usize;
    for path in candidates {
        let Some(conn) = open_write(path) else {
            continue;
        };
        let result = conn.execute(
            "DELETE FROM state WHERE key IN ('free-limit', 'go-upsell')
             OR key LIKE '%free%limit%' OR key LIKE '%quota%exceeded%' OR key LIKE '%upsell%'",
            [],
        );
        if let Ok(count) = result {
            deleted += count;
        }
    }
    deleted
}

fn drafts_paths() -> Vec<PathBuf> {
    let home = paths::home();
    let roaming = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join("AppData").join("Roaming"));
    vec![
        roaming.join("ai.opencode.desktop").join("drafts.sqlite"),
        home.join(".config")
            .join("ai.opencode.desktop")
            .join("drafts.sqlite"),
        home.join(".local")
            .join("share")
            .join("opencode")
            .join("drafts.sqlite"),
    ]
}

/// True/false when the database can answer whether a new user message arrived
/// after `since_ms`, `None` when the chat or database is unavailable.
pub fn continue_arrived(session_id: &str, since_ms: i64) -> Option<bool> {
    let db = Paths::opencode_db();
    let conn = open_read(&db)?;
    let exists: Option<i64> = conn
        .query_row(
            "SELECT 1 FROM session_v2 WHERE id = ?1",
            [session_id],
            |row| row.get(0),
        )
        .ok();
    exists?;
    let result = conn.query_row(
        "SELECT 1 FROM session_message
         WHERE session_id = ?1 AND type = 'user' AND time_created >= ?2 LIMIT 1",
        params![session_id, since_ms],
        |row| row.get::<_, i64>(0),
    );
    match result {
        Ok(_) => Some(true),
        Err(rusqlite::Error::QueryReturnedNoRows) => Some(false),
        Err(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placeholder_list() {
        assert_eq!(placeholders(3), "?,?,?");
    }

    #[test]
    fn draft_paths_have_the_expected_shape() {
        let paths = drafts_paths();
        assert!(
            paths
                .iter()
                .any(|p| p.ends_with(Path::new("ai.opencode.desktop").join("drafts.sqlite")))
        );
    }

    #[test]
    fn clears_free_limit_rows_and_keeps_others() {
        let dir =
            std::env::temp_dir().join(format!("opencode-keepr-drafts-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("drafts.sqlite");
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(
            "CREATE TABLE state (key TEXT PRIMARY KEY, value TEXT);
             INSERT INTO state VALUES
                ('free-limit', 'x'),
                ('go-upsell', 'x'),
                ('some-free-limit-key', 'x'),
                ('quota-exceeded', 'x'),
                ('unrelated', 'keep');",
        )
        .unwrap();
        drop(conn);

        let deleted = clear_free_limit_at(&[path.clone(), dir.join("missing.sqlite")]);
        assert_eq!(deleted, 4);
        let conn = Connection::open(&path).unwrap();
        let keys: Vec<String> = conn
            .prepare("SELECT key FROM state ORDER BY key")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .flatten()
            .collect();
        assert_eq!(keys, vec!["unrelated".to_string()]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[ignore = "reads the live OpenCode database"]
    fn live_database_reads() {
        let stuck = stuck_sessions(30 * 60, 0);
        println!("stuck: {stuck:?}");
        println!("latest: {:?}", latest_session());
        println!(
            "model: {}",
            latest_session()
                .map(|s| model_for(&s.id))
                .unwrap_or_default()
        );
        let sids = vec![latest_session().map(|s| s.id).unwrap_or_default()];
        println!("archived: {:?}", archived_chats(&sids));
        println!("stale: {:?}", stale_chats(&sids, paths::unix_now()));
        println!("directory: {}", session_directory(&sids[0]));
    }

    #[test]
    fn token_stats_sum_sessions_and_today_messages() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE session_v2 (id TEXT, tokens_input INTEGER, tokens_output INTEGER, \
             tokens_reasoning INTEGER, tokens_cache_read INTEGER, tokens_cache_write INTEGER);
             INSERT INTO session_v2 VALUES ('a', 100, 50, 10, 999999, 0), ('b', 200, 25, 0, 5, 7);
             CREATE TABLE session_message (id TEXT, session_id TEXT, time_created INTEGER, data TEXT);
             INSERT INTO session_message VALUES
               ('m1','a', 1700000000000, '{\"tokens\":{\"input\":10,\"output\":5,\"reasoning\":2,\"cache\":{\"read\":777}}}'),
               ('m2','a', 1800000000000, '{\"tokens\":{\"input\":100,\"output\":50,\"reasoning\":0}}'),
               ('m3','b', 1800000000000, '{\"content\":[]}');",
        )
        .unwrap();
        let stats = stats_conn(&conn, 1_750_000_000);
        // Cache counts are excluded from tokens() everywhere.
        assert_eq!(stats.total.tokens(), 385);
        assert_eq!(stats.today.tokens(), 150);
        assert_eq!(stats.total.input, 300);
        assert_eq!(stats.total.output, 75);
        assert_eq!(stats.total.cache(), 1_000_011);
        assert_eq!(stats.today.input, 100);
        assert_eq!(stats.today.output, 50);
        assert_eq!(stats.today.cache(), 0);
        assert_eq!(message_breakdown("not json").tokens(), 0);
        assert_eq!(message_breakdown("{\"tokens\":{\"input\":7}}").tokens(), 7);
    }
}
