//! Optional OpenCode Desktop wordmark and free-limit-card patch.
//!
//! This is the native port of `desktop_brand.py`. It only appends a `<style>`
//! block to the renderer HTML and flips one expression in the renderer chunk
//! that draws the "free limit reached" card. The archive is rewritten by
//! appending the changed files at the end and re-pointing their header entries;
//! every other byte stays identical. A full backup is kept, and the result is
//! verified before it replaces the original.
//!
//! The patch is skipped while OpenCode Desktop is running, when Electron's
//! asar-integrity fuse is enabled, and when the expected markup is missing.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::core::log;
use crate::core::opencode::{DesktopKind, find_desktop_install};
use crate::core::paths as core_paths;
use crate::core::paths::{self, Paths};
use crate::core::settings::{self, Settings};

const MARKER: &str = "opencode-keepr-wordmark";
const BANNER_MARK: &str = "/*opencode-keepr-nobanner*/!1&&";
const BANNER_ANCHOR: &str = "data-component=session-free-limit";
const INDEX_PATH: &[&str] = &["out", "renderer", "index.html"];
const ASSETS_PATH: &[&str] = &["out", "renderer", "assets"];
const FUSE_SENTINEL: &[u8] = b"dL7pKGdnNz796PbbjQWNKmHXBZaB9tsX";
const ASAR_INTEGRITY_FUSE: usize = 4;
const BLOCK_SIZE: usize = 4 * 1024 * 1024;

#[derive(Debug)]
pub enum Sync {
    /// Everything matches the settings, or OpenCode Desktop is not installed.
    Ok,
    /// Nothing was touched (Desktop is open, or the build protects its files).
    Skip(&'static str),
    /// Desktop is installed but this build cannot be patched. Kept for
    /// future layouts; saying so beats a silent "already up to date".
    #[allow(dead_code)]
    Unsupported(&'static str),
    Changed(String),
    Failed(String),
}

#[allow(dead_code)]
const RUNE_UNSUPPORTED: &str = "This OpenCode Desktop (Rune shell, upstream v2.6.2+) has no app.asar to patch; the wordmark is drawn by a GUI plugin instead. The free-limit card switch still applies to the classic Electron desktop only.";

pub fn sync() -> Sync {
    let Some(desktop) = find_desktop_install() else {
        return Sync::Ok;
    };
    // Upstream v2.6.2+ (Rune shell) has no asar to patch: the wordmark is
    // drawn by a GUI plugin in OpenCode's plugins folder instead.
    if desktop.kind == DesktopKind::Rune {
        return sync_rune_wordmark();
    }
    let dir = desktop.dir;
    if desktop_running(&dir) {
        return Sync::Skip(
            "OpenCode Desktop is open; the change will be applied next time it closes.",
        );
    }

    let settings = Settings::load();
    let want_wordmark = settings.boolean(settings::keys::DESKTOP_BRAND);
    let want_banner = settings.boolean(settings::keys::HIDE_LIMIT_BANNER);
    let info = match inspect(&dir.join("resources").join("app.asar")) {
        Ok(info) => info,
        Err(err) => return Sync::Failed(err),
    };
    let wordmark = (want_wordmark != info.wordmark)
        .then_some(want_wordmark)
        .filter(|want| !*want || info.supported);
    let banner = (want_banner != info.banner)
        .then_some(want_banner)
        .filter(|want| !*want || info.banner_ok);
    if wordmark.is_none() && banner.is_none() {
        return Sync::Ok;
    }

    match set_state(&dir, wordmark, banner) {
        Ok(true) => Sync::Changed(format!(
            "OpenCode Desktop updated (wordmark={wordmark:?}, limit card={banner:?}); it will show next time it opens."
        )),
        Ok(false) => Sync::Ok,
        Err(err) => Sync::Failed(err),
    }
}

/// Remove this app's wordmark and free-limit patch, leaving OpenCode's own
/// files in place. Used by the uninstaller and `--desktop-restore`.
pub fn restore() -> Sync {
    let Some(desktop) = find_desktop_install() else {
        return Sync::Ok;
    };
    if desktop.kind == DesktopKind::Rune {
        return restore_rune_wordmark();
    }
    let dir = desktop.dir;
    if desktop_running(&dir) {
        return Sync::Skip(
            "OpenCode Desktop is open; the original look will come back next time it closes.",
        );
    }
    let info = match inspect(&dir.join("resources").join("app.asar")) {
        Ok(info) => info,
        Err(err) => return Sync::Failed(err),
    };
    let wordmark = info.wordmark.then_some(false);
    let banner = info.banner.then_some(false);
    if wordmark.is_none() && banner.is_none() {
        return Sync::Ok;
    }
    match set_state(&dir, wordmark, banner) {
        Ok(true) => Sync::Changed(
            "OpenCode Desktop is back to its original look; it will show next time it opens."
                .into(),
        ),
        Ok(false) => Sync::Ok,
        Err(err) => Sync::Failed(err),
    }
}

const PLUGIN_MARKER: &str = "opencode-keepr-wordmark-plugin";

fn rune_plugin_dir() -> PathBuf {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| core_paths::home().join(".config"));
    base.join("opencode").join("plugins").join("opencode-keepr")
}

fn rune_plugin_files() -> Vec<(String, String)> {
    vec![
        (
            "package.json".into(),
            format!(
                "{{\n  \"name\": \"opencode-keepr\",\n  \"version\": \"{}\",\n  \"keeprMarker\": \"{PLUGIN_MARKER}\"\n}}\n",
                env!("CARGO_PKG_VERSION")
            ),
        ),
        (
            "gui/plugin.toml".into(),
            "id = \"opencode-keepr\"\nname = \"opencode-keepr\"\nversion = \"2\"\ncontract = \"1.21\"\nentry = \"init.js\"\ndescription = \"opencode-keepr wordmark on the OpenCode start screen\"\ncapabilities = []\n".into(),
        ),
        ("gui/init.js".into(), rune_wordmark_js()),
    ]
}

fn rune_wordmark_js() -> String {
    let (base, strong, _) = wordmark_svgs();
    let template = r##"// opencode-keepr wordmark overlay for the Rune shell (no asar to patch).
// Registered on composer.before: on the new-session page a window-wide strip
// painted with the page background covers OpenCode's own wordmark, and our
// wordmark is drawn in the same place. Pattern follows the upstream plugins.
const WORD_SVG = __BASE_SVG__;
const WORD_SVG_STRONG = __STRONG_SVG__;

const plugin = require("@opencode/plugin");
const ui = require("@opencode/ui");

export default plugin.defineWindow((ctx) => {
  const Images = ctx.GetService("Images");
  const words = {};
  const wordImage = (dark) => words[dark] || (words[dark] = Images.FromSvg((dark ? WORD_SVG_STRONG : WORD_SVG).replace(/INK/g, dark ? "#fff" : "#000")));
  ctx.AddSlot({
    id: "wordmark",
    at: "composer.before",
    render: (view, props) => {
      if (!props.draft) return null;
      return ui.col(
        { key: "keepr-wordmark-cover", pin: { left: 0, right: 0, bottom: 30 }, h: 124, pb: 18, fill: "bg-base", align: "center", justify: "end" },
        [ui.image({ key: "keepr-wordmark", image: wordImage(view.dark), w: "78%", maxW: 546, h: 98, fit: "contain", label: "opencode-keepr" })],
      );
    },
  });
});
"##;
    template
        .replace("__BASE_SVG__", &format!("{base:?}"))
        .replace("__STRONG_SVG__", &format!("{strong:?}"))
}

fn is_ours_plugin(dir: &Path) -> bool {
    std::fs::read_to_string(dir.join("package.json"))
        .map(|text| text.contains(PLUGIN_MARKER))
        .unwrap_or(false)
}

fn rune_plugin_files_match(dir: &Path, files: &[(String, String)]) -> bool {
    files.iter().all(|(name, text)| {
        std::fs::read_to_string(dir.join(name))
            .map(|got| got == *text)
            .unwrap_or(false)
    })
}

fn write_plugin_files(dir: &Path, files: &[(String, String)]) -> Result<(), String> {
    for (name, text) in files {
        let path = dir.join(name);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|err| format!("couldn't create the plugin folder: {err}"))?;
        }
        let replacement = path.with_file_name(format!(
            "{}.tmp",
            path.file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("plugin")
        ));
        std::fs::write(&replacement, text)
            .map_err(|err| format!("couldn't write the plugin file: {err}"))?;
        std::fs::rename(&replacement, &path)
            .map_err(|err| format!("couldn't install the plugin file: {err}"))?;
    }
    Ok(())
}

