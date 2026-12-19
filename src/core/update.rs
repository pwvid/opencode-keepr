//! Self-update from GitHub releases: check for a newer release, download the
//! binary, verify its SHA-256 against the published `SHA256SUMS.txt`, then
//! swap it in with a short PowerShell helper (the running exe cannot replace
//! itself). The helper waits for this process to exit, stops the sign-in
//! tasks and workers, copies the new binary over the installed one (keeping
//! a `.bak` for rollback), starts the tasks again, and relaunches the app
//! so the user lands back in the new version instead of a closed window.

use std::cmp::Ordering;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::Value;
use sha2::{Digest, Sha256};

use super::paths::{self, Paths};

const REPO: &str = "pwvid/opencode-keepr";
const EXE_NAME: &str = "opencode-keepr.exe";
const SUMS_NAME: &str = "SHA256SUMS.txt";

#[derive(Clone, Debug)]
pub struct UpdateInfo {
    pub version: String,
    pub exe_url: String,
    pub sums_url: String,
}

pub fn update_dir() -> PathBuf {
    Paths::root().join("update")
}

fn lock_path() -> PathBuf {
    update_dir().join("update.lock")
}

/// Record that an update swap is in progress, so launches and installs can
/// refuse to run while files are being replaced.
pub fn mark_updating() -> std::io::Result<()> {
    std::fs::create_dir_all(update_dir())?;
    std::fs::write(lock_path(), paths::unix_now().to_string())
}

pub fn clear_updating() {
    let _ = std::fs::remove_file(lock_path());
}

/// True while a fresh update lock exists (stale locks older than ten
/// minutes are ignored; the swap itself takes seconds).
pub fn is_updating() -> bool {
    paths::modified(&lock_path()) + 600 > paths::unix_now()
}

pub fn clear_stale_lock() {
    let lock = lock_path();
    if lock.is_file() && paths::modified(&lock) + 600 <= paths::unix_now() {
        let _ = std::fs::remove_file(lock);
    }
}

fn version_parts(version: &str) -> Vec<u64> {
    let version = version
        .strip_prefix("opencode-keepr-")
        .unwrap_or(version)
        .trim_start_matches('v');
    // A build suffix (`2.0.2-b1`) counts beyond its base release: append the
    // suffix's trailing number as one extra component, so `2.0.2-b1` > `2.0.2`
    // but stays below `2.0.3`. A suffix without digits adds 0 (equal to base).
    let (main, suffix) = match version.split_once('-') {
        Some((main, suffix)) => (main, Some(suffix)),
        None => (version, None),
    };
    let mut parts: Vec<u64> = main
        .split('.')
        .map(|part| {
            let digits: String = part.chars().take_while(|c| c.is_ascii_digit()).collect();
            digits.parse().unwrap_or(0)
        })
        .collect();
    if let Some(suffix) = suffix {
        let trailing: String = suffix
            .chars()
            .rev()
            .take_while(|c| c.is_ascii_digit())
            .collect::<String>()
            .chars()
            .rev()
            .collect();
        parts.push(trailing.parse().unwrap_or(0));
    }
    parts
}

pub fn compare_versions(a: &str, b: &str) -> Ordering {
    let pa = version_parts(a);
    let pb = version_parts(b);
    for i in 0..pa.len().max(pb.len()) {
        let ord = pa
            .get(i)
            .copied()
            .unwrap_or(0)
            .cmp(&pb.get(i).copied().unwrap_or(0));
        if ord != Ordering::Equal {
            return ord;
        }
    }
    Ordering::Equal
}

pub fn is_newer(candidate: &str, current: &str) -> bool {
    compare_versions(candidate, current) == Ordering::Greater
}

/// Ask GitHub for the latest release. `Ok(None)` means already up to date.
///
/// The default path follows the `releases/latest` redirect and reads the
/// tag from the final URL: unlike the REST API it is not subject to the
/// unauthenticated rate limit (which the startup check could exhaust).
/// `OPENCODE_KEEPR_UPDATE_URL` still points at a JSON API response, for
/// tests and mirrors.
pub fn check_latest() -> Result<Option<UpdateInfo>, String> {
    if let Ok(custom) = std::env::var("OPENCODE_KEEPR_UPDATE_URL")
        && !custom.trim().is_empty()
    {
        let json = curl_get(&custom)?;
        return parse_release(&json, env!("CARGO_PKG_VERSION"));
    }
    let tag = latest_tag_via_redirect()?;
    Ok(info_from_tag(&tag, env!("CARGO_PKG_VERSION")))
}

