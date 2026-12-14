//! Native tray icon, menu, tooltip and Windows notifications (no WebView).

use muda::{Menu, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};

/// Fixed identity so the shell keeps the user's "always show" choice across
/// updates. The same value is stamped on balloon notifications.
const TRAY_GUID: u128 = 0x6b65_6570_722d_4f50_454e_434f_4445_0001;

pub enum UiEvent {
    Menu(muda::MenuId),
    Tray(tray_icon::TrayIconEvent),
    Notice(String),
    SetupDone(String),
    Diagnostics(String),
    HopDone(String),
}

pub struct Tray {
    icon: TrayIcon,
    _menu: Menu,
    toggle: MenuItem,
}

impl Tray {
    pub fn new(icon: Icon) -> anyhow::Result<Self> {
        let show = MenuItem::with_id("show", "Open opencode-keepr", true, None);
        let setup = MenuItem::with_id("setup", "Setup", true, None);
        let troubleshoot = MenuItem::with_id("troubleshoot", "Troubleshoot", true, None);
        let toggle = MenuItem::with_id("toggle", "Turn protection off", true, None);
        let hop = MenuItem::with_id("hop", "Get a new IP", true, None);
        let logs = MenuItem::with_id("logs", "Open logs", true, None);
        let quit = MenuItem::with_id("quit", "Quit", true, None);
        let sep_a = PredefinedMenuItem::separator();
        let sep_b = PredefinedMenuItem::separator();
        let sep_c = PredefinedMenuItem::separator();

        let menu = Menu::new();
        menu.append_items(&[
            &show,
            &sep_a,
            &setup,
            &troubleshoot,
            &sep_b,
            &toggle,
            &hop,
            &logs,
            &sep_c,
            &quit,
        ])?;

        let icon = TrayIconBuilder::new()
            .with_menu(Box::new(menu.clone()))
            .with_tooltip(tooltip(false, None, false))
            .with_icon(icon)
            .with_guid(TRAY_GUID)
            .with_menu_on_left_click(false)
            .build()?;

        Ok(Self {
            icon,
            _menu: menu,
            toggle,
        })
    }

    pub fn set_state(&self, off: bool, ip: Option<&str>, fixing: bool) {
        let text = if off {
            "Turn protection on"
        } else {
            "Turn protection off"
        };
        if self.toggle.text() != text {
            self.toggle.set_text(text);
        }
        let want = tooltip(off, ip, fixing);
        let _ = self.icon.set_tooltip(Some(want));
    }

    /// Show a Windows balloon. `tray-icon` has no notification API, so this uses
    /// the same fixed GUID the icon was registered with.
    pub fn notify(&self, title: &str, body: &str) -> bool {
        #[cfg(windows)]
        {
            use windows::Win32::UI::Shell::{
                NIF_GUID, NIF_INFO, NIIF_INFO, NIM_MODIFY, NOTIFYICONDATAW, Shell_NotifyIconW,
            };
            use windows::core::GUID;

            let mut data = NOTIFYICONDATAW {
                cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
                uFlags: NIF_INFO | NIF_GUID,
                guidItem: GUID::from_u128(TRAY_GUID),
                dwInfoFlags: NIIF_INFO,
                ..Default::default()
            };
            copy_wide(&mut data.szInfoTitle, title);
            copy_wide(&mut data.szInfo, body);
            // SAFETY: `data` is a complete NOTIFYICONDATAW for this call.
            unsafe { Shell_NotifyIconW(NIM_MODIFY, &data).as_bool() }
        }
        #[cfg(not(windows))]
        {
            let _ = (title, body);
            false
        }
    }
}

pub fn tooltip(off: bool, ip: Option<&str>, fixing: bool) -> String {
    if off {
        return "opencode-keepr · off".into();
    }
    if fixing {
        return "opencode-keepr · fixing the limit…".into();
    }
    match ip.map(str::trim).filter(|ip| !ip.is_empty()) {
        Some(ip) => format!("opencode-keepr · protected · {ip}"),
        None => "opencode-keepr · waiting for WARP".into(),
    }
}

#[cfg(windows)]
fn copy_wide(dst: &mut [u16], text: &str) {
    let limit = dst.len().saturating_sub(1);
    for (slot, ch) in dst.iter_mut().zip(text.encode_utf16().take(limit)) {
        *slot = ch;
    }
}

#[cfg(test)]
mod tests {
    use super::tooltip;

    #[test]
    fn tooltip_reports_off_protected_and_fixing() {
        assert_eq!(
            tooltip(true, Some("2606:4700:110:0::/64"), false),
            "opencode-keepr · off"
        );
        assert_eq!(
            tooltip(false, Some("2606:4700:110:0::/64"), false),
            "opencode-keepr · protected · 2606:4700:110:0::/64"
        );
        assert_eq!(
            tooltip(false, None, true),
            "opencode-keepr · fixing the limit…"
        );
        assert_eq!(
            tooltip(false, None, false),
            "opencode-keepr · waiting for WARP"
        );
    }
}
