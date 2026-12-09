//! Spacing for new shared WARP addresses (`pacing.db`).
//!
//! Shared exits are one pool for every opencode-keepr user. A PC that already used many
//! working addresses today waits a little between new ones, so the heaviest use
//! is spread over the day and addresses stay free for everyone else.

use std::time::Duration;

use rusqlite::Connection;

use crate::core::log;
use crate::core::paths::Paths;

const RESET_OFFSET: i64 = 3900; // OpenCode's daily reset: a bit after 01:00 UTC
const KEEP_SECONDS: i64 = 3 * 86400;

/// Each step: (working addresses since the daily reset, seconds to leave after
/// the last one). 9 in 10 PCs get fewer than 20 working addresses a day.
const STEPS: [(i64, i64); 3] = [(20, 5 * 60), (30, 15 * 60), (50, 40 * 60)];

pub fn shared_mode(mode: &str) -> bool {
    matches!(mode, "warp" | "clean" | "tor")
}

fn last_reset(now: i64) -> i64 {
    let reset = now / 86400 * 86400 + RESET_OFFSET;
    if now >= reset { reset } else { reset - 86400 }
}

fn with_db<T>(f: impl FnOnce(&Connection) -> rusqlite::Result<T>) -> Option<T> {
    with_db_at(&Paths::pacing_db(), f)
}

fn with_db_at<T>(
    path: &std::path::Path,
    f: impl FnOnce(&Connection) -> rusqlite::Result<T>,
) -> Option<T> {
    let result = (|| {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).ok();
        }
        let conn = Connection::open(path)?;
        conn.busy_timeout(Duration::from_secs(3))?;
        conn.execute(
            "CREATE TABLE IF NOT EXISTS working (at INTEGER PRIMARY KEY)",
            [],
        )?;
        f(&conn)
    })();
    match result {
        Ok(value) => Some(value),
        Err(err) => {
            log::append(
                &Paths::root().join("logs").join("pacing.log"),
                format!("could not read or update the address pacing: {err}"),
            );
            None
        }
    }
}

/// 0 when a new address can be taken now, else when (Unix time). Own
/// connections are never paced.
pub fn next_address_at(mode: &str, now: i64) -> i64 {
    next_address_at_in(&Paths::pacing_db(), mode, now)
}

fn next_address_at_in(path: &std::path::Path, mode: &str, now: i64) -> i64 {
    if !shared_mode(mode) {
        return 0;
    }
    let Some((count, last)) = with_db_at(path, |conn| {
        conn.query_row(
            "SELECT COUNT(*), MAX(at) FROM working WHERE at >= ?1",
            [last_reset(now)],
            |row| Ok((row.get::<_, i64>(0)?, row.get::<_, Option<i64>>(1)?)),
        )
    }) else {
        return 0;
    };
    let gap = STEPS
        .iter()
        .filter(|(after, _)| count >= *after)
        .map(|(_, seconds)| *seconds)
        .max()
        .unwrap_or(0);
    match last {
        Some(last) if gap > 0 && now < last + gap => last + gap,
        _ => 0,
    }
}

/// A new shared address really worked (the guard checked it).
pub fn note_working(at: i64) {
    let _ = with_db(|conn| {
        conn.execute("INSERT OR IGNORE INTO working VALUES (?1)", [at])?;
        conn.execute("DELETE FROM working WHERE at < ?1", [at - KEEP_SECONDS])?;
        Ok(())
    });
}

/// The address counted by `note_working` hit the limit right away after all.
pub fn forget_working(at: i64) {
    let _ = with_db(|conn| {
        conn.execute("DELETE FROM working WHERE at = ?1", [at])
            .map(|_| ())
    });
}

pub fn busy_message() -> &'static str {
    "The shared addresses are very busy right now. Try again in a few minutes; \
     opencode-keepr continues your waiting chats by itself."
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    fn db_with(name: &str, rows: &[i64]) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "opencode-keepr-pacing-test-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("pacing.db");
        let conn = Connection::open(&path).unwrap();
        conn.execute(
            "CREATE TABLE IF NOT EXISTS working (at INTEGER PRIMARY KEY)",
            [],
        )
        .unwrap();
        for at in rows {
            conn.execute("INSERT OR IGNORE INTO working VALUES (?1)", [at])
                .unwrap();
        }
        drop(conn);
        path
    }

    #[test]
    fn own_connections_are_never_paced() {
        assert_eq!(next_address_at("custom", 1_700_000_000), 0);
        assert_eq!(next_address_at("vpn", 1_700_000_000), 0);
    }

    #[test]
    fn reset_is_after_one_utc() {
        let day = 1_700_006_400;
        assert_eq!(last_reset(day + 1200), day - 86400 + RESET_OFFSET);
        assert_eq!(last_reset(day + 4000), day + RESET_OFFSET);
    }

    #[test]
    fn waits_after_twenty_working_addresses() {
        let now = 1_700_000_000i64;
        let path = db_with("twenty", &(0..20).map(|i| now - 60 - i).collect::<Vec<_>>());
        assert_eq!(next_address_at_in(&path, "warp", now), now - 60 + 5 * 60);
        assert_eq!(next_address_at_in(&path, "custom", now), 0);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn no_wait_below_twenty_or_after_the_gap() {
        let now = 1_700_000_000i64;
        let path = db_with(
            "nineteen",
            &(0..19).map(|i| now - 60 - i).collect::<Vec<_>>(),
        );
        assert_eq!(next_address_at_in(&path, "warp", now), 0);
        assert_eq!(next_address_at_in(&path, "warp", now - 60 + 5 * 60), 0);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn heavy_use_uses_the_longest_gap() {
        let now = 1_700_000_000i64;
        let path = db_with("fifty", &(0..50).map(|i| now - 60 - i).collect::<Vec<_>>());
        assert_eq!(next_address_at_in(&path, "warp", now), now - 60 + 40 * 60);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }
}