fn sync_rune_wordmark() -> Sync {
    let want = Settings::load().boolean(settings::keys::DESKTOP_BRAND);
    let dir = rune_plugin_dir();
    let files = rune_plugin_files();

    if !want {
        return restore_rune_wordmark();
    }
    if rune_plugin_files_match(&dir, &files) {
        return Sync::Ok;
    }
    if dir.exists()
        && std::fs::read_dir(&dir)
            .map(|mut entries| entries.next().is_some())
            .unwrap_or(false)
        && !is_ours_plugin(&dir)
    {
        return Sync::Failed(
            "another plugin already uses the opencode-keepr folder; nothing was changed".into(),
        );
    }
    match write_plugin_files(&dir, &files) {
        Ok(()) => Sync::Changed(
            "OpenCode Desktop updated (wordmark overlay plugin installed); it will show next time it opens."
                .into(),
        ),
        Err(err) => Sync::Failed(err),
    }
}

fn restore_rune_wordmark() -> Sync {
    let dir = rune_plugin_dir();
    if !dir.exists() {
        return Sync::Ok;
    }
    if !is_ours_plugin(&dir) {
        return Sync::Ok;
    }
    match std::fs::remove_dir_all(&dir) {
        Ok(()) => Sync::Changed(
            "OpenCode Desktop is back to its original look; it will show next time it opens."
                .into(),
        ),
        Err(err) => Sync::Failed(format!("couldn't remove the wordmark plugin: {err}")),
    }
}

#[allow(dead_code)]
pub fn desktop_dir() -> Option<PathBuf> {
    find_desktop_install().map(|desktop| desktop.dir)
}

/// Check that this Desktop install can be read before launching it, so a
/// half-swapped or damaged install fails here with a clear message instead
/// of a cryptic startup error inside OpenCode.
///
/// Electron installs are validated through their asar. Upstream v2.6.2+
/// (Rune shell) has no asar — the launcher and its library just need to be
/// present and readable.
pub fn validate_install() -> Result<(), String> {
    let Some(desktop) = find_desktop_install() else {
        return Err("OpenCode Desktop was not found on this computer.".into());
    };
    if desktop.kind == DesktopKind::Rune {
        let damaged = |err: String| {
            format!(
                "OpenCode Desktop files look damaged ({err}). Reinstall OpenCode Desktop, then try again."
            )
        };
        for file in [&desktop.exe, &desktop.dir.join("opencode-desktop.dll")] {
            std::fs::File::open(file).map_err(|err| damaged(err.to_string()))?;
        }
        return Ok(());
    }
    let asar = desktop.dir.join("resources").join("app.asar");
    inspect(&asar).map(|_| ()).map_err(|err| {
        format!(
            "OpenCode Desktop files look damaged ({err}). Reinstall OpenCode Desktop, then try again."
        )
    })
}

#[derive(Debug)]
struct Inspect {
    wordmark: bool,
    banner: bool,
    supported: bool,
    banner_ok: bool,
}

fn inspect(asar: &Path) -> Result<Inspect, String> {
    let mut archive = Archive::open(asar)?;
    let html = archive.read_text(INDEX_PATH)?;
    let chunk = find_banner_chunk(&mut archive);
    let wordmark = html.contains(&format!("<style id=\"{MARKER}\">"));
    let banner = chunk
        .as_ref()
        .is_some_and(|(_, text)| text.contains(BANNER_MARK));
    let supported = wordmark || (html.contains("</head>") && renderer_text_hint(&mut archive));
    Ok(Inspect {
        wordmark,
        banner,
        supported,
        banner_ok: banner
            || chunk
                .as_ref()
                .is_some_and(|(_, text)| banner_js(text, true).is_some()),
    })
}

fn set_state(dir: &Path, wordmark: Option<bool>, banner: Option<bool>) -> Result<bool, String> {
    let changed = set_state_for(
        dir,
        wordmark,
        banner,
        &|| desktop_running(dir),
        integrity_enabled(&dir.join("OpenCode.exe")),
        &Paths::root().join("desktop_backup"),
    )?;
    if changed {
        log::append(
            &Paths::root().join("logs").join("desktop_brand.log"),
            format!(
                "updated {}: wordmark={wordmark:?} banner={banner:?}",
                dir.join("resources").join("app.asar").display()
            ),
        );
    }
    Ok(changed)
}