fn info_from_tag(tag: &str, current: &str) -> Option<UpdateInfo> {
    let version = tag
        .strip_prefix("opencode-keepr-")
        .unwrap_or(tag)
        .trim_start_matches('v')
        .to_string();
    if tag.is_empty() || !is_newer(&version, current) {
        return None;
    }
    Some(UpdateInfo {
        version,
        exe_url: format!("https://github.com/{REPO}/releases/download/{tag}/{EXE_NAME}"),
        sums_url: format!("https://github.com/{REPO}/releases/download/{tag}/{SUMS_NAME}"),
    })
}

fn latest_tag_via_redirect() -> Result<String, String> {
    let url = format!("https://github.com/{REPO}/releases/latest");
    let mut cmd = Command::new("curl.exe");
    cmd.args([
        "-sS",
        "-L",
        "--max-time",
        "30",
        "-o",
        "NUL",
        "-w",
        "%{url_effective}",
        &url,
    ])
    .stdin(Stdio::null())
    .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let output = cmd
        .output()
        .map_err(|err| format!("could not run curl.exe: {err}"))?;
    if !output.status.success() {
        let detail = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(if detail.is_empty() {
            format!("GitHub request failed ({})", output.status)
        } else {
            format!("GitHub request failed: {detail}")
        });
    }
    let effective = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let tag = effective.rsplit('/').next().unwrap_or("").to_string();
    if tag.is_empty() {
        Err("could not determine the latest release from GitHub".into())
    } else {
        Ok(tag)
    }
}

pub fn parse_release(json: &str, current: &str) -> Result<Option<UpdateInfo>, String> {
    let value: Value =
        serde_json::from_str(json).map_err(|err| format!("bad release data: {err}"))?;
    let tag = value
        .get("tag_name")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let version = tag
        .strip_prefix("opencode-keepr-")
        .unwrap_or(&tag)
        .trim_start_matches('v')
        .to_string();
    if tag.is_empty() || !is_newer(&version, current) {
        return Ok(None);
    }
    let assets = value
        .get("assets")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let find_url = |name: &str| {
        assets
            .iter()
            .find(|asset| asset.get("name").and_then(Value::as_str) == Some(name))
            .and_then(|asset| asset.get("browser_download_url"))
            .and_then(Value::as_str)
            .map(str::to_string)
    };
    match (find_url(EXE_NAME), find_url(SUMS_NAME)) {
        (Some(exe_url), Some(sums_url)) => Ok(Some(UpdateInfo {
            version,
            exe_url,
            sums_url,
        })),
        _ => Err("the latest release is missing its binary or checksums".into()),
    }
}

/// Download the release binary and verify it against the published
/// SHA-256 before returning its path. The update lock is held from the
/// start of the download until the swap completes (see `apply_update`).
pub fn download_and_verify(info: &UpdateInfo) -> Result<PathBuf, String> {
    mark_updating().map_err(|err| format!("could not mark the update: {err}"))?;
    match download_and_verify_inner(info) {
        Ok(path) => Ok(path),
        Err(err) => {
            clear_updating();
            Err(err)
        }
    }
}

fn download_and_verify_inner(info: &UpdateInfo) -> Result<PathBuf, String> {
    let dir = update_dir();
    std::fs::create_dir_all(&dir)
        .map_err(|err| format!("could not create {}: {err}", dir.display()))?;
    let exe = dir.join(EXE_NAME);
    let sums = dir.join(SUMS_NAME);
    download_file(&info.exe_url, &exe, 600)?;
    download_file(&info.sums_url, &sums, 60)?;
    let expected = expected_hash(&sums)?;
    let actual = sha256_of_file(&exe)?;
    if actual != expected {
        let _ = std::fs::remove_file(&exe);
        return Err(format!(
            "downloaded file failed its SHA-256 check (expected {expected}, got {actual})"
        ));
    }
    Ok(exe)
}

