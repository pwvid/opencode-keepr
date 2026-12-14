//! Auto-resume: after a new WARP address, tell the chats that hit the free
//! limit to carry on.
//!
//! `opencode run --session <id> continue` talks to the same OpenCode background
//! service Desktop uses, so every stuck tab continues and the window updates by
//! itself. The process is detached, gets opencode-keepr's proxy in its environment, and
//! its output goes to `guard/continue/<session>.log` for diagnostics.

use std::collections::HashMap;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde_json::{Map, Value};

use crate::core::log;
use crate::core::opencode;
use crate::core::opencode_db;
use crate::core::paths::{self, Paths};
use crate::core::settings::{self, Settings};

const VERIFY_SECONDS: u64 = 45;
const RESULT_KEEP_SECONDS: f64 = 30.0 * 60.0;
const FAILED_MAX_AGE: f64 = 15.0 * 60.0;

/// sessionID -> since_ms of the newest `continue` launched for it. An older
/// verification thread must not report a failure after a newer `continue`
/// replaced it.
fn latest_jobs() -> &'static Mutex<HashMap<String, i64>> {
    static JOBS: OnceLock<Mutex<HashMap<String, i64>>> = OnceLock::new();
    JOBS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn mark_latest(sid: &str, since_ms: i64) {
    if let Ok(mut jobs) = latest_jobs().lock() {
        jobs.insert(sid.to_string(), since_ms);
    }
}

fn replaced_by_newer(sid: &str, since_ms: i64) -> bool {
    latest_jobs()
        .lock()
        .map(|jobs| jobs.get(sid).is_some_and(|latest| *latest > since_ms))
        .unwrap_or(false)
}

fn results_path() -> PathBuf {
    Paths::guard_dir().join("resume_result.json")
}

fn load_results_at(path: &Path) -> Map<String, Value> {
    std::fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .and_then(|value| match value {
            Value::Object(map) => Some(map),
            _ => None,
        })
        .unwrap_or_default()
}

fn save_result_at(path: &Path, sid: &str, ok: Option<bool>, reason: &str, now: f64) {
    let mut map = load_results_at(path);
    map.retain(|_, value| {
        value
            .get("at")
            .and_then(Value::as_f64)
            .map(|at| now - at < RESULT_KEEP_SECONDS)
            .unwrap_or(false)
    });
    map.insert(
        sid.to_string(),
        serde_json::json!({"at": now, "ok": ok, "reason": reason}),
    );
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(text) = serde_json::to_vec(&Value::Object(map)) {
        let tmp = path.with_extension("json.tmp");
        if std::fs::write(&tmp, text).is_ok() {
            let _ = std::fs::remove_file(path);
            let _ = std::fs::rename(tmp, path);
        }
    }
}

/// Persist the outcome for one chat, pruning entries older than 30 minutes.
pub fn save_result(sid: &str, ok: Option<bool>, reason: &str) {
    save_result_at(&results_path(), sid, ok, reason, paths::unix_now() as f64);
}

