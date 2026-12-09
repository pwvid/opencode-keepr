//! Console output for the CLI modes of a GUI-subsystem binary.
//!
//! Release builds are linked as `windows` (no console). For `--doctor`, `--hop`,
//! `--lane`, `--version` and `--help` we write to the existing stdout when there
//! is one, otherwise attach to the parent terminal (or create one) and write
//! through `CONOUT$`.

use std::io::Write;

enum Sink {
    Stdout,
    File(std::fs::File),
    None,
}

pub struct Console {
    sink: Sink,
}

impl Console {
    pub fn open() -> Self {
        #[cfg(windows)]
        {
            if stdout_is_valid() {
                return Self { sink: Sink::Stdout };
            }

            // SAFETY: both calls take no pointers and only change console attachment.
            unsafe {
                use windows::Win32::System::Console::{
                    ATTACH_PARENT_PROCESS, AllocConsole, AttachConsole,
                };
                if AttachConsole(ATTACH_PARENT_PROCESS).is_err() {
                    let _ = AllocConsole();
                }
            }

            match std::fs::OpenOptions::new().write(true).open("CONOUT$") {
                Ok(file) => Self {
                    sink: Sink::File(file),
                },
                Err(_) => Self { sink: Sink::None },
            }
        }
        #[cfg(not(windows))]
        {
            Self { sink: Sink::Stdout }
        }
    }

    pub fn line(&mut self, text: impl AsRef<str>) {
        match &mut self.sink {
            Sink::Stdout => {
                let _ = writeln!(std::io::stdout(), "{}", text.as_ref());
                let _ = std::io::stdout().flush();
            }
            Sink::File(file) => {
                let _ = writeln!(file, "{}", text.as_ref());
                let _ = file.flush();
            }
            Sink::None => {}
        }
    }
}

#[cfg(windows)]
fn stdout_is_valid() -> bool {
    use windows::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows::Win32::System::Console::{GetStdHandle, STD_OUTPUT_HANDLE};

    // SAFETY: GetStdHandle only reads the process standard handle table.
    unsafe {
        match GetStdHandle(STD_OUTPUT_HANDLE) {
            Ok(handle) => !handle.is_invalid() && handle != INVALID_HANDLE_VALUE,
            Err(_) => false,
        }
    }
}
