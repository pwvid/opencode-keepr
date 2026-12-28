//! Named Windows mutexes that keep one process per role.

#[cfg(windows)]
mod imp {
    use std::ffi::c_void;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateMutexW(
            attributes: *const c_void,
            initial_owner: i32,
            name: *const u16,
        ) -> *mut c_void;
        fn OpenMutexW(desired_access: u32, inherit_handle: i32, name: *const u16) -> *mut c_void;
        fn CloseHandle(handle: *mut c_void) -> i32;
        fn GetLastError() -> u32;
    }

    const ERROR_ALREADY_EXISTS: u32 = 183;
    const SYNCHRONIZE: u32 = 0x0010_0000;

    /// `OUC_MUTEX_SUFFIX` keeps an isolated test or a side-by-side install from
    /// colliding with the live workers. Unset, the production names are used.
    fn full_name(name: &str) -> String {
        match std::env::var("OUC_MUTEX_SUFFIX") {
            Ok(suffix) if !suffix.is_empty() => format!("{name}-{suffix}"),
            _ => name.to_string(),
        }
    }

    pub struct NamedMutex {
        handle: *mut c_void,
    }

    // SAFETY: the handle is owned by this struct and only used by Drop.
    unsafe impl Send for NamedMutex {}

    impl NamedMutex {
        /// Returns `None` when another process (or worker) already holds the mutex.
        /// `Global\` (not `Local\`) so a worker started by the sign-in task in
        /// another session still collides with the GUI-started one: with
        /// `Local\` each session has its own namespace and both copies run,
        /// double-binding the proxy port and double-repairing WARP.
        pub fn acquire(name: &str) -> Option<Self> {
            let wide: Vec<u16> = format!("Global\\{}\0", full_name(name))
                .encode_utf16()
                .collect();
            // SAFETY: the name is NUL-terminated and outlives the call; the returned
            // handle is checked before use and released in Drop.
            unsafe {
                let handle = CreateMutexW(std::ptr::null(), 0, wide.as_ptr());
                if handle.is_null() {
                    return None;
                }
                if GetLastError() == ERROR_ALREADY_EXISTS {
                    let _ = CloseHandle(handle);
                    return None;
                }
                Some(Self { handle })
            }
        }
    }

    impl Drop for NamedMutex {
        fn drop(&mut self) {
            // SAFETY: `handle` was returned by CreateMutexW and is closed once.
            unsafe {
                let _ = CloseHandle(self.handle);
            }
        }
    }

    /// Probe whether any process currently holds `Global\<name>`.
    pub fn is_held(name: &str) -> bool {
        let wide: Vec<u16> = format!("Global\\{}\0", full_name(name))
            .encode_utf16()
            .collect();
        // SAFETY: the name is NUL-terminated and outlives the call; the returned
        // handle is closed immediately.
        unsafe {
            let handle = OpenMutexW(SYNCHRONIZE, 0, wide.as_ptr());
            if handle.is_null() {
                return false;
            }
            let _ = CloseHandle(handle);
            true
        }
    }
}

#[cfg(windows)]
pub use imp::{NamedMutex, is_held};

#[cfg(not(windows))]
pub struct NamedMutex;

#[cfg(not(windows))]
impl NamedMutex {
    pub fn acquire(_name: &str) -> Option<Self> {
        Some(Self)
    }
}

#[cfg(not(windows))]
pub fn is_held(_name: &str) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process;

    #[test]
    fn named_mutex_round_trip() {
        let name = format!("opencode-keepr-test-{}", process::id());
        assert!(!is_held(&name));
        let guard = NamedMutex::acquire(&name).expect("mutex should be free");
        assert!(is_held(&name));
        drop(guard);
        assert!(!is_held(&name));
    }
}