fn set_state_for(
    dir: &Path,
    wordmark: Option<bool>,
    banner: Option<bool>,
    is_running: &dyn Fn() -> bool,
    integrity: Option<bool>,
    backup_dir: &Path,
) -> Result<bool, String> {
    if is_running() {
        return Err(
            "OpenCode Desktop is open; the change will be applied next time it closes.".into(),
        );
    }
    if integrity != Some(false) {
        return Err(
            "This OpenCode version protects its files, so opencode-keepr leaves it alone.".into(),
        );
    }

    let asar = dir.join("resources").join("app.asar");
    let size = std::fs::metadata(&asar)
        .map_err(|err| format!("couldn't read OpenCode Desktop: {err}"))?
        .len();
    let mut archive = Archive::open(&asar)?;
    let html = archive.read_text(INDEX_PATH)?;
    let chunk = find_banner_chunk(&mut archive);
    let has_wordmark = html.contains(&format!("<style id=\"{MARKER}\">"));
    let pristine = !has_wordmark
        && !html.contains("opencode-keepr-extras")
        && !chunk
            .as_ref()
            .is_some_and(|(_, text)| text.contains(BANNER_MARK));

    let mut new_html = html.clone();
    if let Some(want) = wordmark
        && want != has_wordmark
    {
        if want {
            if !html.contains("</head>") || !renderer_text_hint(&mut archive) {
                return Err("This OpenCode version looks different; nothing was changed.".into());
            }
            new_html = new_html.replacen("</head>", &format!("{}\n  </head>", style_block()), 1);
        } else {
            new_html = remove_wordmark(&new_html);
        }
    }

    let mut changes: Vec<(Vec<String>, Vec<u8>)> = Vec::new();
    if new_html != html {
        changes.push((owned_path(INDEX_PATH), new_html.into_bytes()));
    }
    if let Some(want) = banner
        && let Some((path, text)) = &chunk
        && want != text.contains(BANNER_MARK)
    {
        let Some(new_js) = banner_js(text, want) else {
            return Err(
                "This OpenCode version looks different; the limit card was left alone.".into(),
            );
        };
        changes.push((path.clone(), new_js.into_bytes()));
    }
    if changes.is_empty() {
        return Ok(false);
    }

    if pristine && !looks_rewritten(&archive.header, archive.data_start, size) {
        backup(&asar, size, backup_dir)?;
    }

    let mut cursor = size - archive.data_start;
    for (path, data) in &changes {
        let refs: Vec<&str> = path.iter().map(String::as_str).collect();
        let Some(entry) = archive.entry_mut(&refs) else {
            return Err(format!("OpenCode's archive has no {}", path.join("/")));
        };
        entry["offset"] = Value::String(cursor.to_string());
        entry["size"] = Value::Number((data.len() as u64).into());
        entry["integrity"] = integrity_json(data);
        cursor += data.len() as u64;
    }

    let header = header_bytes(&archive.header)?;
    let tmp = unique_sibling(&asar, "app.asar.opencode-keepr-new");
    let write_result = (|| -> Result<(), String> {
        let mut dst = File::create(&tmp)
            .map_err(|err| format!("couldn't create the new OpenCode archive: {err}"))?;
        dst.write_all(&header)
            .map_err(|err| format!("couldn't write the OpenCode header: {err}"))?;
        archive
            .file
            .seek(SeekFrom::Start(archive.data_start))
            .map_err(|err| format!("couldn't read the OpenCode archive: {err}"))?;
        copy_chunks(&mut archive.file, &mut dst)?;
        for (_, data) in &changes {
            dst.write_all(data)
                .map_err(|err| format!("couldn't write the OpenCode patch: {err}"))?;
        }
        dst.sync_all()
            .map_err(|err| format!("couldn't flush the OpenCode patch: {err}"))?;
        Ok(())
    })();
    drop(archive);
    if let Err(err) = write_result {
        let _ = std::fs::remove_file(&tmp);
        return Err(err);
    }

    let validate = (|| -> Result<(), String> {
        let mut check = Archive::open(&tmp)?;
        let check_start = check.data_start;
        for (path, data) in &changes {
            let refs: Vec<&str> = path.iter().map(String::as_str).collect();
            if check.read_path(&refs)? != *data {
                return Err(format!("{} didn't read back", path.join("/")));
            }
        }
        let mut original = Archive::open(&asar)?;
        if check.read_path(&["package.json"])? != original.read_path(&["package.json"])? {
            return Err("other files moved".into());
        }
        if check.size != check_start + cursor {
            return Err("unexpected archive size".into());
        }
        Ok(())
    })();
    if let Err(err) = validate {
        let _ = std::fs::remove_file(&tmp);
        return Err(err);
    }

    if is_running() {
        let _ = std::fs::remove_file(&tmp);
        return Err("OpenCode Desktop was opened; trying again later.".into());
    }
    std::fs::rename(&tmp, &asar).map_err(|err| {
        let _ = std::fs::remove_file(&tmp);
        format!("couldn't replace the OpenCode archive: {err}")
    })?;
    Ok(true)
}

fn owned_path(path: &[&str]) -> Vec<String> {
    path.iter().map(|part| (*part).to_string()).collect()
}

// ---------------------------------------------------------------------------
// Archive access

struct Archive {
    file: File,
    header: Value,
    data_start: u64,
    size: u64,
}

impl Archive {
    fn open(path: &Path) -> Result<Self, String> {
        let mut file =
            File::open(path).map_err(|err| format!("couldn't open {}: {err}", path.display()))?;
        let size = file
            .metadata()
            .map_err(|err| format!("couldn't read {}: {err}", path.display()))?
            .len();
        let mut raw = [0u8; 16];
        file.read_exact(&mut raw)
            .map_err(|_| "not an asar file".to_string())?;
        let header_size = u32::from_le_bytes([raw[4], raw[5], raw[6], raw[7]]) as u64;
        let json_len = u32::from_le_bytes([raw[12], raw[13], raw[14], raw[15]]) as usize;
        if json_len == 0 || json_len > 64 * 1024 * 1024 {
            return Err("bad asar header size".into());
        }
        let mut js = vec![0u8; json_len];
        file.read_exact(&mut js)
            .map_err(|_| "truncated asar header".to_string())?;
        let header: Value =
            serde_json::from_slice(&js).map_err(|err| format!("bad asar header: {err}"))?;
        Ok(Self {
            file,
            header,
            data_start: 8 + header_size,
            size,
        })
    }