pub fn expected_hash(sums_path: &Path) -> Result<String, String> {
    let text = std::fs::read_to_string(sums_path)
        .map_err(|err| format!("could not read checksums: {err}"))?;
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        let (Some(hash), Some(name)) = (parts.next(), parts.next()) else {
            continue;
        };
        if name.trim_start_matches('*') == EXE_NAME {
            return Ok(hash.trim().to_ascii_lowercase());
        }
    }
    Err("SHA256SUMS.txt has no entry for opencode-keepr.exe".into())
}

pub fn sha256_of_file(path: &Path) -> Result<String, String> {
    let bytes =
        std::fs::read(path).map_err(|err| format!("could not read {}: {err}", path.display()))?;
    let digest = Sha256::digest(&bytes);
    Ok(digest.iter().map(|b| format!("{b:02x}")).collect())
}

const APPLY_SCRIPT: &str = r#"param([int]$GuiPid, [string]$Source, [string]$Dest, [string]$Backup, [string]$LockPath)
$ErrorActionPreference = 'Continue'
if ($GuiPid -gt 0) {
 try { Wait-Process -Id $GuiPid -Timeout 60 -ErrorAction SilentlyContinue } catch {}
}
foreach ($tn in @('opencode-keepr-Keeper', 'opencode-keepr-Guard')) {
 Stop-ScheduledTask -TaskName $tn -ErrorAction SilentlyContinue
}
Start-Sleep -Milliseconds 800
Get-CimInstance Win32_Process -Filter "Name = 'opencode-keepr.exe'" -ErrorAction SilentlyContinue |
 Where-Object { $_.ExecutablePath -and ([System.IO.Path]::GetFullPath($_.ExecutablePath) -ieq [System.IO.Path]::GetFullPath($Dest)) } |
 ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }
Start-Sleep -Milliseconds 500
$ok = $false
try {
 if (Test-Path $Dest) { Copy-Item -Path $Dest -Destination $Backup -Force }
 Copy-Item -Path $Source -Destination $Dest -Force
 $ok = $true
} catch { Write-Host "copy failed: $_" }
if (-not $ok -and (Test-Path $Backup)) {
 try { Copy-Item -Path $Backup -Destination $Dest -Force } catch {}
}
if ($ok) {
 foreach ($tn in @('opencode-keepr-Keeper', 'opencode-keepr-Guard')) {
  if (Get-ScheduledTask -TaskName $tn -ErrorAction SilentlyContinue) {
   Start-ScheduledTask -TaskName $tn -ErrorAction SilentlyContinue
  }
 }
}
Remove-Item -Path $LockPath -Force -ErrorAction SilentlyContinue
if ($ok) {
 try { Start-Process -FilePath $Dest -ErrorAction Stop } catch { Write-Host "relaunch failed: $_" }
 exit 0
} else { exit 1 }
"#;

/// Stage the swap: write the helper script and launch it detached. This
/// process is expected to exit right after; the script waits for it,
/// stops the tasks/workers, swaps the binary (with rollback), restarts
/// the tasks, clears the update lock and relaunches the app.
pub fn apply_update(downloaded: &Path, dest: &Path) -> Result<(), String> {
    let dir = update_dir();
    std::fs::create_dir_all(&dir)
        .map_err(|err| format!("could not create {}: {err}", dir.display()))?;
    let backup = dest.with_extension("exe.bak");
    let script_path = dir.join("apply-update.ps1");
    let script = APPLY_SCRIPT;
    std::fs::write(&script_path, script)
        .map_err(|err| format!("could not write the update script: {err}"))?;
    mark_updating().map_err(|err| format!("could not mark the update: {err}"))?;
    let mut cmd = Command::new("powershell.exe");
    cmd.args([
        "-NoProfile",
        "-ExecutionPolicy",
        "Bypass",
        "-File",
        &script_path.display().to_string(),
        "-GuiPid",
        &std::process::id().to_string(),
        "-Source",
        &downloaded.display().to_string(),
        "-Dest",
        &dest.display().to_string(),
        "-Backup",
        &backup.display().to_string(),
        "-LockPath",
        &lock_path().display().to_string(),
    ])
    .stdin(Stdio::null())
    .stdout(Stdio::null())
    .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    cmd.spawn()
        .map_err(|err| format!("could not start the update helper: {err}"))?;
    Ok(())
}

