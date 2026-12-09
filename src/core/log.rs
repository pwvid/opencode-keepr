//! Timestamped append-only logs in the standard layout.
//!
//! Keeps a single `.1` backup once a log passes 1 MiB, like `append_log` did.

use std::path::Path;

const MAX_BYTES: u64 = 1_048_576;

pub fn append(path: &Path, message: impl AsRef<str>) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(meta) = std::fs::metadata(path)
        && meta.len() > MAX_BYTES
    {
        let backup = path.with_extension(format!(
            "{}.1",
            path.extension().and_then(|e| e.to_str()).unwrap_or("log")
        ));
        let _ = std::fs::remove_file(&backup);
        let _ = std::fs::rename(path, &backup);
    }

    let stamp = timestamp();
    let line = format!("{stamp} {}\n", message.as_ref());
    use std::io::Write;
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = file.write_all(line.as_bytes());
    }
}

fn timestamp() -> String {
    // Same shape as time.strftime("%m-%d %H:%M:%S"), in local time.
    #[cfg(windows)]
    {
        use windows::Win32::System::SystemInformation::GetLocalTime;
        // SAFETY: GetLocalTime fills the returned SYSTEMTIME and has no other contract.
        let time = unsafe { GetLocalTime() };
        format!(
            "{:02}-{:02} {:02}:{:02}:{:02}",
            time.wMonth, time.wDay, time.wHour, time.wMinute, time.wSecond
        )
    }
    #[cfg(not(windows))]
    {
        String::from("--")
    }
}