    fn entry(&self, path: &[&str]) -> Option<&Value> {
        let mut node = self.header.get("files")?;
        for (index, part) in path.iter().enumerate() {
            let child = node.get(*part)?;
            if index + 1 == path.len() {
                return Some(child);
            }
            node = child.get("files")?;
        }
        None
    }

    fn entry_mut(&mut self, path: &[&str]) -> Option<&mut Value> {
        let mut node = self.header.get_mut("files")?;
        for (index, part) in path.iter().enumerate() {
            let child = node.get_mut(*part)?;
            if index + 1 == path.len() {
                return Some(child);
            }
            node = child.get_mut("files")?;
        }
        None
    }

    fn read_path(&mut self, path: &[&str]) -> Result<Vec<u8>, String> {
        let (offset, size, unpacked) = {
            let entry = self
                .entry(path)
                .ok_or_else(|| format!("OpenCode's archive has no {}", path.join("/")))?;
            (
                entry.get("offset").and_then(as_u64),
                entry.get("size").and_then(as_u64),
                entry
                    .get("unpacked")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            )
        };
        if unpacked {
            return Err(format!("{} is unpacked", path.join("/")));
        }
        self.read_at(
            offset.ok_or_else(|| format!("{} has no offset", path.join("/")))?,
            size.ok_or_else(|| format!("{} has no size", path.join("/")))?,
        )
    }

    fn read_text(&mut self, path: &[&str]) -> Result<String, String> {
        let bytes = self.read_path(path)?;
        String::from_utf8(bytes).map_err(|_| format!("{} is not UTF-8", path.join("/")))
    }

    fn read_at(&mut self, offset: u64, size: u64) -> Result<Vec<u8>, String> {
        if size > 512 * 1024 * 1024 {
            return Err("asar entry is too large".into());
        }
        self.file
            .seek(SeekFrom::Start(self.data_start + offset))
            .map_err(|err| format!("couldn't seek in the OpenCode archive: {err}"))?;
        let mut bytes = vec![0u8; size as usize];
        self.file
            .read_exact(&mut bytes)
            .map_err(|err| format!("couldn't read the OpenCode archive: {err}"))?;
        Ok(bytes)
    }
}

fn as_u64(value: &Value) -> Option<u64> {
    value
        .as_u64()
        .or_else(|| value.as_str().and_then(|text| text.parse().ok()))
}

fn header_bytes(header: &Value) -> Result<Vec<u8>, String> {
    let js = serde_json::to_vec(header).map_err(|err| format!("bad asar header: {err}"))?;
    let pad = (4 - js.len() % 4) % 4;
    let payload = 4 + js.len() + pad;
    let mut out = Vec::with_capacity(16 + js.len() + pad);
    for number in [4u32, (payload + 4) as u32, payload as u32, js.len() as u32] {
        out.extend_from_slice(&number.to_le_bytes());
    }
    out.extend_from_slice(&js);
    out.resize(out.len() + pad, 0);
    Ok(out)
}

fn copy_chunks(src: &mut File, dst: &mut File) -> Result<(), String> {
    let mut buffer = vec![0u8; 8 * 1024 * 1024];
    loop {
        let read = src
            .read(&mut buffer)
            .map_err(|err| format!("couldn't read the OpenCode archive: {err}"))?;
        if read == 0 {
            return Ok(());
        }
        dst.write_all(&buffer[..read])
            .map_err(|err| format!("couldn't write the OpenCode archive: {err}"))?;
    }
}

fn integrity_json(data: &[u8]) -> Value {
    let mut blocks = Vec::new();
    for block in data.chunks(BLOCK_SIZE) {
        blocks.push(hex(&Sha256::digest(block)));
    }
    if blocks.is_empty() {
        blocks.push(hex(&Sha256::digest([])));
    }
    json!({
        "algorithm": "SHA256",
        "hash": hex(&Sha256::digest(data)),
        "blockSize": BLOCK_SIZE,
        "blocks": blocks,
    })
}

fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

fn looks_rewritten(header: &Value, data_start: u64, size: u64) -> bool {
    let mut used = 0u64;
    let mut stack = vec![header];
    while let Some(node) = stack.pop() {
        let Some(files) = node.get("files").and_then(Value::as_object) else {
            continue;
        };
        for entry in files.values() {
            if entry.get("files").is_some() {
                stack.push(entry);
            } else if !entry
                .get("unpacked")
                .and_then(Value::as_bool)
                .unwrap_or(false)
            {
                used += entry.get("size").and_then(as_u64).unwrap_or(0);
            }
        }
    }
    size.saturating_sub(data_start).saturating_sub(used) > 4096
}

fn backup(asar: &Path, size: u64, dir: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dir)
        .map_err(|err| format!("couldn't create the OpenCode backup folder: {err}"))?;
    let target = dir.join("app.asar");
    let tmp = unique_sibling(&target, "app.asar.opencode-keepr-backup");
    std::fs::copy(asar, &tmp).map_err(|err| format!("couldn't back up OpenCode Desktop: {err}"))?;
    let copied = std::fs::metadata(&tmp)
        .map_err(|err| format!("couldn't check the OpenCode backup: {err}"))?
        .len();
    if copied != size {
        let _ = std::fs::remove_file(&tmp);
        return Err("the OpenCode backup is incomplete".into());
    }
    // Windows' rename replaces an existing file, so this never leaves a partial backup.
    std::fs::rename(&tmp, &target).map_err(|err| {
        let _ = std::fs::remove_file(&tmp);
        format!("couldn't store the OpenCode backup: {err}")
    })?;
    let meta = json!({
        "size": size,
        "mtime": paths::modified(asar),
        "from": asar.display().to_string(),
        "at": paths::unix_now(),
    });
    let _ = std::fs::write(
        dir.join("backup.json"),
        serde_json::to_vec(&meta).unwrap_or_default(),
    );
    Ok(())
}

fn unique_sibling(path: &Path, prefix: &str) -> PathBuf {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    path.with_file_name(format!("{prefix}-{}-{seq}", std::process::id()))
}

// ---------------------------------------------------------------------------
// Free-limit banner

