//! Native tray icon, menu and tooltip (no WebView).
//!
//! The icon is registered by window+id identity, without a GUID: on
//! systems where Explorer has GUID-keyed icons persisted as hidden, a
//! GUID-registered icon never appears in the tray overflow, while a
//! window-identity icon shows up normally (verified on such a machine).

use muda::{Menu, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};

pub enum UiEvent {
    Menu(muda::MenuId),
    Tray(tray_icon::TrayIconEvent),
    Notice(String),
    NoticeError(String),
    SetupDone(String),
    Diagnostics(String),
    HopDone(String),
    UpdateFound(crate::core::update::UpdateInfo),
    UpdateDownloaded(String),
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
        let update = MenuItem::with_id("update", "Check for updates", true, None);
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
            &update,
            &sep_c,
            &quit,
        ])?;

        let icon = TrayIconBuilder::new()
            .with_menu(Box::new(menu.clone()))
            .with_tooltip(tooltip(false, None, false))
            .with_icon(icon)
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

    /// Balloon notifications need a GUID identity to address the icon;
    /// this app registers by window+id instead (see module docs), and
    /// `tray-icon` exposes no balloon API, so this is currently a no-op.
    /// Call sites are kept so a future GUID-backed implementation can
    /// light them back up.
    pub fn notify(&self, _title: &str, _body: &str) -> bool {
        false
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