fn failed_from(
    results: &Map<String, Value>,
    now: f64,
    max_age: f64,
    arrived: impl Fn(&str, i64) -> Option<bool>,
) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for (sid, value) in results {
        if value.get("ok").and_then(Value::as_bool) != Some(false) {
            continue;
        }
        let at = value.get("at").and_then(Value::as_f64).unwrap_or(0.0);
        if now - at > max_age {
            continue;
        }
        if arrived(sid, (at * 1000.0) as i64) == Some(true) {
            continue;
        }
        out.push((
            sid.clone(),
            value
                .get("reason")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
        ));
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

/// Chats whose last `continue` did not arrive and that nobody has written to
/// since. Returns `(sessionID, reason)` pairs for the UI's "Send again" card.
pub fn failed_resumes(max_age: f64) -> Vec<(String, String)> {
    failed_from(
        &load_results_at(&results_path()),
        paths::unix_now() as f64,
        max_age,
        opencode_db::continue_arrived,
    )
}

/// The app's "Send again" button: retry `continue` for chats that didn't take it.
pub fn resend_failed() -> (usize, String) {
    let failed = failed_resumes(FAILED_MAX_AGE);
    if failed.is_empty() {
        return (0, "nothing to resend".into());
    }
    let sids: Vec<String> = failed.into_iter().map(|(sid, _)| sid).collect();
    for sid in &sids {
        save_result(sid, None, "");
    }
    let (sent, notes) = resume_sessions(&sids, false);
    (sent, notes.join("; "))
}

pub fn is_enabled() -> bool {
    is_enabled_at(&Paths::lane_dir().join("auto_resume.flag"))
}

fn is_enabled_at(path: &Path) -> bool {
    if !path.is_file() {
        return true;
    }
    std::fs::read_to_string(path)
        .map(|text| text.trim() != "0")
        .unwrap_or(true)
}

/// The visible switch on the Protection page. Same `1`/`0` file the guard and
/// the UI read.
pub fn set_enabled(on: bool) -> std::io::Result<()> {
    let path = Paths::lane_dir().join("auto_resume.flag");
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, if on { "1" } else { "0" })
}

fn run_env() -> Vec<(String, String)> {
    let proxy = format!("http://127.0.0.1:{}", paths::service_proxy_port());
    let mut env = Vec::new();
    for key in ["HTTPS_PROXY", "HTTP_PROXY", "https_proxy", "http_proxy"] {
        env.push((key.to_string(), proxy.clone()));
    }
    for key in ["NO_PROXY", "no_proxy"] {
        env.push((key.to_string(), "127.0.0.1,localhost,::1".to_string()));
    }
    env
}

fn safe_name(session_id: &str) -> String {
    session_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_')
        .take(40)
        .collect()
}

fn log_path(session_id: &str) -> PathBuf {
    Paths::continue_dir().join(format!("{}.log", safe_name(session_id)))
}

struct Job {
    sid: String,
    child: std::process::Child,
    since_ms: i64,
    log_path: PathBuf,
    retried: bool,
}

/// Validate a fallback model string of the form `provider/model`.
pub fn parse_fallback_model(value: &str) -> Option<String> {
    let value = value.trim();
    let (provider, model) = value.split_once('/')?;
    if provider.is_empty() || model.is_empty() || value.chars().any(char::is_whitespace) {
        return None;
    }
    Some(value.to_string())
}

/// The configured fallback model, if any. `OPENCODE_KEEPR_FALLBACK_MODEL`
/// wins over the saved setting; an empty or invalid value means off.
pub fn fallback_model() -> Option<String> {
    match std::env::var("OPENCODE_KEEPR_FALLBACK_MODEL") {
        Ok(value) => parse_fallback_model(&value),
        Err(_) => parse_fallback_model(&Settings::load().text(settings::keys::FALLBACK_MODEL)),
    }
}