fn find_banner_chunk(archive: &mut Archive) -> Option<(Vec<String>, String)> {
    let names: Vec<String> = {
        let assets = archive.entry(ASSETS_PATH)?.get("files")?.as_object()?;
        assets
            .iter()
            .filter(|(name, entry)| {
                name.ends_with(".js")
                    && entry.get("files").is_none()
                    && !entry
                        .get("unpacked")
                        .and_then(Value::as_bool)
                        .unwrap_or(false)
                    && entry.get("size").and_then(as_u64).unwrap_or(0) >= 50_000
            })
            .map(|(name, _)| name.clone())
            .collect()
    };
    for name in names {
        let mut path: Vec<&str> = ASSETS_PATH.to_vec();
        path.push(&name);
        if let Ok(bytes) = archive.read_path(&path)
            && contains(&bytes, BANNER_ANCHOR.as_bytes())
        {
            return Some((
                path.into_iter().map(str::to_string).collect(),
                String::from_utf8_lossy(&bytes).into_owned(),
            ));
        }
    }
    None
}

fn banner_js(text: &str, want: bool) -> Option<String> {
    if want {
        if text.contains(BANNER_MARK) {
            return Some(text.to_string());
        }
        let hits = banner_hits(text);
        if hits.len() != 1 {
            return None;
        }
        let at = hits[0];
        Some(format!("{}{}{}", &text[..at], BANNER_MARK, &text[at..]))
    } else {
        Some(text.replace(BANNER_MARK, ""))
    }
}

/// Where to insert the marker: immediately after the `return` in
/// `active:()=>{let X=Y();return!Z()&&X!==null&&X>W()}`. Only a hit whose
/// preceding 700 characters mention the stored `free-limit` state counts.
fn banner_hits(text: &str) -> Vec<usize> {
    let needle = "active:()=>{let ";
    let mut hits = Vec::new();
    let mut search = 0;
    while let Some(offset) = text[search..].find(needle) {
        let start = search + offset;
        let mut pos = start + needle.len();
        if let Some(insert_at) = parse_banner_expression(text, &mut pos) {
            let window_start = start.saturating_sub(700);
            // Byte slice: `start` is a char boundary, but `start - 700` need not be.
            if contains(&text.as_bytes()[window_start..start], b"`free-limit`") {
                hits.push(insert_at);
            }
        }
        search = start + needle.len();
    }
    hits
}

fn parse_banner_expression(text: &str, pos: &mut usize) -> Option<usize> {
    let first = ident_at(text, pos)?;
    expect(text, pos, "=")?;
    ident_at(text, pos)?;
    expect(text, pos, "();return")?;
    let insert_at = *pos;
    expect(text, pos, "!")?;
    ident_at(text, pos)?;
    expect(text, pos, "()&&")?;
    expect(text, pos, &first)?;
    expect(text, pos, "!==null&&")?;
    expect(text, pos, &first)?;
    expect(text, pos, ">")?;
    ident_at(text, pos)?;
    expect(text, pos, "()")?;
    Some(insert_at)
}

fn ident_at(text: &str, pos: &mut usize) -> Option<String> {
    let bytes = text.as_bytes();
    let start = *pos;
    while *pos < bytes.len() {
        let byte = bytes[*pos];
        if byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'$' {
            *pos += 1;
        } else {
            break;
        }
    }
    (*pos > start).then(|| text[start..*pos].to_string())
}

