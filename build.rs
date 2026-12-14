//! Embed the application icon and version info into the Windows binary so
//! Explorer, the taskbar and the installer show the right identity.
//!
//! Uses `rc.exe` from the Windows SDK when it is present (GitHub's Windows
//! runners have it). On machines without the SDK this is a harmless no-op:
//! the window/tray icons still come from the PNG at runtime.

use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=assets/opencode-keepr.ico");
    println!("cargo:rerun-if-changed=build.rs");
    if !cfg!(windows) {
        return;
    }
    let Some(rc) = find_rc() else {
        println!("cargo:warning=rc.exe not found; skipping icon/version resource");
        return;
    };
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let out_dir = match std::env::var("OUT_DIR") {
        Ok(dir) => PathBuf::from(dir),
        Err(_) => return,
    };
    let ico = manifest_dir.join("assets").join("opencode-keepr.ico");
    if !ico.is_file() {
        println!("cargo:warning=app icon not found; skipping icon resource");
        return;
    }
    let version = std::env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.0.0".to_string());
    let v = parse_version(&version);
    let icon_path = ico.display().to_string().replace('\\', "\\\\");
    let script = format!(
        "#include <windows.h>\n\
         1 ICON \"{icon_path}\"\n\
         1 VERSIONINFO\n\
         FILEVERSION {a},{b},{c},{d}\n\
         PRODUCTVERSION {a},{b},{c},{d}\n\
         FILEFLAGSMASK 0x3fL\n\
         FILEFLAGS 0x0L\n\
         FILEOS 0x40004L\n\
         FILETYPE 0x1L\n\
         FILESUBTYPE 0x0L\n\
         BEGIN\n\
         \x20   BLOCK \"StringFileInfo\"\n\
         \x20   BEGIN\n\
         \x20       BLOCK \"040904B0\"\n\
         \x20       BEGIN\n\
         \x20           VALUE \"CompanyName\", \"pwvid\\0\"\n\
         \x20           VALUE \"FileDescription\", \"opencode-keepr\\0\"\n\
         \x20           VALUE \"FileVersion\", \"{version}\\0\"\n\
         \x20           VALUE \"InternalName\", \"opencode-keepr\\0\"\n\
         \x20           VALUE \"LegalCopyright\", \"Copyright (c) 2026 pwvid\\0\"\n\
         \x20           VALUE \"OriginalFilename\", \"opencode-keepr.exe\\0\"\n\
         \x20           VALUE \"ProductName\", \"opencode-keepr\\0\"\n\
         \x20           VALUE \"ProductVersion\", \"{version}\\0\"\n\
         \x20       END\n\
         \x20   END\n\
         \x20   BLOCK \"VarFileInfo\"\n\
         \x20   BEGIN\n\
         \x20       VALUE \"Translation\", 0x409, 1200\n\
         \x20   END\n\
         END\n",
        a = v[0],
        b = v[1],
        c = v[2],
        d = v[3],
        icon_path = icon_path,
        version = version,
    );
    let rc_path = out_dir.join("opencode-keepr.rc");
    let res_path = out_dir.join("opencode-keepr.res");
    if std::fs::write(&rc_path, script).is_err() {
        return;
    }
    let mut args = vec!["/nologo".to_string()];
    for include in sdk_include_dirs(&rc) {
        args.push(format!("/I{}", include.display()));
    }
    args.push("/fo".to_string());
    args.push(res_path.display().to_string());
    args.push(rc_path.display().to_string());
    match Command::new(&rc).args(&args).output() {
        Ok(output) if output.status.success() && res_path.is_file() => {
            println!("cargo:rustc-link-arg={}", res_path.display());
        }
        Ok(output) => {
            let detail = String::from_utf8_lossy(&output.stderr).replace('\n', " ");
            let detail = detail.trim();
            println!("cargo:warning=rc.exe failed ({detail}); skipping icon/version resource");
        }
        Err(_) => {
            println!("cargo:warning=could not run rc.exe; skipping icon/version resource");
        }
    }
}

fn parse_version(version: &str) -> [u16; 4] {
    let mut parts = [0u16; 4];
    for (slot, part) in parts.iter_mut().zip(version.split('.')) {
        let digits: String = part.chars().take_while(|c| c.is_ascii_digit()).collect();
        *slot = digits.parse().unwrap_or(0);
    }
    parts
}

fn find_rc() -> Option<PathBuf> {
    if let Ok(output) = Command::new("where").arg("rc.exe").output()
        && output.status.success()
    {
        let text = String::from_utf8_lossy(&output.stdout);
        if let Some(first) = text.lines().next().map(str::trim).filter(|s| !s.is_empty()) {
            let path = PathBuf::from(first);
            if path.is_file() {
                return Some(path);
            }
        }
    }
    let kits = PathBuf::from(r"C:\Program Files (x86)\Windows Kits\10\bin");
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(&kits)
        .map(|entries| {
            entries
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| path.is_dir())
                .collect()
        })
        .unwrap_or_default();
    dirs.sort();
    for dir in dirs.iter().rev() {
        let candidate = dir.join("x64").join("rc.exe");
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

/// Header directories matching the SDK version `rc.exe` came from, so
/// `#include <windows.h>` resolves on machines where `INCLUDE` is unset
/// (GitHub's Windows runners included).
fn sdk_include_dirs(rc: &Path) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    // rc path looks like ...\Windows Kits\10\bin\<version>\x64\rc.exe
    let mut components: Vec<String> = rc
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    if let Some(pos) = components
        .iter()
        .rposition(|c| c.eq_ignore_ascii_case("bin"))
    {
        if let Some(version) = components.get(pos + 1).cloned() {
            components.truncate(pos);
            let kits_root = components.join("\\");
            for sub in ["um", "shared"] {
                let include = PathBuf::from(&kits_root)
                    .join("include")
                    .join(&version)
                    .join(sub);
                if include.is_dir() {
                    dirs.push(include);
                }
            }
        }
    }
    dirs
}