/// True when CLI output says a provider quota is exhausted (as opposed to
/// the IP-based free limit), so retrying the same model cannot help.
pub fn is_quota_error(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    [
        "quota",
        "rate limit",
        "rate_limit",
        "ratelimit",
        "insufficient",
        "too many requests",
        "usage limit",
        "limit exceeded",
        "exceeded your current quota",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
        || lower.split_whitespace().any(|word| word == "429")
}

/// Send `continue` to each listed chat. Returns how many launches started and
/// any error notes. Verification happens on a background thread.
pub fn resume_sessions(session_ids: &[String], retried: bool) -> (usize, Vec<String>) {
    resume_sessions_model(session_ids, retried, None)
}

fn resume_sessions_model(
    session_ids: &[String],
    retried: bool,
    model: Option<&str>,
) -> (usize, Vec<String>) {
    let mut targets: Vec<&String> = Vec::new();
    for sid in session_ids {
        if !sid.is_empty() && !targets.contains(&sid) {
            targets.push(sid);
        }
    }

    let Some(cli) = opencode::find_cli() else {
        for sid in &targets {
            save_result(sid, Some(false), "OpenCode CLI not found");
        }
        return (0, vec!["OpenCode CLI not found".into()]);
    };
    if is_desktop(&cli) {
        for sid in &targets {
            save_result(
                sid,
                Some(false),
                "OpenCode Desktop was selected instead of the CLI",
            );
        }
        return (
            0,
            vec!["OpenCode Desktop was selected instead of the CLI".into()],
        );
    }

    let _ = std::fs::create_dir_all(Paths::continue_dir());
    let ids: Vec<&str> = targets.iter().map(|sid| sid.as_str()).collect();
    stop_stale_continues(&cli, &ids);
    let mut sent = 0usize;
    let mut notes = Vec::new();
    let mut jobs = Vec::new();

    for sid in targets {
        let directory = opencode_db::session_directory(sid);
        let cwd = Path::new(&directory);
        let cwd = if !directory.is_empty() && cwd.is_dir() {
            Some(cwd.to_path_buf())
        } else {
            None
        };
        let path = log_path(sid);
        let out = File::create(&path).ok();

        let mut cmd = Command::new(&cli);
        let mut args: Vec<String> = vec!["run".to_string()];
        if let Some(model) = model {
            args.push("--model".to_string());
            args.push(model.to_string());
        }
        args.push("--session".to_string());
        args.push(sid.to_string());
        args.push("continue".to_string());
        cmd.args(&args).stdin(Stdio::null());
        if let Some(file) = out.as_ref() {
            cmd.stdout(
                file.try_clone()
                    .map(Stdio::from)
                    .unwrap_or_else(|_| Stdio::null()),
            );
            cmd.stderr(
                file.try_clone()
                    .map(Stdio::from)
                    .unwrap_or_else(|_| Stdio::null()),
            );
        } else {
            cmd.stdout(Stdio::null()).stderr(Stdio::null());
        }
        if let Some(dir) = cwd {
            cmd.current_dir(dir);
        }
        for (key, value) in run_env() {
            cmd.env(key, value);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            const DETACHED_PROCESS: u32 = 0x0000_0008;
            cmd.creation_flags(CREATE_NO_WINDOW | DETACHED_PROCESS);
        }

        let since_ms = (paths::unix_now() * 1000) as i64 - 1500;
        match cmd.spawn() {
            Ok(child) => {
                sent += 1;
                mark_latest(sid, since_ms);
                jobs.push(Job {
                    sid: sid.clone(),
                    child,
                    since_ms,
                    log_path: path,
                    retried,
                });
            }
            Err(err) => {
                save_result(sid, Some(false), &err.to_string());
                notes.push(format!("{}…: {err}", &sid[..sid.len().min(12)]));
            }
        }
    }

    if !jobs.is_empty() {
        std::thread::Builder::new()
            .name("opencode-keepr-continue-check".into())
            .spawn(move || verify(jobs))
            .ok();
    }
    (sent, notes)
}

fn is_desktop(cli: &Path) -> bool {
    cli.parent()
        .map(|parent| parent.join("resources").join("app.asar").is_file())
        .unwrap_or(false)
}

/// End earlier `opencode run ... continue` processes: `opencode run` stays
/// alive after the chat goes idle, so without this every chat that ever hit the
/// limit would keep one CLI process for hours.
fn stop_stale_continues(cli: &Path, session_ids: &[&str]) {
    let Some(name) = cli.file_name().and_then(|name| name.to_str()) else {
        return;
    };
    let filter = format!("Name = '{}'", name.replace('\'', "''"));
    let ids = session_ids
        .iter()
        .filter(|sid| !sid.is_empty() && sid.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
        .take(50)
        .map(|sid| format!("'{sid}'"))
        .collect::<Vec<_>>()
        .join(",");
    let script = r#"
$ErrorActionPreference = 'SilentlyContinue'
$ids = @(__IDS__)
Get-CimInstance Win32_Process -Filter "__FILTER__" | ForEach-Object {
  $cmd = [string]$_.CommandLine
  if (-not $cmd) { return }
  if ($cmd -notmatch '(^|\s)run(\s|$)') { return }
  if ($cmd -notmatch '(^|\s)continue\s*$' -and $cmd -notmatch 'the work continues in the chat') { return }
  $old = $false
  try { $old = ((Get-Date) - $_.CreationDate).TotalSeconds -gt 1800 } catch {}
  $match = $false
  foreach ($id in $ids) { if ($id -and $cmd.Contains($id)) { $match = $true; break } }
  if ($old -or $match) { Stop-Process -Id $_.ProcessId -Force }
}
"#
    .replace("__IDS__", &ids)
    .replace("__FILTER__", &filter);

    let mut cmd = Command::new("powershell.exe");
    cmd.args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let Ok(mut child) = cmd.spawn() else {
        return;
    };
    let deadline = Instant::now() + Duration::from_secs(4);
    while Instant::now() < deadline {
        if child
            .try_wait()
            .map(|status| status.is_some())
            .unwrap_or(true)
        {
            return;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    let _ = child.kill();
    let _ = child.wait();
}

fn verify(mut jobs: Vec<Job>) {
    let deadline = Instant::now() + Duration::from_secs(VERIFY_SECONDS);
    while !jobs.is_empty() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_secs(2));
        let mut keep = Vec::new();
        for mut job in jobs {
            if replaced_by_newer(&job.sid, job.since_ms) {
                // A newer `continue` replaced this one; its own check answers.
                continue;
            }
            match opencode_db::continue_arrived(&job.sid, job.since_ms) {
                Some(true) => {
                    save_result(&job.sid, Some(true), "");
                    log::append(
                        &Paths::guard_log(),
                        format!(
                            "[auto-resume] 'continue' arrived in chat {}… ✓",
                            &job.sid[..job.sid.len().min(12)]
                        ),
                    );
                }
                None => {
                    save_result(&job.sid, None, "");
                    log::append(
                        &Paths::guard_log(),
                        format!(
                            "[auto-resume] couldn't check whether 'continue' arrived in chat {}… \
                             (that chat isn't in {})",
                            &job.sid[..job.sid.len().min(12)],
                            Paths::opencode_db()
                                .file_name()
                                .and_then(|name| name.to_str())
                                .unwrap_or("opencode.db")
                        ),
                    );
                }
                Some(false) => {
                    let exited = matches!(job.child.try_wait(), Ok(Some(_)));
                    let age_ms = (paths::unix_now() * 1000) as i64 - job.since_ms;
                    if exited && age_ms > 6000 {
                        std::thread::sleep(Duration::from_secs(2));
                        if opencode_db::continue_arrived(&job.sid, job.since_ms) == Some(true) {
                            save_result(&job.sid, Some(true), "");
                            continue;
                        }
                        let reason = last_lines(&job.log_path)
                            .unwrap_or_else(|| "the OpenCode CLI stopped".into());
                        if !job.retried {
                            log::append(
                                &Paths::guard_log(),
                                format!(
                                    "[auto-resume] 'continue' didn't arrive in chat {}… ({reason}) — trying once more",
                                    &job.sid[..job.sid.len().min(12)]
                                ),
                            );
                            resume_sessions(&[job.sid.clone()], true);
                        } else {
                            save_result(&job.sid, Some(false), &reason);
                            log::append(
                                &Paths::guard_log(),
                                format!(
                                    "[auto-resume] 'continue' did NOT arrive in chat {}…: {reason}",
                                    &job.sid[..job.sid.len().min(12)]
                                ),
                            );
                        }
                    } else {
                        keep.push(job);
                    }
                }
            }
        }
        jobs = keep;
    }
    for job in jobs {
        if replaced_by_newer(&job.sid, job.since_ms) {
            continue;
        }
        if opencode_db::continue_arrived(&job.sid, job.since_ms) == Some(true) {
            save_result(&job.sid, Some(true), "");
            continue;
        }
        let reason = last_lines(&job.log_path)
            .unwrap_or_else(|| format!("OpenCode didn't take it within {VERIFY_SECONDS} s"));
        save_result(&job.sid, Some(false), &reason);
        log::append(
            &Paths::guard_log(),
            format!(
                "[auto-resume] 'continue' did NOT arrive in chat {}…: {reason}",
                &job.sid[..job.sid.len().min(12)]
            ),
        );
    }
}

/// The last meaningful line(s) the `opencode run` process printed, with the
/// colour codes OpenCode's CLI uses removed.
fn last_lines(path: &Path) -> Option<String> {
    let bytes = std::fs::read(path).ok()?;
    let tail = &bytes[bytes.len().saturating_sub(4000)..];
    let text = strip_ansi(&String::from_utf8_lossy(tail));
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    if lines.is_empty() {
        None
    } else {
        Some(
            lines[lines.len().saturating_sub(3)..]
                .join(" | ")
                .chars()
                .take(300)
                .collect(),
        )
    }
}

/// Strip `ESC [ ... letter` sequences (`\x1b\[[0-9;?]*[A-Za-z]`).
fn strip_ansi(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\u{1b}' {
            out.push(c);
            continue;
        }
        if chars.peek() != Some(&'[') {
            continue;
        }
        chars.next();
        while let Some(&n) = chars.peek() {
            if n.is_ascii_digit() || n == ';' || n == '?' {
                chars.next();
            } else {
                break;
            }
        }
        if chars.peek().is_some_and(|n| n.is_ascii_alphabetic()) {
            chars.next();
        }
    }
    out
}