fn expect(text: &str, pos: &mut usize, needle: &str) -> Option<()> {
    if text[*pos..].starts_with(needle) {
        *pos += needle.len();
        Some(())
    } else {
        None
    }
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() || haystack.len() < needle.len() {
        return false;
    }
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

// ---------------------------------------------------------------------------
// The wordmark

fn remove_wordmark(html: &str) -> String {
    let start_pattern = format!("<style id=\"{MARKER}\">");
    let Some(start) = html.find(&start_pattern) else {
        return html.to_string();
    };
    let Some(end_offset) = html[start..].find("</style>") else {
        return html.to_string();
    };
    let mut end = start + end_offset + "</style>".len();
    if html[end..].starts_with("\n  ") {
        end += 3;
    }
    format!("{}{}", &html[..start], &html[end..])
}

fn renderer_text_hint(archive: &mut Archive) -> bool {
    let names: Vec<String> = {
        let Some(assets) = archive
            .entry(ASSETS_PATH)
            .and_then(|node| node.get("files"))
        else {
            return false;
        };
        let Some(assets) = assets.as_object() else {
            return false;
        };
        assets
            .iter()
            .filter(|(name, entry)| {
                name.starts_with("route-")
                    && name.ends_with(".js")
                    && !entry
                        .get("unpacked")
                        .and_then(Value::as_bool)
                        .unwrap_or(false)
            })
            .map(|(name, _)| name.clone())
            .collect()
    };
    for name in names {
        let mut path: Vec<&str> = ASSETS_PATH.to_vec();
        path.push(&name);
        if let Ok(bytes) = archive.read_path(&path)
            && contains(&bytes, b"new-session-wordmark")
        {
            return true;
        }
    }
    false
}

fn wordmark_svgs() -> (String, String, i64) {
    let mut base = Vec::new();
    let mut strong = Vec::new();
    let mut x = 0i64;
    for (word, tone) in [("opencode-", "base"), ("keepr", "strong")] {
        for ch in word.chars() {
            let (weak, main) = glyph(ch);
            if !weak.is_empty() {
                base.push(format!(
                    r#"<path d="{}" fill-opacity=".32"/>"#,
                    shift_path(weak, x)
                ));
            }
            let path = format!(r#"<path d="{}"/>"#, shift_path(main, x));
            if tone == "strong" {
                strong.push(path);
            } else {
                base.push(path);
            }
            x += match ch {
                '.' => 12,
                '-' => 18,
                _ => 30,
            };
        }
    }
    let width = x - 6;
    let svg = |paths: Vec<String>| {
        format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {width} 42" fill="#000">{}</svg>"##,
            paths.join("")
        )
    };
    (svg(base), svg(strong), width)
}

fn glyph(ch: char) -> (&'static str, &'static str) {
    match ch {
        'o' => ("M18 30H6V18H18V30Z", "M18 12H6V30H18V12ZM24 36H0V6H24V36Z"),
        'p' => (
            "M18 30H6V18H18V30Z",
            "M6 30H18V12H6V30ZM24 36H6V42H0V6H24V36Z",
        ),
        'e' => (
            "M24 24V30H6V24H24Z",
            "M24 24H6V30H24V36H0V6H24V24ZM6 18H18V12H6V18Z",
        ),
        'n' => (
            "M18 36H6V18H18V36Z",
            "M18 12H6V36H0V6H18V12ZM24 36H18V12H24V36Z",
        ),
        'h' => (
            "M18 36H6V18H18V36Z",
            "M18 12H6V36H0V0H6V6H18V12ZM24 36H18V12H24V36Z",
        ),
        'c' => ("M24 30H6V18H24V30Z", "M24 12H6V30H24V36H0V6H24V12Z"),
        'f' => ("", "M12 36H6V18H0V12H6V0H24V6H12V12H18V18H12V36Z"),
        'd' => (
            "M18 30H6V18H18V30Z",
            "M18 12H6V30H18V12ZM24 36H0V6H18V0H24V36Z",
        ),
        'k' => (
            "",
            "M6 36H0V0H6V36ZM18 36H12V24H6V18H18V36ZM24 18H18V12H12V6H24V18Z",
        ),
        'r' => (
            "M18 18H6V12H18V18Z",
            "M6 36H0V12H6V36ZM18 18H6V12H18V18ZM24 24H18V12H24V24Z",
        ),
        'i' => ("", "M6 36H0V12H6V36ZM6 6H0V0H6V6Z"),
        '-' => ("", "M18 24H0V18H18V24Z"),
        '.' => ("", "M6 36H0V30H6V36Z"),
        _ => ("", ""),
    }
}

fn shift_path(path: &str, dx: i64) -> String {
    let mut tokens = Vec::new();
    let chars: Vec<char> = path.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        if matches!(ch, 'M' | 'H' | 'V' | 'Z') {
            tokens.push(ch.to_string());
            i += 1;
        } else if ch == '-' || ch.is_ascii_digit() {
            let start = i;
            if ch == '-' {
                i += 1;
            }
            while i < chars.len() && chars[i].is_ascii_digit() {
                i += 1;
            }
            if i < chars.len() && chars[i] == '.' {
                i += 1;
                while i < chars.len() && chars[i].is_ascii_digit() {
                    i += 1;
                }
            }
            tokens.push(chars[start..i].iter().collect());
        } else {
            i += 1;
        }
    }

    let mut out: Vec<String> = Vec::new();
    let mut command = '\0';
    for token in tokens {
        if token.len() == 1 && "MHVZ".contains(&token) {
            command = token.chars().next().unwrap_or('\0');
            out.push(token);
            continue;
        }
        let mut number: f64 = token.parse().unwrap_or(0.0);
        let first_coordinate = out.is_empty() || out.last().is_some_and(|last| last == "M");
        if command == 'H' || (command == 'M' && first_coordinate) {
            number += dx as f64;
        }
        out.push(format_number(number));
        if command == 'M' && out.len() >= 2 && out[out.len() - 2] != "M" {
            command = '_';
        }
    }

    let mut text = String::new();
    for token in out {
        let is_command = token.len() == 1 && "MHVZ".contains(&token);
        let after_command = text.chars().last().is_some_and(|ch| "MHVZ".contains(ch));
        if is_command || text.is_empty() || after_command {
            text.push_str(&token);
        } else {
            text.push(' ');
            text.push_str(&token);
        }
    }
    text
}

fn format_number(number: f64) -> String {
    if number.fract() == 0.0 {
        format!("{}", number as i64)
    } else {
        format!("{number}")
    }
}