fn curl_get(url: &str) -> Result<String, String> {
    let output = Command::new("curl.exe")
        .args([
            "-sS",
            "--fail",
            "--max-time",
            "60",
            "-H",
            "Accept: application/vnd.github+json",
            "-H",
            &format!("User-Agent: opencode-keepr/{}", env!("CARGO_PKG_VERSION")),
            url,
        ])
        .stdin(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .map_err(|err| format!("could not run curl.exe: {err}"))?;
    if !output.status.success() {
        let detail = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(if detail.is_empty() {
            format!("GitHub request failed ({})", output.status)
        } else {
            format!("GitHub request failed: {detail}")
        });
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn download_file(url: &str, dest: &Path, max_secs: u64) -> Result<(), String> {
    let mut cmd = Command::new("curl.exe");
    cmd.args([
        "-sS",
        "-L",
        "--fail",
        "--retry",
        "2",
        "--connect-timeout",
        "15",
        "--max-time",
        &max_secs.to_string(),
        "-o",
        &dest.display().to_string(),
        url,
    ])
    .stdin(Stdio::null())
    .stdout(Stdio::null())
    .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let output = cmd
        .output()
        .map_err(|err| format!("could not run curl.exe: {err}"))?;
    if !output.status.success() || !dest.is_file() {
        let detail = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(if detail.is_empty() {
            format!("download failed ({})", output.status)
        } else {
            format!("download failed: {detail}")
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_versions() {
        assert_eq!(compare_versions("1.2.0", "1.1.0"), Ordering::Greater);
        assert_eq!(compare_versions("1.1.0", "1.1.0"), Ordering::Equal);
        assert_eq!(compare_versions("v1.0.9", "1.1.0"), Ordering::Less);
        assert!(is_newer("opencode-keepr-v1.2.0", "1.1.0"));
        assert!(!is_newer("1.1", "1.1.0"));
        // Build suffixes sit above their base release, below the next patch.
        assert!(is_newer("2.0.2-b1", "2.0.2"));
        assert!(is_newer("opencode-keepr-v2.0.2-b2", "2.0.2-b1"));
        assert!(is_newer("2.0.3", "2.0.2-b1"));
        assert!(!is_newer("2.0.2-b1", "2.0.2-b1"));
        assert!(!is_newer("2.0.2-b1", "2.0.3"));
    }

    #[test]
    fn parses_release_assets() {
        let json = r#"{
            "tag_name": "opencode-keepr-v1.2.0",
            "assets": [
                {"name": "opencode-keepr.exe", "browser_download_url": "https://example.test/opencode-keepr.exe"},
                {"name": "SHA256SUMS.txt", "browser_download_url": "https://example.test/SHA256SUMS.txt"}
            ]
        }"#;
        let info = parse_release(json, "1.1.0").unwrap().unwrap();
        assert_eq!(info.version, "1.2.0");
        assert!(parse_release(json, "1.2.0").unwrap().is_none());
        let missing = r#"{"tag_name": "opencode-keepr-v1.2.0", "assets": []}"#;
        assert!(parse_release(missing, "1.1.0").is_err());
    }

    #[test]
    fn info_from_tag_builds_download_urls() {
        let info = info_from_tag("opencode-keepr-v1.4.0", "1.3.2").unwrap();
        assert_eq!(info.version, "1.4.0");
        assert_eq!(
            info.exe_url,
            "https://github.com/pwvid/opencode-keepr/releases/download/opencode-keepr-v1.4.0/opencode-keepr.exe"
        );
        assert!(info_from_tag("opencode-keepr-v1.3.2", "1.3.2").is_none());
        assert!(info_from_tag("", "1.3.2").is_none());
        // A build-suffix release is offered to installs of its base release.
        let build = info_from_tag("opencode-keepr-v2.0.2-b1", "2.0.2").unwrap();
        assert_eq!(build.version, "2.0.2-b1");
    }

    #[test]
    fn reads_expected_hash_and_hashes_files() {
        let dir =
            std::env::temp_dir().join(format!("opencode-keepr-update-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let sums = dir.join("SHA256SUMS.txt");
        std::fs::write(&sums, "ABCDEF  other.txt\n0123abcd  opencode-keepr.exe\n").unwrap();
        assert_eq!(expected_hash(&sums).unwrap(), "0123abcd");
        let payload = dir.join("payload.bin");
        std::fs::write(&payload, b"abc").unwrap();
        assert_eq!(
            sha256_of_file(&payload).unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