/// Resume each listed chat (or the most recent one when the list is empty).
pub fn resume_after_rotation(session_ids: &[String]) -> (usize, String) {
    resume_after_rotation_with_model(session_ids, None)
}

/// Like `resume_after_rotation`, optionally on a fallback model
/// (`provider/model`) instead of the session's own model.
pub fn resume_after_rotation_with_model(
    session_ids: &[String],
    model: Option<&str>,
) -> (usize, String) {
    let cleared = opencode_db::clear_free_limit();
    let mut details = Vec::new();
    if cleared > 0 {
        details.push(format!(
            "cleared {cleared} rate limit entries from database"
        ));
    }

    if !session_ids.is_empty() {
        let (sent, notes) = resume_sessions_model(session_ids, false, model);
        details.push(format!(
            "started 'continue' for {sent} of {} chat(s), awaiting confirmation",
            session_ids.len()
        ));
        details.extend(notes);
        return (sent, details.join(" · "));
    }

    let Some(cli) = opencode::find_cli() else {
        return (0, "OpenCode CLI not found".into());
    };
    if is_desktop(&cli) {
        return (0, "OpenCode Desktop was selected instead of the CLI".into());
    }

    if let Some(session) = opencode_db::latest_session() {
        stop_stale_continues(&cli, &[&session.id]);
        let mut cmd = Command::new(&cli);
        let mut args: Vec<String> = vec!["run".to_string()];
        if let Some(model) = model {
            args.push("--model".to_string());
            args.push(model.to_string());
        }
        args.push("--session".to_string());
        args.push(session.id.clone());
        args.push("continue".to_string());
        cmd.args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if !session.directory.is_empty() && Path::new(&session.directory).is_dir() {
            cmd.current_dir(&session.directory);
        }
        for (key, value) in run_env() {
            cmd.env(key, value);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000 | 0x0000_0008);
        }
        match cmd.spawn() {
            Ok(_) => {
                details.push(format!(
                    "dispatched CLI resume to session {}… ({})",
                    &session.id[..session.id.len().min(8)],
                    if session.title.is_empty() {
                        "active"
                    } else {
                        &session.title
                    }
                ));
                return (1, details.join(" · "));
            }
            Err(err) => details.push(format!("CLI resume attempt failed: {err}")),
        }
    } else {
        let mut cmd = Command::new(&cli);
        let mut args: Vec<String> = vec!["run".to_string()];
        if let Some(model) = model {
            args.push("--model".to_string());
            args.push(model.to_string());
        }
        args.push("--continue".to_string());
        args.push("continue".to_string());
        cmd.args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        for (key, value) in run_env() {
            cmd.env(key, value);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000 | 0x0000_0008);
        }
        if cmd.spawn().is_ok() {
            details.push("dispatched generic CLI continue".into());
            return (1, details.join(" · "));
        }
    }
    (0, details.join(" · "))
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use serde_json::json;

    use super::*;

    fn temp_results(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "opencode-keepr-resume-test-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("resume_result.json")
    }

    #[test]
    fn strips_colour_codes() {
        assert_eq!(strip_ansi("\u{1b}[31mred\u{1b}[0m plain"), "red plain");
        assert_eq!(strip_ansi("\u{1b}[?25hhello"), "hello");
    }

    #[test]
    fn resume_results_track_only_failures() {
        let path = temp_results("track");
        save_result_at(&path, "done", Some(true), "", 1_000.0);
        save_result_at(&path, "unknown", None, "", 1_000.0);
        save_result_at(&path, "failed", Some(false), "CLI stopped", 1_000.0);

        let results = load_results_at(&path);
        assert_eq!(results.len(), 3);
        let failed = failed_from(&results, 1_000.0, 5_000.0, |_, _| None);
        assert_eq!(
            failed,
            vec![("failed".to_string(), "CLI stopped".to_string())]
        );
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn resume_results_prune_older_than_30_minutes() {
        let path = temp_results("prune");
        save_result_at(&path, "old", Some(true), "", 1_000.0);
        save_result_at(&path, "new", Some(false), "", 1_000.0 + 31.0 * 60.0);

        let results = load_results_at(&path);
        assert!(!results.contains_key("old"));
        assert_eq!(results.len(), 1);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn failed_resumes_skip_arrived_stale_and_non_failures() {
        let results = json!({
            "arrived": {"at": 1_000.0, "ok": false, "reason": "but it arrived"},
            "failed": {"at": 1_000.0, "ok": false, "reason": "no answer"},
            "none": {"at": 1_000.0, "ok": null, "reason": ""},
            "old": {"at": 10.0, "ok": false, "reason": "too old"},
            "worked": {"at": 1_000.0, "ok": true, "reason": ""},
        })
        .as_object()
        .unwrap()
        .clone();

        let failed = failed_from(&results, 1_000.0, 900.0, |sid, since| {
            assert_eq!(since, 1_000_000);
            (sid == "arrived").then_some(true)
        });
        assert_eq!(
            failed,
            vec![("failed".to_string(), "no answer".to_string())]
        );
    }

    #[test]
    fn newer_continue_replaces_older_job() {
        let sid = format!("replacement-test-{}", std::process::id());
        mark_latest(&sid, 100);
        assert!(!replaced_by_newer(&sid, 100));
        mark_latest(&sid, 200);
        assert!(replaced_by_newer(&sid, 100));
        assert!(!replaced_by_newer(&sid, 200));
    }

    #[test]
    fn fallback_model_parsing() {
        assert_eq!(
            parse_fallback_model("deepseek/deepseek-chat").as_deref(),
            Some("deepseek/deepseek-chat")
        );
        assert_eq!(
            parse_fallback_model("  openrouter/meta/muse-ember-1.1:free ").as_deref(),
            Some("openrouter/meta/muse-ember-1.1:free")
        );
        assert_eq!(parse_fallback_model(""), None);
        assert_eq!(parse_fallback_model("noslash"), None);
        assert_eq!(parse_fallback_model("/model"), None);
        assert_eq!(parse_fallback_model("provider/"), None);
        assert_eq!(parse_fallback_model("provider/mo del"), None);
    }

    #[test]
    fn quota_errors_are_recognised() {
        assert!(is_quota_error("You exceeded your current quota"));
        assert!(is_quota_error("Rate limit reached"));
        assert!(is_quota_error("HTTP 429 Too Many Requests"));
        assert!(!is_quota_error("provider.free-limit"));
        assert!(!is_quota_error("connection refused"));
    }
}