fn data_uri(svg: &str) -> String {
    let mut out = String::from("data:image/svg+xml,");
    for byte in svg.as_bytes() {
        let ch = *byte as char;
        if ch.is_ascii_alphanumeric() || "_.-~/:;,.= ".contains(ch) {
            out.push(ch);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn style_block() -> String {
    let (base, strong, _) = wordmark_svgs();
    let selector = "[data-component=new-session-wordmark] [data-slot=wordmark-box]";
    let layer = "content:'';position:absolute;inset:0;pointer-events:none;opacity:.16;";
    let mask = |svg: &str| {
        let value = format!("url(\"{}\") center/contain no-repeat", data_uri(svg));
        format!("-webkit-mask:{value};mask:{value};")
    };
    let css = format!(
        "{selector}>*{{visibility:hidden!important;pointer-events:none!important}}\
         {selector}::before{{{layer}{}background:var(--icon-base,currentColor)}}\
         {selector}::after{{{layer}{}background:var(--icon-strong-base,currentColor)}}",
        mask(&base),
        mask(&strong)
    );
    format!(
        "<style id=\"{MARKER}\">/* added by opencode-keepr; turn off in opencode-keepr > Settings */{css}</style>"
    )
}

// ---------------------------------------------------------------------------
// Desktop process / Electron fuse

/// True while this install's Desktop launcher is running. Matches the full
/// image path, so the separate `opencode.exe` CLI never blocks a patch. When
/// we can't tell, assume it is running.
#[cfg(windows)]
fn desktop_running(dir: &Path) -> bool {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    use windows::Win32::System::Threading::{
        OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
        QueryFullProcessImageNameW,
    };
    use windows::core::PWSTR;

    let exe_name = if dir.join("opencode-desktop.exe").is_file() {
        "opencode-desktop.exe"
    } else {
        "OpenCode.exe"
    };
    let target = std::fs::canonicalize(dir.join(exe_name)).unwrap_or_else(|_| dir.join(exe_name));
    let target = normalize_path(&target);
    let snapshot = match unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) } {
        Ok(handle) => handle,
        Err(_) => return true,
    };
    let mut running = false;
    let mut entry = PROCESSENTRY32W {
        dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    let mut has_entry = unsafe { Process32FirstW(snapshot, &mut entry) }.is_ok();
    while has_entry {
        let name_len = entry
            .szExeFile
            .iter()
            .position(|ch| *ch == 0)
            .unwrap_or(entry.szExeFile.len());
        let name = String::from_utf16_lossy(&entry.szExeFile[..name_len]);
        if name.eq_ignore_ascii_case(exe_name) {
            // SAFETY: the process ID comes from the snapshot; the handle is closed below.
            if let Ok(process) = unsafe {
                OpenProcess(
                    PROCESS_QUERY_LIMITED_INFORMATION,
                    false,
                    entry.th32ProcessID,
                )
            } {
                let mut buffer = vec![0u16; 32_768];
                let mut size = buffer.len() as u32;
                // SAFETY: the buffer is valid for `size` UTF-16 characters.
                if unsafe {
                    QueryFullProcessImageNameW(
                        process,
                        PROCESS_NAME_WIN32,
                        PWSTR(buffer.as_mut_ptr()),
                        &mut size,
                    )
                }
                .is_ok()
                {
                    let image = String::from_utf16_lossy(&buffer[..size as usize]);
                    if normalize_text(&image) == target {
                        running = true;
                    }
                }
                let _ = unsafe { CloseHandle(process) };
            }
        }
        if running {
            break;
        }
        has_entry = unsafe { Process32NextW(snapshot, &mut entry) }.is_ok();
    }
    let _ = unsafe { CloseHandle(snapshot) };
    running
}

#[cfg(not(windows))]
fn desktop_running(_dir: &Path) -> bool {
    true
}

fn normalize_path(path: &Path) -> String {
    normalize_text(&path.to_string_lossy())
}

fn normalize_text(text: &str) -> String {
    text.strip_prefix(r"\\?\")
        .unwrap_or(text)
        .replace('/', "\\")
        .to_ascii_lowercase()
}

fn integrity_enabled(exe: &Path) -> Option<bool> {
    let data = std::fs::read(exe).ok()?;
    let sentinel = data
        .windows(FUSE_SENTINEL.len())
        .position(|window| window == FUSE_SENTINEL)?;
    let length_at = sentinel + FUSE_SENTINEL.len() + 1;
    let length = *data.get(length_at)? as usize;
    let start = length_at + 1;
    let fuses = data.get(start..start.checked_add(length)?)?;
    if fuses.len() <= ASAR_INTEGRITY_FUSE {
        return Some(false);
    }
    Some(fuses[ASAR_INTEGRITY_FUSE] == b'1')
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn insert_file(node: &mut Value, parts: &[&str], entry: Value) {
        if parts.is_empty() {
            *node = entry;
            return;
        }
        let files = node.get_mut("files").unwrap().as_object_mut().unwrap();
        let child = files
            .entry(parts[0].to_string())
            .or_insert_with(|| json!({ "files": {} }));
        insert_file(child, &parts[1..], entry);
    }

    fn write_archive(path: &Path, files: Vec<(Vec<&str>, Vec<u8>)>) {
        let mut header = json!({ "files": {} });
        let mut data = Vec::new();
        for (parts, bytes) in files {
            let entry = json!({
                "size": bytes.len(),
                "offset": data.len().to_string(),
                "integrity": integrity_json(&bytes),
            });
            insert_file(&mut header, &parts, entry);
            data.extend_from_slice(&bytes);
        }
        let mut out = header_bytes(&header).unwrap();
        out.extend_from_slice(&data);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, out).unwrap();
    }

    #[test]
    fn patches_and_restores_a_synthetic_archive() {
        let root =
            std::env::temp_dir().join(format!("opencode-keepr-asar-synth-{}", std::process::id()));
        let resources = root.join("resources");
        let backup = root.join("backup");
        let _ = std::fs::remove_dir_all(&root);
        let asar = resources.join("app.asar");

        let html = b"<html><head><title>OpenCode</title></head><body></body></html>".to_vec();
        let hint = b"console.log('new-session-wordmark')".to_vec();
        let mut chunk =
            b"let v='data-component=session-free-limit';let r=`free-limit`;active:()=>{let n=e();return!i()&&n!==null&&n>a()};"
                .to_vec();
        chunk.resize(51_000, b' ');
        write_archive(
            &asar,
            vec![
                (vec!["package.json"], b"{\"name\":\"opencode\"}".to_vec()),
                (vec!["out", "renderer", "index.html"], html.clone()),
                (vec!["out", "renderer", "assets", "route-hint.js"], hint),
                (
                    vec!["out", "renderer", "assets", "route-banner.js"],
                    chunk.clone(),
                ),
            ],
        );
        let original = std::fs::read(&asar).unwrap();

        assert!(inspect(&asar).unwrap().supported);
        assert!(
            set_state_for(
                &root,
                Some(true),
                Some(true),
                &|| false,
                Some(false),
                &backup
            )
            .unwrap()
        );
        assert_eq!(std::fs::read(backup.join("app.asar")).unwrap(), original);
        let after = inspect(&asar).unwrap();
        assert!(after.wordmark, "wordmark missing");
        assert!(after.banner, "banner missing");

        let patched_html = Archive::open(&asar).unwrap().read_text(INDEX_PATH).unwrap();
        assert!(patched_html.contains(MARKER));
        let patched_chunk = find_banner_chunk(&mut Archive::open(&asar).unwrap())
            .unwrap()
            .1;
        assert!(patched_chunk.contains(BANNER_MARK));

        let unchanged = std::fs::metadata(&asar).unwrap().len();
        assert!(!set_state_for(&root, None, Some(true), &|| false, Some(false), &backup).unwrap());
        assert_eq!(std::fs::metadata(&asar).unwrap().len(), unchanged);

        assert!(
            set_state_for(
                &root,
                Some(false),
                Some(false),
                &|| false,
                Some(false),
                &backup
            )
            .unwrap()
        );
        let back = inspect(&asar).unwrap();
        assert!(!back.wordmark && !back.banner);
        assert_eq!(
            Archive::open(&asar).unwrap().read_text(INDEX_PATH).unwrap(),
            String::from_utf8(html).unwrap()
        );
        assert_eq!(
            find_banner_chunk(&mut Archive::open(&asar).unwrap())
                .unwrap()
                .1,
            String::from_utf8(chunk).unwrap()
        );

        // Protection and running-app guards leave the archive untouched.
        let size = std::fs::metadata(&asar).unwrap().len();
        assert!(set_state_for(&root, Some(true), None, &|| true, Some(false), &backup).is_err());
        assert!(set_state_for(&root, Some(true), None, &|| false, Some(true), &backup).is_err());
        assert!(set_state_for(&root, Some(true), None, &|| false, None, &backup).is_err());
        assert_eq!(std::fs::metadata(&asar).unwrap().len(), size);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn rune_plugin_files_carry_the_wordmark_overlay() {
        let files = rune_plugin_files();
        let find = |name: &str| {
            files
                .iter()
                .find(|(n, _)| n == name)
                .map(|(_, text)| text.as_str())
                .unwrap_or_default()
        };
        assert!(find("package.json").contains(PLUGIN_MARKER));
        let toml = find("gui/plugin.toml");
        assert!(toml.contains("contract = \"1.21\""));
        let js = find("gui/init.js");
        assert!(js.contains("composer.before"));
        assert!(js.contains("keepr-wordmark-cover"));
        assert!(js.contains("Images.FromSvg"));
        assert!(js.contains("defineWindow"));
        assert!(js.contains("require(\"@opencode/ui\")"));
        assert!(!js.contains("view.ui"));
        assert!(js.contains("opencode-keepr"));
        assert!(js.contains("viewBox=\"0 0 402 42\"") || js.contains("402 42"));
    }

    #[test]
    fn wordmark_layout_has_the_expected_size() {
        let (base, strong, width) = wordmark_svgs();
        assert_eq!(width, 402);
        assert!(base.contains(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 402 42""#));
        assert!(strong.contains("M264 36H258V0H264V36Z"));
        assert!(strong.contains("M282 18H276V12H270V6H282V18Z"));
        assert!(style_block().contains(MARKER));
    }

    #[test]
    fn shifts_only_the_x_coordinate() {
        assert_eq!(shift_path("M18 30H6V18H18V30Z", 30), "M48 30H36V18H48V30Z");
        assert_eq!(shift_path("M18 12H6V30H18V12Z", 12), "M30 12H18V30H30V12Z");
    }

    #[test]
    fn patches_and_unpatches_the_limit_card() {
        let chunk = "x.shape;let t=o();let r=`free-limit`;active:()=>{let n=e();return!i()&&n!==null&&n>a()}tail";
        let patched = banner_js(chunk, true).expect("patch");
        assert!(patched.contains(BANNER_MARK));
        assert!(patched.contains("return/*opencode-keepr-nobanner*/!1&&!i()"));
        assert_eq!(banner_js(&patched, false).unwrap(), chunk);
        assert_eq!(banner_js(&patched, true).unwrap(), patched);
        assert!(banner_js("no pattern", true).is_none());
    }

    #[test]
    fn ignores_limit_card_without_the_free_limit_hint() {
        let chunk = "active:()=>{let n=e();return!i()&&n!==null&&n>a()}";
        assert!(banner_js(chunk, true).is_none());
    }

    #[test]
    fn removes_only_the_wordmark_style() {
        let html = format!(
            "<head><style id=\"{MARKER}\">x</style>\n  </head><body><script id=\"opencode-keepr-extras\"></script></body>"
        );
        let restored = remove_wordmark(&html);
        assert!(!restored.contains(MARKER));
        assert!(restored.contains("opencode-keepr-extras"));
        assert!(restored.contains("</head>"));
    }

    #[test]
    fn integrity_fuse_reads_false() {
        let dir =
            std::env::temp_dir().join(format!("opencode-keepr-fuse-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("OpenCode.exe");
        let mut bytes = b"prefix".to_vec();
        bytes.extend_from_slice(FUSE_SENTINEL);
        bytes.push(5);
        bytes.extend_from_slice(&[0, 0, 0, 0, 0]);
        std::fs::write(&exe, bytes).unwrap();
        assert_eq!(integrity_enabled(&exe), Some(false));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn temp_install_is_not_running() {
        let dir =
            std::env::temp_dir().join(format!("opencode-keepr-not-running-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("OpenCode.exe"), []).unwrap();
        assert!(!desktop_running(&dir));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Manual check: `$env:OPENCODE_KEEPR_DESKTOP_TEST='<dir with the running Desktop launcher>'`.
    #[test]
    #[ignore = "needs OPENCODE_KEEPR_DESKTOP_TEST pointing at a running OpenCode Desktop"]
    fn live_desktop_is_detected() {
        let Some(dir) =
            std::env::var_os("OPENCODE_KEEPR_DESKTOP_TEST").map(std::path::PathBuf::from)
        else {
            return;
        };
        assert!(desktop_running(&dir));
    }

    /// Manual check against a copy of the real archive:
    /// `$env:OPENCODE_KEEPR_ASAR_TEST='<copy of app.asar>'; cargo test -- --ignored real_archive`
    #[test]
    #[ignore = "needs OPENCODE_KEEPR_ASAR_TEST pointing at a copy of OpenCode's app.asar"]
    fn real_archive_patches_and_restores() {
        let Some(src) = std::env::var_os("OPENCODE_KEEPR_ASAR_TEST").map(std::path::PathBuf::from)
        else {
            return;
        };
        let root = std::env::temp_dir().join(format!("opencode-keepr-asar-{}", std::process::id()));
        let resources = root.join("resources");
        let backup = root.join("backup");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&resources).unwrap();
        let asar = resources.join("app.asar");
        std::fs::copy(&src, &asar).unwrap();

        let initial = inspect(&asar).unwrap();
        if initial.wordmark || initial.banner {
            assert!(
                set_state_for(
                    &root,
                    Some(false),
                    Some(false),
                    &|| false,
                    Some(false),
                    &backup
                )
                .unwrap()
            );
        }
        let clean = inspect(&asar).unwrap();
        assert!(clean.supported, "this build has no wordmark hint");
        assert!(!clean.wordmark && !clean.banner);
        let clean_size = std::fs::metadata(&asar).unwrap().len();
        let clean_html = Archive::open(&asar).unwrap().read_text(INDEX_PATH).unwrap();
        let clean_chunk =
            find_banner_chunk(&mut Archive::open(&asar).unwrap()).map(|(_, text)| text);

        assert!(
            set_state_for(
                &root,
                Some(true),
                Some(true),
                &|| false,
                Some(false),
                &backup
            )
            .unwrap()
        );
        let after = inspect(&asar).unwrap();
        assert!(after.wordmark && after.banner);

        assert!(
            set_state_for(
                &root,
                Some(false),
                Some(false),
                &|| false,
                Some(false),
                &backup
            )
            .unwrap()
        );
        let back = inspect(&asar).unwrap();
        assert!(!back.wordmark && !back.banner);
        assert!(std::fs::metadata(&asar).unwrap().len() > clean_size);

        let mut restored = Archive::open(&asar).unwrap();
        assert_eq!(restored.read_text(INDEX_PATH).unwrap(), clean_html);
        let restored_chunk = find_banner_chunk(&mut restored).map(|(_, text)| text);
        assert_eq!(restored_chunk, clean_chunk);
        let _ = std::fs::remove_dir_all(&root);
    }
}
