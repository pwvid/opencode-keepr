//! egui shell: Status, Protection, Setup, Troubleshoot, Logs and Settings in a
//! flat monochrome window with one brand accent.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use egui::{
    Align, Align2, Color32, CornerRadius, FontId, Layout, Margin, RichText, Sense, Stroke,
    StrokeKind, vec2,
};
use serde_json::Value;

use crate::core::settings::{self, Settings};
use crate::core::state::GuardState;
use crate::core::{auto_resume, log, opencode, paths, pause, service, update};
use crate::desktop_brand;
use crate::monitor::{Monitor, Snapshot};
use crate::setup;
use crate::theme::{
    self, ACCENT, AMBER, BG, BORDER, DIM, GRAY, GREEN, MUTED, PANEL, PANEL_2, RED, TEXT,
};
use crate::tray::{Tray, UiEvent};
use crate::warp;
use crate::workers;

const VERSION: &str = env!("CARGO_PKG_VERSION");
const ICON_PNG: &[u8] = include_bytes!("../assets/opencode-keepr.png");

pub fn run() -> eframe::Result {
    let icon = decode_icon(256)
        .map(|(rgba, width, height)| egui::IconData {
            rgba,
            width,
            height,
        })
        .unwrap_or_default();

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("opencode-keepr")
            .with_inner_size([980.0, 680.0])
            .with_min_inner_size([800.0, 520.0])
            .with_icon(icon),
        centered: true,
        ..Default::default()
    };

    eframe::run_native(
        "opencode-keepr",
        options,
        Box::new(|cc| Ok(Box::new(KeeprApp::new(cc)))),
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Status,
    Protection,
    Setup,
    Troubleshoot,
    Logs,
    Settings,
}

impl Tab {
    const ALL: [Tab; 6] = [
        Tab::Status,
        Tab::Protection,
        Tab::Setup,
        Tab::Troubleshoot,
        Tab::Logs,
        Tab::Settings,
    ];

    fn label(self) -> &'static str {
        match self {
            Tab::Status => "Status",
            Tab::Protection => "Protection",
            Tab::Setup => "Setup",
            Tab::Troubleshoot => "Troubleshoot",
            Tab::Logs => "Logs",
            Tab::Settings => "Settings",
        }
    }

    fn subtitle(self) -> &'static str {
        match self {
            Tab::Status => "What opencode-keepr is doing right now",
            Tab::Protection => "How OpenCode leaves this computer",
            Tab::Setup => "Install, wire and repair this copy",
            Tab::Troubleshoot => "Find out why something is not working",
            Tab::Logs => "The exact words the workers wrote",
            Tab::Settings => "Window, Desktop branding and About",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LogKind {
    Keeper,
    Guard,
    OpenCode,
}

impl LogKind {
    const ALL: [LogKind; 3] = [LogKind::Keeper, LogKind::Guard, LogKind::OpenCode];

    fn label(self) -> &'static str {
        match self {
            LogKind::Keeper => "Protection",
            LogKind::Guard => "Guard",
            LogKind::OpenCode => "OpenCode",
        }
    }

    fn path(self) -> PathBuf {
        match self {
            LogKind::Keeper => paths::Paths::keeper_log(),
            LogKind::Guard => paths::Paths::guard_log(),
            LogKind::OpenCode => paths::Paths::opencode_log(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum NoticeLevel {
    Info,
    Error,
}

impl NoticeLevel {
    fn ttl(self) -> Duration {
        match self {
            NoticeLevel::Info => Duration::from_secs(6),
            NoticeLevel::Error => Duration::from_secs(15),
        }
    }

    fn color(self) -> Color32 {
        match self {
            NoticeLevel::Info => MUTED,
            NoticeLevel::Error => RED,
        }
    }
}

fn notice_expired(level: NoticeLevel, elapsed: Duration) -> bool {
    elapsed >= level.ttl()
}

struct KeeprApp {
    tab: Tab,
    snapshot: Snapshot,
    monitor: Monitor,
    events: Receiver<UiEvent>,
    events_tx: mpsc::Sender<UiEvent>,
    ctx: egui::Context,
    tray: Option<Tray>,
    allow_close: bool,
    notice: Option<(String, Instant, NoticeLevel)>,
    log_kind: LogKind,
    log_text: String,
    log_refreshed: Instant,
    hop_running: bool,
    backend_stop_running: bool,
    setup_running: bool,
    update_info: Option<update::UpdateInfo>,
    update_busy: bool,
    fallback_text: String,
    last_ip: Option<String>,
    checks: Vec<setup::Check>,
    checks_at: Option<Instant>,
    checks_rx: Option<Receiver<Vec<setup::Check>>>,
}

impl KeeprApp {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        theme::apply(&cc.egui_ctx);
        apply_dark_titlebar(cc);

        let (tx, events) = mpsc::channel();
        let tray = match make_tray() {
            Ok(tray) => {
                register_tray_handlers(&tx, &cc.egui_ctx);
                Some(tray)
            }
            Err(err) => {
                // Not fatal: the window still works, it just cannot hide
                // to the tray. Record it so the cause is diagnosable.
                log::append(
                    &paths::Paths::keeper_log(),
                    format!("GUI: tray icon unavailable at startup: {err}"),
                );
                None
            }
        };

        if !paths::Paths::off_file().is_file() {
            std::thread::spawn(|| {
                if workers::runs_from_install() {
                    workers::sync_autostart_setting();
                }
                let keeper = workers::ensure_started(workers::KEEPER);
                let _ = workers::ensure_started(workers::GUARD);
                if keeper && !service::is_wired() {
                    let _ = service::wire(true);
                }
            });
        }

        update::clear_stale_lock();
        if Settings::load().boolean(settings::keys::AUTO_UPDATE) {
            let tx = tx.clone();
            let ctx = cc.egui_ctx.clone();
            std::thread::spawn(move || {
                if let Ok(Some(info)) = update::check_latest() {
                    let _ = tx.send(UiEvent::UpdateFound(info));
                    ctx.request_repaint();
                }
            });
        }

        Self {
            tab: Tab::Status,
            snapshot: Snapshot::default(),
            monitor: Monitor::start(cc.egui_ctx.clone()),
            events,
            events_tx: tx,
            ctx: cc.egui_ctx.clone(),
            tray,
            allow_close: false,
            notice: None,
            log_kind: LogKind::Keeper,
            log_text: String::new(),
            log_refreshed: Instant::now(),
            hop_running: false,
            backend_stop_running: false,
            setup_running: false,
            update_info: None,
            update_busy: false,
            fallback_text: Settings::load().text(settings::keys::FALLBACK_MODEL),
            last_ip: None,
            checks: Vec::new(),
            checks_at: None,
            checks_rx: None,
        }
    }

    fn drain_events(&mut self, ctx: &egui::Context) {
        while let Ok(event) = self.events.try_recv() {
            match event {
                UiEvent::Menu(id) => match id.0.as_str() {
                    "show" => show_window(ctx),
                    "toggle" => {
                        let turn_on = self.snapshot.off;
                        self.set_protection(turn_on);
                    }
                    "hop" => self.hop(),
                    "logs" => {
                        self.tab = Tab::Logs;
                        self.reload_log();
                        show_window(ctx);
                    }
                    "setup" => {
                        self.tab = Tab::Setup;
                        self.refresh_checks(true);
                        show_window(ctx);
                    }
                    "troubleshoot" => {
                        self.tab = Tab::Troubleshoot;
                        self.refresh_checks(true);
                        show_window(ctx);
                    }
                    "update" => {
                        self.tab = Tab::Settings;
                        show_window(ctx);
                        self.check_for_updates();
                    }
                    "quit" => {
                        self.allow_close = true;
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                    _ => {}
                },
                UiEvent::Tray(tray_icon::TrayIconEvent::Click {
                    button: tray_icon::MouseButton::Left,
                    button_state: tray_icon::MouseButtonState::Up,
                    ..
                }) => show_window(ctx),
                UiEvent::Tray(_) => {}
                UiEvent::SetupDone(text) => {
                    self.setup_running = false;
                    self.notice(text);
                }
                UiEvent::Notice(text) => {
                    self.update_busy = false;
                    self.backend_stop_running = false;
                    self.notice(text);
                }
                UiEvent::NoticeError(text) => {
                    self.update_busy = false;
                    self.backend_stop_running = false;
                    self.setup_running = false;
                    self.hop_running = false;
                    self.notice_error(text);
                }
                UiEvent::UpdateFound(info) => {
                    self.update_busy = false;
                    if self
                        .snapshot
                        .settings
                        .boolean(settings::keys::NOTIFY_UPDATES)
                    {
                        self.notice(format!(
                            "opencode-keepr {} is available. Open Settings > About to install it.",
                            info.version
                        ));
                    }
                    self.update_info = Some(info);
                }
                UiEvent::UpdateDownloaded(path_text) => {
                    self.update_busy = false;
                    let dest = if workers::runs_from_install() {
                        setup::installed_exe()
                    } else {
                        std::env::current_exe().unwrap_or_default()
                    };
                    match update::apply_update(Path::new(&path_text), &dest) {
                        Ok(()) => {
                            let version = self
                                .update_info
                                .as_ref()
                                .map(|info| info.version.clone())
                                .unwrap_or_else(|| "the new version".to_string());
                            self.notice(format!(
                                "Updating to opencode-keepr {version}; the app will close and reopen with the new version."
                            ));
                            self.allow_close = true;
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                        Err(err) => {
                            update::clear_updating();
                            self.notice_error(format!("Could not stage the update: {err}"));
                        }
                    }
                }
                UiEvent::Diagnostics(text) => {
                    ctx.copy_text(text);
                    self.notice(
                        "Diagnostics copied to the clipboard and saved to the data folder.",
                    );
                }
                UiEvent::HopDone(text) => {
                    self.hop_running = false;
                    self.notice(text);
                }
            }
        }
    }

    fn handle_close(&mut self, ctx: &egui::Context) {
        if !ctx.input(|i| i.viewport().close_requested())
            || self.allow_close
            || !self
                .snapshot
                .settings
                .boolean(settings::keys::CLOSE_TO_TRAY)
        {
            return;
        }
        // Tray creation can fail at startup (rare, but then closing would
        // quit the app outright). Retry once here, before deciding.
        if self.tray.is_none() {
            match make_tray() {
                Ok(tray) => {
                    register_tray_handlers(&self.events_tx, ctx);
                    self.tray = Some(tray);
                    log::append(
                        &paths::Paths::keeper_log(),
                        "GUI: tray icon created on close retry",
                    );
                }
                Err(err) => {
                    log::append(
                        &paths::Paths::keeper_log(),
                        format!("GUI: tray icon unavailable on close: {err}"),
                    );
                    return;
                }
            }
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
    }

    fn set_protection(&mut self, on: bool) {
        let was_on = if on { workers::was_on() } else { Vec::new() };
        let result = set_protection_files(on);
        match result {
            Ok(()) => {
                self.snapshot.off = !on;
                if on {
                    self.notice("Protection is on. Starting background protection…");
                    let tx = self.events_tx.clone();
                    let ctx = self.ctx.clone();
                    std::thread::spawn(move || {
                        workers::restore(&was_on);
                        if !workers::is_running(workers::KEEPER) {
                            log::append(
                                &paths::Paths::keeper_log(),
                                "GUI: background protection did not start after turning protection on",
                            );
                            let _ = tx.send(UiEvent::NoticeError(
                                "Protection is on, but background protection did not start. Open the logs."
                                    .into(),
                            ));
                            ctx.request_repaint();
                            return;
                        }
                        let port = paths::service_proxy_port();
                        let mut listening = false;
                        for _ in 0..20 {
                            if paths::port_in_use(port) {
                                listening = true;
                                break;
                            }
                            std::thread::sleep(Duration::from_millis(400));
                        }
                        if !listening {
                            log::append(
                                &paths::Paths::keeper_log(),
                                "GUI: background proxy port did not open; leaving OpenCode on its normal connection",
                            );
                            let _ = tx.send(UiEvent::NoticeError(
                                "The background proxy couldn't start, so OpenCode was left on its normal \
                                 connection. Check the logs."
                                    .into(),
                            ));
                            ctx.request_repaint();
                            return;
                        }
                        if let Err(err) = service::wire(true) {
                            let _ = tx.send(UiEvent::NoticeError(format!(
                                "Protection is on, but OpenCode Desktop wasn't wired to the proxy: {err}"
                            )));
                            ctx.request_repaint();
                        }
                    });
                } else {
                    self.notice("Protection is off. OpenCode uses your normal connection.");
                    let tx = self.events_tx.clone();
                    let ctx = self.ctx.clone();
                    std::thread::spawn(move || {
                        if service::is_wired()
                            && let Err(err) = service::wire(false)
                        {
                            let _ = tx.send(UiEvent::NoticeError(format!(
                                "Protection is off, but OpenCode Desktop wasn't unwired: {err}"
                            )));
                            ctx.request_repaint();
                        }
                        let keeper_stopped =
                            workers::wait_stopped(workers::KEEPER, Duration::from_secs(6));
                        let guard_stopped =
                            workers::wait_stopped(workers::GUARD, Duration::from_secs(2));
                        if !keeper_stopped || !guard_stopped {
                            let _ = tx.send(UiEvent::NoticeError(
                                "Protection is off, but the old background process is still shutting down."
                                    .into(),
                            ));
                            ctx.request_repaint();
                        }
                    });
                }
            }
            Err(err) => self.notice_error(format!("Could not change protection: {err}")),
        }
    }

    fn hop(&mut self) {
        if self.snapshot.off {
            self.notice("Turn on opencode-keepr before changing IP.");
            return;
        }
        if update::is_updating() {
            self.notice("opencode-keepr is updating; wait for it to finish.");
            return;
        }
        if self.setup_running {
            self.notice("Wait for Install / Repair to finish first.");
            return;
        }
        if self.hop_running {
            self.notice("Another IP change or setup action is already running.");
            return;
        }
        let psiphon_mode = crate::core::egress::load().is_psiphon();
        if !psiphon_mode && warp::find_warp_cli().is_none() {
            self.notice_error("Cloudflare WARP isn't installed (warp-cli.exe not found).");
            return;
        }
        if crate::core::pacing::next_address_at("warp", paths::unix_now() as i64) > 0 {
            self.notice(crate::core::pacing::busy_message());
            return;
        }

        let scope = self.snapshot.scope.clone();
        pause::pause_for(180, "avatar-ui-hop");
        self.hop_running = true;
        self.notice(if psiphon_mode {
            "Getting a new Psiphon address…"
        } else {
            "Getting a new WARP address…"
        });

        let tx = self.events_tx.clone();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let old = if psiphon_mode {
                crate::core::psiphon::exit_ip().unwrap_or_default()
            } else {
                warp::egress_ip(&scope, 8)
                    .or_else(|| warp::local_v6().map(|addr| addr.to_string()))
                    .unwrap_or_default()
            };
            let result = if psiphon_mode {
                // Surface the exact reason (no core, didn't connect in 60 s,
                // app owns the exit) instead of a generic failure.
                match crate::core::psiphon::rotate() {
                    Ok(ip) => Some(ip),
                    Err(err) => {
                        log::append(
                            &paths::Paths::keeper_log(),
                            format!("GUI psiphon hop failed: {err}"),
                        );
                        None
                    }
                }
            } else {
                warp::hop_once(&scope, 5)
            };
            pause::clear();
            let failed = result.is_none();
            let text = match result {
                Some(ip) => {
                    // Keep the guard's counter and the proxy's edge re-roll in step
                    // with a manual hop.
                    let mut state = GuardState::load();
                    state.hops += 1;
                    state.last_hop = paths::unix_now() as i64;
                    state.current = ip.clone();
                    state.save();
                    let override_file = paths::Paths::lane_dir().join("edge_override.txt");
                    let auto = std::fs::read_to_string(&override_file)
                        .map(|text| text.trim().eq_ignore_ascii_case("auto"))
                        .unwrap_or(true);
                    if auto {
                        let _ = std::fs::write(
                            paths::Paths::lane_dir().join("edge_reroll"),
                            paths::unix_now().to_string(),
                        );
                    }
                    format!("New IP: {} -> {}", prefix_or(&old), prefix_or(&ip))
                }
                None => {
                    "Couldn't get a new IP. opencode-keepr will try again by itself.".to_string()
                }
            };
            log::append(&paths::Paths::keeper_log(), format!("GUI: {text}"));
            let _ = tx.send(if failed {
                UiEvent::NoticeError(text)
            } else {
                UiEvent::HopDone(text)
            });
            ctx.request_repaint();
        });
    }

    /// Ask the guard to end its rotation pause now; it checks the file every 10 s.
    fn kick_guard(&mut self) {
        if self.snapshot.off {
            self.notice("Turn on opencode-keepr before changing IP.");
            return;
        }
        let _ = std::fs::write(paths::Paths::guard_kick(), paths::unix_now().to_string());
        self.notice(
            "opencode-keepr is trying a new address now. The chat continues by itself if it works.",
        );
    }

    /// The "Send again" button for chats whose `continue` never arrived.
    fn resend_continues(&mut self) {
        if self.snapshot.off {
            self.notice("Turn on opencode-keepr before continuing chats.");
            return;
        }
        self.notice("Sending 'continue' again…");
        let tx = self.events_tx.clone();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let (sent, note) = auto_resume::resend_failed();
            let text = if sent > 0 {
                "Request started. Check your chat in OpenCode.".to_string()
            } else if note.trim().is_empty() || note == "nothing to resend" {
                "Couldn't send it. Type 'continue' in the chat yourself.".to_string()
            } else {
                format!("Couldn't send it. Type 'continue' in the chat yourself. ({note})")
            };
            let _ = tx.send(if sent > 0 {
                UiEvent::Notice(text)
            } else {
                UiEvent::NoticeError(text)
            });
            ctx.request_repaint();
        });
    }

    fn launch_desktop(&mut self) {
        if self.setup_running || self.hop_running || update::is_updating() {
            self.notice("Wait for the current action to finish first.");
            return;
        }
        let protected = !self.snapshot.off;
        self.notice(if protected {
            "Opening OpenCode Desktop through WARP…"
        } else {
            "Opening OpenCode Desktop on your normal connection…"
        });
        let tx = self.events_tx.clone();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let (text, failed) = if let Err(err) = desktop_brand::validate_install() {
                (err, true)
            } else if protected && warp::find_warp_cli().is_none() {
                (
                    "Cloudflare WARP isn't installed (warp-cli.exe not found), so Desktop was not opened protected."
                        .to_string(),
                    true,
                )
            } else {
                match opencode::launch_desktop() {
                    Ok(()) if protected => (
                        "OpenCode Desktop is opening. It was started with the local proxy."
                            .to_string(),
                        false,
                    ),
                    Ok(()) => (
                        "OpenCode Desktop is opening on your normal connection.".to_string(),
                        false,
                    ),
                    Err(err) => (err, true),
                }
            };
            let _ = tx.send(if failed {
                UiEvent::NoticeError(text)
            } else {
                UiEvent::Notice(text)
            });
            ctx.request_repaint();
        });
    }

    fn launch_cli(&mut self) {
        if self.setup_running || self.hop_running || update::is_updating() {
            self.notice("Wait for the current action to finish first.");
            return;
        }
        self.notice("Opening a terminal with OpenCode through the shim…");
        let tx = self.events_tx.clone();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let event = match opencode::launch_cli() {
                Ok(()) => UiEvent::Notice("The OpenCode terminal is open.".to_string()),
                Err(err) => UiEvent::NoticeError(err),
            };
            let _ = tx.send(event);
            ctx.request_repaint();
        });
    }

    fn stop_backend(&mut self) {
        if self.backend_stop_running {
            self.notice("Already stopping the OpenCode backend…");
            return;
        }
        if self.setup_running || self.hop_running || update::is_updating() {
            self.notice("Wait for the current action to finish first.");
            return;
        }
        self.backend_stop_running = true;
        self.notice("Stopping the OpenCode backend…");
        let tx = self.events_tx.clone();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let event = match service::stop_backend() {
                Ok(message) => UiEvent::Notice(message),
                Err(err) => {
                    UiEvent::NoticeError(format!("Couldn't stop the OpenCode backend: {err}"))
                }
            };
            let _ = tx.send(event);
            ctx.request_repaint();
        });
    }

    fn check_for_updates(&mut self) {
        if self.update_busy {
            self.notice("An update check or download is already running.");
            return;
        }
        if update::is_updating() {
            self.notice("opencode-keepr is updating; wait for it to finish.");
            return;
        }
        self.update_busy = true;
        self.notice("Checking for updates…");
        let tx = self.events_tx.clone();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            match update::check_latest() {
                Ok(Some(info)) => {
                    let _ = tx.send(UiEvent::UpdateFound(info));
                }
                Ok(None) => {
                    let _ = tx.send(UiEvent::Notice(format!(
                        "opencode-keepr {} is up to date.",
                        VERSION
                    )));
                }
                Err(err) => {
                    let _ = tx.send(UiEvent::NoticeError(format!("Update check failed: {err}")));
                }
            }
            ctx.request_repaint();
        });
    }

    fn download_and_install_update(&mut self) {
        if self.update_busy {
            self.notice("An update check or download is already running.");
            return;
        }
        let Some(info) = self.update_info.clone() else {
            return;
        };
        self.update_busy = true;
        self.notice(format!("Downloading opencode-keepr {}…", info.version));
        let tx = self.events_tx.clone();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            match update::download_and_verify(&info) {
                Ok(path) => {
                    let _ = tx.send(UiEvent::UpdateDownloaded(
                        path.to_string_lossy().into_owned(),
                    ));
                }
                Err(err) => {
                    update::clear_updating();
                    let _ = tx.send(UiEvent::NoticeError(format!(
                        "Update download failed: {err}"
                    )));
                }
            }
            ctx.request_repaint();
        });
    }

    fn forget_spent(&mut self) {
        let mut state = GuardState::load();
        state.forget_spent();
        state.save();
        self.notice("Spent addresses forgotten. The guard may try them again.");
    }

    fn set_auto_continue(&mut self, on: bool) {
        match auto_resume::set_enabled(on) {
            Ok(()) => {
                self.snapshot.auto_continue = on;
                self.notice(if on {
                    "Auto-continue is on. After a new IP, your chat continues by itself."
                } else {
                    "Auto-continue is off. Chats stay stopped until you type 'continue'."
                });
            }
            Err(err) => self.notice_error(format!("Could not change auto-continue: {err}")),
        }
    }

    fn refresh_checks(&mut self, force: bool) {
        if self.checks_rx.is_some() {
            return;
        }
        if !force
            && self
                .checks_at
                .map(|at| at.elapsed() < Duration::from_secs(20))
                .unwrap_or(false)
        {
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.checks_rx = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(setup::checks());
        });
    }

    fn drain_checks(&mut self) {
        let Some(rx) = &self.checks_rx else {
            return;
        };
        if let Ok(checks) = rx.try_recv() {
            self.checks = checks;
            self.checks_at = Some(Instant::now());
            self.checks_rx = None;
        }
    }

    fn run_fix(&mut self, check: setup::Check) {
        self.notice(format!("Fixing {}…", check.name));
        let tx = self.events_tx.clone();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let event = match setup::fix(&check) {
                Ok(note) => UiEvent::Notice(note),
                Err(err) => UiEvent::NoticeError(format!("{}: {err}", check.name)),
            };
            let _ = tx.send(event);
            ctx.request_repaint();
        });
        self.checks_at = None;
    }

    fn run_fix_all(&mut self) {
        self.notice("Running every available fix…");
        let tx = self.events_tx.clone();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let (fixed, total, notes) = setup::fix_all();
            let text = format!(
                "{fixed} of {total} checks fixed.{}",
                if notes.is_empty() {
                    String::new()
                } else {
                    format!(" {}", notes.join(" · "))
                }
            );
            let _ = tx.send(if fixed < total {
                UiEvent::NoticeError(text)
            } else {
                UiEvent::Notice(text)
            });
            ctx.request_repaint();
        });
        self.checks_at = None;
    }

    fn copy_diagnostics(&mut self) {
        self.notice("Collecting diagnostics…");
        let tx = self.events_tx.clone();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let text = setup::diagnostics();
            let _ = tx.send(UiEvent::Diagnostics(text));
            ctx.request_repaint();
        });
    }

    fn setup_tab(&mut self, ui: &mut egui::Ui) {
        self.refresh_checks(false);
        let checks = self.checks.clone();
        let failing = setup::failed(&checks);

        card(ui, |ui| {
            section_title(ui, "Setup");
            ui.add_space(8.0);
            ui.label(
                RichText::new("Install or repair this copy")
                    .size(16.0)
                    .color(TEXT),
            );
            ui.label(
                RichText::new(
                    "Copies this executable to the data folder, writes the command shims, updates \
                     your user PATH, registers the sign-in tasks and starts background protection.",
                )
                .size(12.0)
                .color(MUTED),
            );
            ui.add_space(16.0);
            ui.horizontal(|ui| {
                if primary_button(ui, "Install / Repair").clicked() {
                    if update::is_updating() {
                        self.notice("opencode-keepr is updating; wait for it to finish.");
                        return;
                    }
                    if self.setup_running {
                        self.notice("Install / Repair is already running.");
                        return;
                    }
                    self.setup_running = true;
                    self.notice("Installing and repairing this copy…");
                    let tx = self.events_tx.clone();
                    let ctx = self.ctx.clone();
                    std::thread::spawn(move || {
                        let event = match setup::install_or_repair() {
                            Ok(note) => UiEvent::SetupDone(note),
                            Err(err) => {
                                UiEvent::NoticeError(format!("Install / Repair failed: {err}"))
                            }
                        };
                        let _ = tx.send(event);
                        ctx.request_repaint();
                    });
                    self.checks_at = None;
                }
                if secondary_button(ui, "Refresh checks").clicked() {
                    self.refresh_checks(true);
                }
                if secondary_button(ui, "Open data folder").clicked() {
                    open_path(&paths::Paths::root());
                }
            });
            ui.add_space(10.0);
            ui.label(
                RichText::new(if checks.is_empty() {
                    "Reading checks…".to_string()
                } else {
                    format!(
                        "{} of {} checks ready",
                        checks.len().saturating_sub(failing),
                        checks.len()
                    )
                })
                .size(11.0)
                .color(DIM),
            );
        });

        ui.add_space(16.0);

        card(ui, |ui| {
            section_title(ui, "Health");
            ui.add_space(8.0);
            if checks.is_empty() {
                ui.label(RichText::new("Checking…").size(12.0).color(MUTED));
            }
            for check in &checks {
                check_row(ui, check);
            }
        });
    }

    fn troubleshoot_tab(&mut self, ui: &mut egui::Ui) {
        self.refresh_checks(false);
        let checks = self.checks.clone();
        let failing: Vec<setup::Check> = checks.iter().filter(|check| !check.ok).cloned().collect();

        card(ui, |ui| {
            section_title(ui, "Troubleshoot");
            ui.add_space(8.0);
            ui.label(
                RichText::new(if failing.is_empty() {
                    "Everything that can be checked is ready."
                } else {
                    "Something needs attention."
                })
                .size(16.0)
                .color(TEXT),
            );
            ui.label(
                RichText::new(
                    "Fix everything only touches opencode-keepr's own files, tasks, shims and the \
                     local proxy. It never kills a foreign program, even when that program owns the port.",
                )
                .size(12.0)
                .color(MUTED),
            );
            ui.add_space(16.0);
            ui.horizontal(|ui| {
                if primary_button(ui, "Fix everything").clicked() {
                    self.run_fix_all();
                }
                if secondary_button(ui, "Copy diagnostics").clicked() {
                    self.copy_diagnostics();
                }
                if secondary_button(ui, "Open logs").clicked() {
                    open_path(&paths::Paths::keeper_dir());
                }
                if secondary_button(ui, "Refresh").clicked() {
                    self.refresh_checks(true);
                }
            });
        });

        ui.add_space(16.0);

        card(ui, |ui| {
            section_title(ui, "Checks");
            ui.add_space(8.0);
            if checks.is_empty() {
                ui.label(RichText::new("Checking…").size(12.0).color(MUTED));
                return;
            }
            for check in &checks {
                ui.horizontal(|ui| {
                    status_dot(ui, if check.ok { GREEN } else { AMBER }, 6.0);
                    ui.vertical(|ui| {
                        ui.label(RichText::new(check.name).size(12.5).color(TEXT));
                        ui.label(RichText::new(&check.detail).size(10.5).color(MUTED));
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if !check.ok && check.fixable && secondary_button(ui, "Fix").clicked() {
                            self.run_fix(check.clone());
                        }
                    });
                });
                ui.add_space(6.0);
            }
        });
    }

    fn notice(&mut self, text: impl Into<String>) {
        self.notice = Some((text.into(), Instant::now(), NoticeLevel::Info));
    }

    fn notice_error(&mut self, text: impl Into<String>) {
        self.notice = Some((text.into(), Instant::now(), NoticeLevel::Error));
    }

    fn reload_log(&mut self) {
        self.log_text = tail(&self.log_kind.path(), 400);
        self.log_refreshed = Instant::now();
    }

    fn overall(&self) -> (Color32, &'static str) {
        if self.snapshot.off {
            (GRAY, "Off")
        } else if !self.snapshot.keeper_alive {
            (RED, "Not running")
        } else if !self.snapshot.warp_connected {
            (AMBER, "Waiting for WARP")
        } else if self.snapshot.guard.pending_count() > 0 || self.snapshot.guard.is_backing_off() {
            (AMBER, "Fixing the limit")
        } else if self.snapshot.failed_continues > 0 {
            (AMBER, "A chat didn't continue")
        } else {
            (GREEN, "Protected · WARP")
        }
    }

    fn headline(&self) -> (Color32, &'static str, &'static str) {
        if self.snapshot.off {
            (
                GRAY,
                "opencode-keepr is off",
                "OpenCode uses your normal connection, with your own IP.",
            )
        } else if !self.snapshot.keeper_alive {
            (
                RED,
                "Protection is not running",
                "Background protection is not writing a heartbeat. Start it to route OpenCode through WARP.",
            )
        } else if !self.snapshot.warp_connected {
            (
                AMBER,
                "Waiting for WARP",
                "Background protection is running, but WARP has not reported a connection yet.",
            )
        } else if self.snapshot.guard.pending_count() > 0 || self.snapshot.guard.is_backing_off() {
            (
                AMBER,
                "Fixing the free limit",
                "Rotating the WARP address and resuming your chat.",
            )
        } else if self.snapshot.failed_continues > 0 {
            (
                AMBER,
                "A 'continue' didn't arrive",
                "OpenCode didn't take the automatic 'continue'. Press Send again, or type 'continue' in the chat.",
            )
        } else {
            (
                GREEN,
                "Everything is working",
                "OpenCode is connected through Cloudflare WARP and rotates automatically when you hit the limit.",
            )
        }
    }

    fn connection_label(&self) -> String {
        if self.snapshot.off {
            return "Off".into();
        }
        if self.snapshot.egress_mode == "psiphon" {
            return if self.snapshot.warp_connected {
                "Psiphon · connected".into()
            } else {
                "Psiphon · not connected".into()
            };
        }
        if !self.snapshot.warp_connected {
            return "WARP · not connected".into();
        }
        if self.snapshot.warp_mode.is_empty() {
            "WARP".into()
        } else {
            format!("WARP · {}", self.snapshot.warp_mode)
        }
    }

    /// Egress mode picker shown at the top of Status (and reused nowhere
    /// else): WARP app-only / whole-PC, or Psiphon.
    fn egress_picker(&mut self, ui: &mut egui::Ui) {
        let psiphon = self.snapshot.egress_mode == "psiphon";
        let isolated = self.snapshot.scope != "tun";
        ui.horizontal(|ui| {
            if choice_button(ui, "WARP · App only", !psiphon && isolated).clicked()
                && (psiphon || !isolated)
            {
                self.set_scope("isolated");
            }
            if choice_button(ui, "WARP · Whole PC", !psiphon && !isolated).clicked()
                && (psiphon || isolated)
            {
                self.set_scope("tun");
            }
            if choice_button(ui, "Psiphon", psiphon).clicked() && !psiphon {
                self.set_psiphon();
            }
            ui.label(
                RichText::new(if psiphon {
                    "OpenCode via Psiphon core"
                } else if isolated {
                    "OpenCode only · local SOCKS5"
                } else {
                    "Everything · WARP tunnel"
                })
                .size(11.0)
                .color(DIM),
            );
        });
    }

    fn egress_status_line(&self) -> String {
        if self.snapshot.off {
            return "Protection is off: OpenCode uses your normal connection.".into();
        }
        if self.snapshot.egress_mode == "psiphon" {
            let ip = self
                .snapshot
                .warp_v6
                .as_deref()
                .map(prefix_or)
                .unwrap_or_else(|| "—".into());
            return format!("Psiphon egress: {ip} (region rotation on Get a new IP)");
        }
        if self.snapshot.warp_connected {
            format!("WARP connected · {}", self.connection_label())
        } else {
            "WARP is not connected yet — background protection will keep trying.".into()
        }
    }

    fn rail(&mut self, ui: &mut egui::Ui) {
        // `ui` is the left Panel's content Ui: fixed width, full height,
        // top-down. The Panel frame supplies the fill, margins and border.
        ui.vertical(|ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                ui.label(RichText::new("opencode-").size(18.0).color(TEXT));
                ui.label(RichText::new("keepr").size(18.0).color(ACCENT));
            });
            ui.label(
                RichText::new(format!("v{VERSION} · by latiefahmad"))
                    .size(10.0)
                    .color(DIM),
            );

            ui.add_space(26.0);
            for tab in Tab::ALL {
                if nav_item(ui, tab.label(), self.tab == tab).clicked() {
                    self.tab = tab;
                    if tab == Tab::Logs {
                        self.reload_log();
                    }
                    if matches!(tab, Tab::Setup | Tab::Troubleshoot) {
                        self.refresh_checks(false);
                    }
                }
            }

            // Pin the status block and power button to the bottom with an
            // explicit spacer. A bottom-up layout here collapses to the
            // width of its widest child in this frame, which squeezes the
            // button label to one character per line.
            let block_height = 104.0;
            ui.add_space((ui.available_height() - block_height).max(0.0));
            ui.label(RichText::new("PROTECTION").size(9.5).color(DIM));
            ui.horizontal(|ui| {
                let (color, text) = self.overall();
                status_dot(ui, color, 7.0);
                ui.label(RichText::new(text).size(11.5).color(TEXT));
            });
            ui.add_space(10.0);
            let off = self.snapshot.off;
            let label = if off {
                "Turn protection on"
            } else {
                "Turn protection off"
            };
            let response = if off {
                primary_button_sized(ui, label, ui.available_width())
            } else {
                secondary_button_sized(ui, label, ui.available_width())
            };
            if response.clicked() {
                self.set_protection(off);
            }
        });
    }

    fn page_header(&self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.label(RichText::new(self.tab.label()).size(22.0).color(TEXT));
                ui.label(RichText::new(self.tab.subtitle()).size(12.0).color(MUTED));
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let (color, text) = self.overall();
                egui::Frame::NONE
                    .fill(PANEL_2)
                    .stroke(Stroke::new(1.0, BORDER))
                    .corner_radius(CornerRadius::ZERO)
                    .inner_margin(Margin::symmetric(12, 7))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            status_dot(ui, color, 6.0);
                            ui.label(RichText::new(text).size(11.5).color(TEXT));
                        });
                    });
            });
        });
    }

    fn status_tab(&mut self, ui: &mut egui::Ui) {
        let (dot, title, sub) = self.headline();

        card(ui, |ui| {
            ui.horizontal(|ui| {
                status_dot(ui, dot, 11.0);
                ui.add_space(6.0);
                ui.vertical(|ui| {
                    ui.label(RichText::new(title).size(22.0).color(TEXT));
                    ui.label(RichText::new(sub).size(12.5).color(MUTED));
                });
            });

            ui.add_space(16.0);
            hairline(ui);
            ui.add_space(16.0);

            ui.columns(4, |cols| {
                let hops = self.snapshot.guard.hop_count().to_string();
                let ip = self
                    .snapshot
                    .warp_v6
                    .clone()
                    .map(|addr| prefix_or(&addr))
                    .unwrap_or_else(|| "—".into());
                let work = format!(
                    "{} projects · {} chats",
                    self.snapshot.projects, self.snapshot.sessions
                );
                metric(&mut cols[0], "Protection", &self.connection_label());
                metric(&mut cols[1], "Your IP", &ip);
                metric(&mut cols[2], "New IPs so far", &hops);
                metric(&mut cols[3], "Your work", &work);
            });
        });

        ui.add_space(16.0);

        card(ui, |ui| {
            section_title(ui, "Token usage");
            ui.add_space(8.0);
            let total = self.snapshot.tokens_total;
            let today = self.snapshot.tokens_today;
            let this_ip = self
                .snapshot
                .guard
                .tokens_by_ip
                .get(&self.snapshot.guard.token_ip)
                .copied()
                .unwrap_or(0);
            let show = |n: i64| {
                if n > 0 {
                    fmt_tokens(n)
                } else {
                    "—".to_string()
                }
            };
            ui.columns(3, |cols| {
                metric(&mut cols[0], "Total tokens", &show(total.tokens()));
                metric(&mut cols[1], "Today", &show(today.tokens()));
                metric(&mut cols[2], "On this IP", &show(this_ip));
            });
            ui.add_space(10.0);
            hairline(ui);
            ui.add_space(10.0);
            ui.columns(4, |cols| {
                cols[0].label(RichText::new("").size(10.0).color(DIM));
                cols[1].label(RichText::new("INPUT").size(10.0).color(DIM));
                cols[2].label(RichText::new("OUTPUT").size(10.0).color(DIM));
                cols[3].label(RichText::new("CACHE").size(10.0).color(DIM));
            });
            ui.add_space(6.0);
            breakdown_row(ui, "Today", &today);
            breakdown_row(ui, "All time", &total);
            ui.add_space(2.0);
            ui.label(
                RichText::new(
                    "Reasoning is counted in Input · Cache = read + write, shown separately.",
                )
                .size(10.5)
                .color(DIM),
            );
        });

        if self.snapshot.stuck_chats > 0 && !self.snapshot.off {
            let stuck = self.snapshot.stuck_chats;
            ui.add_space(16.0);
            card(ui, |ui| {
                ui.horizontal(|ui| {
                    status_dot(ui, AMBER, 6.0);
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(format!(
                            "{stuck} chat{} stopped at the free limit",
                            if stuck == 1 { " is" } else { "s are" }
                        ))
                        .size(12.5)
                        .color(TEXT),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if secondary_button_sized(ui, "Try now", 96.0).clicked() {
                            self.kick_guard();
                        }
                    });
                });
            });
        }

        if self.snapshot.failed_continues > 0 && !self.snapshot.off {
            let failed = self.snapshot.failed_continues;
            ui.add_space(16.0);
            card(ui, |ui| {
                ui.horizontal(|ui| {
                    status_dot(ui, AMBER, 6.0);
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(format!(
                            "opencode-keepr couldn't continue {failed} chat{}",
                            if failed == 1 { "" } else { "s" }
                        ))
                        .size(12.5)
                        .color(TEXT),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if secondary_button_sized(ui, "Send again", 96.0).clicked() {
                            self.resend_continues();
                        }
                    });
                });
            });
        }

        ui.add_space(16.0);

        ui.horizontal(|ui| {
            let auto = if self.snapshot.auto_continue {
                "Auto-continue on"
            } else {
                "Auto-continue off"
            };
            chip(ui, auto, self.snapshot.auto_continue);
            ui.add_space(4.0);
            chip(ui, &self.connection_label(), self.snapshot.warp_connected);
        });

        ui.add_space(16.0);

        // Connection: the daily controls first (egress choice, new IP,
        // stop backend), then launch, then the read-only cards below.
        card(ui, |ui| {
            section_title(ui, "Connection");
            ui.add_space(8.0);
            self.egress_picker(ui);
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if primary_button(ui, "Get a new IP").clicked() {
                    self.hop();
                }
                if secondary_button(ui, "Stop OpenCode backend").clicked() {
                    self.stop_backend();
                }
            });
            ui.add_space(6.0);
            ui.label(
                RichText::new(self.egress_status_line())
                    .size(11.0)
                    .color(MUTED),
            );
        });

        ui.add_space(16.0);

        ui.columns(2, |cols| {
            let width = cols[0].available_width();
            if primary_button_sized(&mut cols[0], "Launch Desktop", width).clicked() {
                self.launch_desktop();
            }
            if secondary_button_sized(&mut cols[1], "Launch CLI", width).clicked() {
                self.launch_cli();
            }
        });

        ui.add_space(16.0);

        card(ui, |ui| {
            section_title(ui, "Protection");
            ui.add_space(10.0);

            worker_row(
                ui,
                "Background protection",
                "Keeps OpenCode connected, even with this window closed.",
                self.snapshot.keeper_alive,
                if self.snapshot.keeper_alive {
                    "Running"
                } else {
                    "Not running"
                },
            );
            ui.add_space(6.0);
            hairline(ui);
            ui.add_space(6.0);
            worker_row(
                ui,
                "Auto-rotate on limit",
                "Gets a new IP by itself when you hit the free limit.",
                self.snapshot.guard_alive,
                if self.snapshot.guard_alive {
                    "Ready"
                } else {
                    "Not running"
                },
            );
        });

        ui.add_space(10.0);
        ui.label(
                RichText::new(if self.snapshot.off {
                    "Protection is off. OpenCode keeps working on your normal connection."
                        .to_string()
                } else if self.snapshot.keeper_alive {
                    format!(
                        "Background protection owns 127.0.0.1:{}. OpenCode stays on WARP even with this window closed.",
                        paths::service_proxy_port()
                    )
                } else {
                    "Background protection is not running. Start it from the tray or the Windows task."
                        .to_string()
                })
                .size(10.5)
                .color(DIM),
            );
    }

    fn protection_tab(&mut self, ui: &mut egui::Ui) {
        card(ui, |ui| {
            section_title(ui, "Egress");
            ui.add_space(8.0);
            ui.label(RichText::new("Cloudflare WARP").size(16.0).color(TEXT));
            ui.label(
                RichText::new(
                    "App only sends OpenCode through WARP. Whole PC sends every app on this computer through WARP.",
                )
                .size(12.0)
                .color(MUTED),
            );

            ui.add_space(14.0);
            hairline(ui);
            ui.add_space(16.0);

            ui.columns(3, |cols| {
                let warp_state = if self.snapshot.warp_connected {
                    "Connected"
                } else if self.snapshot.warp_checked {
                    "Disconnected"
                } else {
                    "Checking…"
                };
                let mode = if self.snapshot.warp_mode.is_empty() {
                    "—".to_string()
                } else {
                    self.snapshot.warp_mode.clone()
                };
                let ip = self
                    .snapshot
                    .warp_v6
                    .clone()
                    .map(|addr| prefix_or(&addr))
                    .unwrap_or_else(|| "—".into());
                metric(&mut cols[0], "WARP status", warp_state);
                metric(&mut cols[1], "WARP mode", &mode);
                metric(&mut cols[2], "Egress address", &ip);
            });

            ui.add_space(14.0);
            hairline(ui);
            ui.add_space(16.0);

            ui.horizontal(|ui| {
                ui.label(RichText::new("Egress").size(12.0).color(MUTED));
                ui.add_space(8.0);
                self.egress_picker(ui);
            });

            if let Some(error) = &self.snapshot.warp_error {
                ui.add_space(8.0);
                ui.label(RichText::new(error).size(11.0).color(MUTED));
            }
        });

        ui.add_space(16.0);

        card(ui, |ui| {
            section_title(ui, "Local proxy");
            ui.add_space(8.0);
            let port = paths::service_proxy_port();
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!("127.0.0.1:{port}"))
                        .monospace()
                        .size(15.0)
                        .color(TEXT),
                );
                if secondary_button(ui, "Copy").clicked() {
                    ui.ctx().copy_text(format!("127.0.0.1:{port}"));
                    self.notice("Proxy address copied.");
                }
            });
            ui.label(
                RichText::new(
                    "OpenCode Desktop and the CLI connect here. Background protection owns this port.",
                )
                .size(12.0)
                .color(MUTED),
            );

            let in_use = paths::port_in_use(port);
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                status_dot(ui, if in_use { GREEN } else { RED }, 6.0);
                ui.label(
                    RichText::new(if in_use {
                        "Port is open"
                    } else {
                        "Nothing is listening yet"
                    })
                    .size(11.5)
                    .color(MUTED),
                );
            });
        });

        ui.add_space(16.0);

        card(ui, |ui| {
            section_title(ui, "Spent addresses");
            ui.add_space(8.0);
            let spent = self.snapshot.spent.clone();
            let tokens_by_ip = self.snapshot.guard.tokens_by_ip.clone();
            if spent.is_empty() {
                ui.label(
                    RichText::new("No addresses are spent right now.")
                        .size(12.0)
                        .color(MUTED),
                );
            } else {
                let shown = spent.len().min(8);
                for (prefix, until) in spent.iter().take(shown) {
                    ui.horizontal(|ui| {
                        status_dot(ui, AMBER, 6.0);
                        ui.add_space(4.0);
                        ui.label(RichText::new(prefix).monospace().size(11.5).color(TEXT));
                        if let Some(tokens) = tokens_by_ip.get(prefix).filter(|n| **n > 0) {
                            ui.label(
                                RichText::new(format!("· {} tokens", fmt_tokens(*tokens)))
                                    .size(11.0)
                                    .color(DIM),
                            );
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.label(
                                RichText::new(format!("resets in {}", fmt_reset_in(*until)))
                                    .size(11.0)
                                    .color(DIM),
                            );
                        });
                    });
                    ui.add_space(4.0);
                }
                if spent.len() > shown {
                    ui.label(
                        RichText::new(format!("+{} more", spent.len() - shown))
                            .size(11.0)
                            .color(DIM),
                    );
                }
                ui.add_space(8.0);
                if secondary_button(ui, "Forget spent addresses").clicked() {
                    self.forget_spent();
                }
            }
        });

        ui.add_space(16.0);

        card(ui, |ui| {
            section_title(ui, "Auto-continue");
            ui.add_space(8.0);
            let mut on = self.snapshot.auto_continue;
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(RichText::new("Continue after a new IP").size(13.0).color(TEXT));
                    ui.label(
                        RichText::new(
                            "Types 'continue' in the chat that hit the limit, once a new address works.",
                        )
                        .size(11.5)
                        .color(MUTED),
                    );
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if switch(ui, &mut on, true, "Auto-continue").changed() {
                        self.set_auto_continue(on);
                    }
                });
            });
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                status_dot(ui, if on { GREEN } else { GRAY }, 5.0);
                ui.label(
                    RichText::new(if on {
                        "Requests start automatically. A chat that misses 'continue' shows a Send again button."
                    } else {
                        "The new IP still arrives, but chats stay stopped until you type 'continue'."
                    })
                    .size(10.5)
                    .color(DIM),
                );
            });

            ui.add_space(16.0);
            hairline(ui);
            ui.add_space(10.0);
            ui.label(
                RichText::new("Fallback model (optional)")
                    .size(12.5)
                    .color(TEXT),
            );
            ui.add_space(4.0);
            let edit = ui.add(
                egui::TextEdit::singleline(&mut self.fallback_text)
                    .desired_width(ui.available_width())
                    .hint_text("provider/model, e.g. deepseek/deepseek-chat"),
            );
            if edit.lost_focus() {
                let value = self.fallback_text.trim().to_string();
                if value.is_empty() || auto_resume::parse_fallback_model(&value).is_some() {
                    match settings::save(
                        settings::keys::FALLBACK_MODEL,
                        Value::String(value.clone()),
                    ) {
                        Ok(()) => {
                            self.fallback_text = value.clone();
                            self.notice(if value.is_empty() {
                                "Fallback model is off.".to_string()
                            } else {
                                format!("Fallback model saved: {value}")
                            });
                        }
                        Err(err) => {
                            self.notice_error(format!("Could not save the fallback model: {err}"))
                        }
                    }
                } else {
                    self.notice_error("A fallback model must look like provider/model.");
                    self.fallback_text = Settings::load().text(settings::keys::FALLBACK_MODEL);
                }
            }
            ui.add_space(4.0);
            ui.label(
                RichText::new(
                    "Used only when no fresh WARP address can be found after several tries. Leave empty to turn it off.",
                )
                .size(10.5)
                .color(DIM),
            );
        });

        ui.add_space(16.0);

        ui.horizontal(|ui| {
            if secondary_button(ui, "Reconnect WARP").clicked() {
                self.reconnect_warp();
            }
            if secondary_button(ui, "Repair WARP").clicked() {
                self.repair_warp();
            }
        });
    }

    fn set_scope(&mut self, scope: &str) {
        match crate::core::egress::set_warp(scope) {
            Ok(()) => {
                self.snapshot.scope = scope.to_string();
                self.notice(if scope == "tun" {
                    "Switching WARP to whole-PC mode…"
                } else {
                    "Switching WARP to app-only mode…"
                });
                let scope = scope.to_string();
                std::thread::spawn(move || {
                    let _ = warp::apply_mode(&scope);
                    let _ = warp::run_warp(&["connect"], Duration::from_secs(15));
                });
            }
            Err(err) => self.notice_error(format!("Could not change the WARP scope: {err}")),
        }
    }

    fn set_psiphon(&mut self) {
        match crate::core::egress::set_psiphon() {
            Ok(()) => {
                self.snapshot.egress_mode = "psiphon".into();
                self.notice("Switching egress to Psiphon…");
                let tx = self.events_tx.clone();
                let ctx = self.ctx.clone();
                std::thread::spawn(move || {
                    let event = match crate::core::psiphon::start("") {
                        Ok(ip) => UiEvent::Notice(format!(
                            "Psiphon connected ({ip}); OpenCode now exits through Psiphon."
                        )),
                        Err(err) => UiEvent::NoticeError(format!("Psiphon didn't start: {err}")),
                    };
                    let _ = tx.send(event);
                    ctx.request_repaint();
                });
            }
            Err(err) => self.notice_error(format!("Could not switch to Psiphon: {err}")),
        }
    }

    fn reconnect_warp(&mut self) {
        if warp::find_warp_cli().is_none() {
            self.notice_error("warp-cli was not found. Install Cloudflare WARP first.");
            return;
        }
        let scope = self.snapshot.scope.clone();
        std::thread::spawn(move || {
            let _ = warp::apply_mode(&scope);
            let _ = warp::run_warp(&["disconnect"], Duration::from_secs(15));
            std::thread::sleep(Duration::from_secs(1));
            let _ = warp::run_warp(&["connect"], Duration::from_secs(15));
        });
        self.notice("Reconnecting WARP…");
    }

    fn repair_warp(&mut self) {
        if warp::find_warp_cli().is_none() {
            self.notice_error("warp-cli was not found. Install Cloudflare WARP first.");
            return;
        }
        let scope = self.snapshot.scope.clone();
        std::thread::spawn(move || {
            warp::repair_leaking(&scope);
        });
        self.notice("Repairing WARP and checking that traffic really goes through it…");
    }

    fn logs_tab(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            for kind in LogKind::ALL {
                if tab_button(ui, kind.label(), self.log_kind == kind).clicked()
                    && self.log_kind != kind
                {
                    self.log_kind = kind;
                    self.reload_log();
                }
            }

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if secondary_button(ui, "Open folder").clicked() {
                    open_path(&paths::Paths::root());
                }
                if secondary_button(ui, "Refresh").clicked() {
                    self.reload_log();
                }
            });
        });

        ui.add_space(8.0);

        card(ui, |ui| {
            ui.label(
                RichText::new(self.log_kind.path().display().to_string())
                    .monospace()
                    .size(10.5)
                    .color(DIM),
            );
            ui.add_space(6.0);
            egui::ScrollArea::vertical()
                .max_height(380.0)
                .auto_shrink([false, false])
                .stick_to_bottom(true)
                .show(ui, |ui| {
                    let text = if self.log_text.is_empty() {
                        "(empty)"
                    } else {
                        self.log_text.as_str()
                    };
                    ui.add(
                        egui::Label::new(RichText::new(text).monospace().size(12.0).color(MUTED))
                            .selectable(true),
                    );
                });
        });
    }

    fn settings_tab(&mut self, ui: &mut egui::Ui) {
        let mut changed = false;
        let mut autostart: Option<bool> = None;
        let mut brand_changed = false;

        card(ui, |ui| {
            section_title(ui, "Window");
            ui.add_space(8.0);
            changed |= setting_switch(
                ui,
                "Close to tray",
                "The X button hides the window in the tray instead of quitting. Protection keeps running; click the tray icon to bring it back.",
                &self.snapshot.settings,
                settings::keys::CLOSE_TO_TRAY,
                true,
            );
            if setting_switch(
                ui,
                "Start with Windows",
                "Turns protection on by itself when you sign in.",
                &self.snapshot.settings,
                settings::keys::START_WITH_WINDOWS,
                true,
            ) {
                changed = true;
                autostart = Some(Settings::load().boolean(settings::keys::START_WITH_WINDOWS));
            }
        });

        ui.add_space(16.0);

        card(ui, |ui| {
            section_title(ui, "OpenCode Desktop");
            ui.add_space(8.0);
            // Electron patches its app.asar; the Rune shell (upstream
            // v2.6.2+) has none, so the wordmark there is drawn by a GUI
            // plugin and the free-limit card switch stays Electron-only.
            let (wordmark_enabled, banner_enabled, wordmark_desc, banner_desc) = match self
                .snapshot
                .desktop_kind
            {
                Some(opencode::DesktopKind::Electron) => (
                    true,
                    true,
                    "Show the opencode-keepr wordmark on the OpenCode start screen.",
                    "Hide the card that replaces the chat box at the free limit.",
                ),
                Some(opencode::DesktopKind::Rune) => (
                    true,
                    false,
                    "Show the opencode-keepr wordmark on the OpenCode start screen.",
                    "Applies to the classic Electron desktop only (no app.asar on the Rune shell).",
                ),
                None => (
                    false,
                    false,
                    "OpenCode Desktop was not found on this computer.",
                    "OpenCode Desktop was not found on this computer.",
                ),
            };
            let wordmark = setting_switch(
                ui,
                "opencode-keepr wordmark",
                wordmark_desc,
                &self.snapshot.settings,
                settings::keys::DESKTOP_BRAND,
                wordmark_enabled,
            );
            let banner = setting_switch(
                ui,
                "Hide the free-limit card",
                banner_desc,
                &self.snapshot.settings,
                settings::keys::HIDE_LIMIT_BANNER,
                banner_enabled,
            );
            changed |= wordmark || banner;
            brand_changed = wordmark || banner;
        });

        if changed {
            self.snapshot.settings = Settings::load();
        }
        if let Some(on) = autostart {
            let tx = self.events_tx.clone();
            let ctx = self.ctx.clone();
            std::thread::spawn(move || {
                let event = match workers::set_autostart(on) {
                    Ok(()) if on => {
                        UiEvent::Notice("Protection now starts by itself when you sign in.".into())
                    }
                    Ok(()) => {
                        UiEvent::Notice("Protection no longer starts when you sign in.".into())
                    }
                    Err(err) => {
                        UiEvent::NoticeError(format!("Couldn't set up the sign-in tasks: {err}"))
                    }
                };
                let _ = tx.send(event);
                ctx.request_repaint();
            });
        }
        if brand_changed {
            let tx = self.events_tx.clone();
            let ctx = self.ctx.clone();
            std::thread::spawn(move || {
                let event = match desktop_brand::sync() {
                    desktop_brand::Sync::Ok => {
                        UiEvent::Notice("OpenCode Desktop is already up to date.".to_string())
                    }
                    desktop_brand::Sync::Skip(msg) => UiEvent::Notice(msg.to_string()),
                    desktop_brand::Sync::Unsupported(msg) => UiEvent::Notice(msg.to_string()),
                    desktop_brand::Sync::Changed(msg) => UiEvent::Notice(msg),
                    desktop_brand::Sync::Failed(msg) => UiEvent::NoticeError(msg),
                };
                let _ = tx.send(event);
                ctx.request_repaint();
            });
        }

        ui.add_space(16.0);

        card(ui, |ui| {
            section_title(ui, "About");
            ui.add_space(8.0);
            ui.label(
                RichText::new(format!("opencode-keepr v{VERSION}"))
                    .size(13.0)
                    .color(TEXT),
            );
            ui.label(RichText::new("native Rust build").size(11.0).color(DIM));
            ui.label(
                RichText::new(
                    "MIT. Based on the original Opencode Unlimited by Avatar (ShadowySphinx).",
                )
                .size(11.5)
                .color(MUTED),
            );
            ui.add_space(8.0);
            ui.label(
                RichText::new(paths::Paths::root().display().to_string())
                    .monospace()
                    .size(10.5)
                    .color(DIM),
            );
            ui.add_space(16.0);
            hairline(ui);
            ui.add_space(10.0);
            let available_version = self.update_info.as_ref().map(|info| info.version.clone());
            let update_label = if self.update_busy {
                "Checking for updates…".to_string()
            } else if let Some(version) = &available_version {
                format!("Version {version} is available.")
            } else {
                "Use Check for updates to see the latest version.".to_string()
            };
            ui.label(RichText::new(update_label).size(11.5).color(MUTED));
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if secondary_button(ui, "Check for updates").clicked() {
                    self.check_for_updates();
                }
                if let Some(version) = &available_version
                    && primary_button(ui, &format!("Install v{version}")).clicked()
                {
                    self.download_and_install_update();
                }
            });
            ui.add_space(10.0);
            let _ = setting_switch(
                ui,
                "Check for updates automatically",
                "Looks for a new opencode-keepr release when the app starts.",
                &self.snapshot.settings,
                settings::keys::AUTO_UPDATE,
                true,
            );
            let _ = setting_switch(
                ui,
                "Notify about updates",
                "Shows a notice when a new version is available.",
                &self.snapshot.settings,
                settings::keys::NOTIFY_UPDATES,
                true,
            );
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if secondary_button(ui, "Open data folder").clicked() {
                    open_path(&paths::Paths::root());
                }
                if secondary_button(ui, "Open logs").clicked() {
                    open_path(&paths::Paths::keeper_dir());
                }
            });
        });
    }

    fn notice_line(&mut self, ui: &mut egui::Ui) {
        if self
            .notice
            .as_ref()
            .map(|(_, at, level)| notice_expired(*level, at.elapsed()))
            .unwrap_or(false)
        {
            self.notice = None;
        }
        if let Some((text, _, level)) = &self.notice {
            ui.label(RichText::new(text).size(11.5).color(level.color()));
            ui.add_space(8.0);
        }
    }

    fn footer(&self, ui: &mut egui::Ui) {
        ui.add_space(18.0);
        hairline(ui);
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(format!("opencode-keepr v{VERSION}"))
                    .size(10.5)
                    .color(DIM),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(
                    RichText::new("native rust · no webview")
                        .size(10.5)
                        .color(DIM),
                );
            });
        });
    }
}

impl eframe::App for KeeprApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if let Some(snapshot) = self.monitor.try_latest() {
            self.snapshot = snapshot;
        }

        self.drain_events(ctx);
        self.drain_checks();
        self.handle_close(ctx);

        let fixing =
            self.snapshot.guard.pending_count() > 0 || self.snapshot.guard.is_backing_off();
        let ip = self
            .snapshot
            .warp_v6
            .clone()
            .filter(|ip| !ip.trim().is_empty());
        if let Some(tray) = &self.tray {
            tray.set_state(self.snapshot.off, ip.as_deref(), fixing);
        }

        // Report a real address change once; monitor polling must not spam.
        match (&self.last_ip, &ip) {
            (None, Some(current)) => self.last_ip = Some(current.clone()),
            (Some(previous), Some(current)) if previous != current => {
                if !self.snapshot.off
                    && self.snapshot.settings.boolean(settings::keys::NOTIFY_HOPS)
                    && let Some(tray) = &self.tray
                {
                    let body = format!("Now protected by {}", prefix_or(current));
                    tray.notify("opencode-keepr · new IP", &body);
                }
                self.last_ip = Some(current.clone());
            }
            (Some(_), None) if self.snapshot.off => self.last_ip = None,
            _ => {}
        }

        if matches!(self.tab, Tab::Setup | Tab::Troubleshoot) {
            self.refresh_checks(false);
        }

        if self.tab == Tab::Logs && self.log_refreshed.elapsed() >= Duration::from_secs(2) {
            self.reload_log();
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        ui.painter()
            .rect_filled(ui.max_rect(), CornerRadius::ZERO, BG);

        // Panels get bounded rectangles from the window itself. A Frame
        // inside a horizontal layout instead sizes to its content, which
        // starves the ScrollArea of height and clips the top of every page.
        egui::Panel::left("opencode-keepr-rail")
            .resizable(false)
            .exact_size(208.0)
            .frame(
                egui::Frame::NONE
                    .fill(PANEL)
                    .stroke(Stroke::new(1.0, BORDER))
                    .inner_margin(Margin {
                        left: 20,
                        right: 16,
                        top: 22,
                        bottom: 18,
                    }),
            )
            .show_separator_line(false)
            .show(ui, |ui| {
                self.rail(ui);
            });

        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(BG).inner_margin(Margin {
                left: 28,
                right: 28,
                top: 20,
                bottom: 14,
            }))
            .show(ui, |ui| {
                ui.vertical(|ui| {
                    self.page_header(ui);
                    ui.add_space(16.0);
                    hairline(ui);
                    ui.add_space(10.0);
                    self.notice_line(ui);

                    egui::ScrollArea::vertical()
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            match self.tab {
                                Tab::Status => self.status_tab(ui),
                                Tab::Protection => self.protection_tab(ui),
                                Tab::Setup => self.setup_tab(ui),
                                Tab::Troubleshoot => self.troubleshoot_tab(ui),
                                Tab::Logs => self.logs_tab(ui),
                                Tab::Settings => self.settings_tab(ui),
                            }
                            self.footer(ui);
                        });
                });
            });

        ctx.request_repaint_after(Duration::from_millis(500));
    }
}

fn show_window(ctx: &egui::Context) {
    ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
    ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
}

fn breakdown_row(ui: &mut egui::Ui, label: &str, b: &crate::core::opencode_db::TokenBreakdown) {
    ui.columns(4, |cols| {
        cols[0].label(RichText::new(label.to_uppercase()).size(10.5).color(DIM));
        cols[1].label(
            RichText::new(fmt_tokens(b.input + b.reasoning))
                .size(12.5)
                .color(TEXT),
        );
        cols[2].label(RichText::new(fmt_tokens(b.output)).size(12.5).color(TEXT));
        cols[3].label(RichText::new(fmt_tokens(b.cache())).size(12.5).color(TEXT));
    });
    ui.add_space(6.0);
}

fn fmt_reset_in(until: f64) -> String {
    let secs = (until - paths::unix_now() as f64).max(0.0) as i64;
    let h = secs / 3600;
    let m = (secs % 3600) / 60;
    if h > 0 {
        format!("{h}h {m}m")
    } else if m > 0 {
        format!("{m}m")
    } else {
        "<1m".into()
    }
}

fn fmt_tokens(n: i64) -> String {
    let n = n.max(0);
    if n < 1_000 {
        n.to_string()
    } else if n < 1_000_000 {
        format!("{:.1}k", n as f64 / 1_000.0)
    } else if n < 1_000_000_000 {
        format!("{:.1}M", n as f64 / 1_000_000.0)
    } else {
        format!("{:.1}B", n as f64 / 1_000_000_000.0)
    }
}

fn prefix_or(addr: &str) -> String {
    let prefix = crate::core::egress::normalize_v6_64(addr);
    if !prefix.is_empty() {
        prefix
    } else if addr.is_empty() {
        "?".into()
    } else {
        addr.to_string()
    }
}

fn set_protection_files(on: bool) -> std::io::Result<()> {
    set_protection_files_at(&paths::Paths::root(), on)
}

/// The master switch only touches files: the off marker is read once a second by
/// both workers. Split from the path lookup so the markers can be tested.
fn set_protection_files_at(root: &Path, on: bool) -> std::io::Result<()> {
    let lane = root.join("lane");
    std::fs::create_dir_all(&lane)?;
    let off = lane.join("opencode-keepr_off.json");
    if on {
        let _ = std::fs::remove_file(&off);
    } else if !off.is_file() {
        // Remember which workers were enabled so turning protection back on
        // only restarts what the user had.
        let was_on = serde_json::json!({
            "keeper": !root.join("keeper.disabled").is_file(),
            "guard": !root.join("guard.disabled").is_file(),
        });
        let body = serde_json::json!({
            "since": paths::unix_now() as f64,
            "was_on": was_on,
        });
        std::fs::write(&off, serde_json::to_vec_pretty(&body).unwrap_or_default())?;
    }
    Ok(())
}

fn make_tray() -> anyhow::Result<Tray> {
    let icon = decode_icon(32)
        .and_then(|(rgba, width, height)| tray_icon::Icon::from_rgba(rgba, width, height).ok())
        .unwrap_or_else(fallback_tray_icon);
    Tray::new(icon)
}

/// A plain accent square used only if the brand PNG cannot be decoded, so
/// tray creation never depends on image decoding succeeding.
fn fallback_tray_icon() -> tray_icon::Icon {
    let mut rgba = vec![0u8; 32 * 32 * 4];
    for y in 0..32u32 {
        for x in 0..32u32 {
            let i = ((y * 32 + x) * 4) as usize;
            let border = x < 2 || y < 2 || x >= 30 || y >= 30;
            let (r, g, b) = if border {
                (0x0b, 0x0b, 0x0b)
            } else {
                (0xff, 0x7a, 0x45)
            };
            rgba[i] = r;
            rgba[i + 1] = g;
            rgba[i + 2] = b;
            rgba[i + 3] = 255;
        }
    }
    tray_icon::Icon::from_rgba(rgba, 32, 32).expect("static fallback icon is valid")
}

fn register_tray_handlers(tx: &mpsc::Sender<UiEvent>, ctx: &egui::Context) {
    let menu_tx = tx.clone();
    let menu_ctx = ctx.clone();
    muda::MenuEvent::set_event_handler(Some(Arc::new(move |event| {
        let _ = menu_tx.send(UiEvent::Menu(event.id));
        menu_ctx.request_repaint();
    })));

    let tray_tx = tx.clone();
    let tray_ctx = ctx.clone();
    tray_icon::TrayIconEvent::set_event_handler(Some(move |event| {
        let _ = tray_tx.send(UiEvent::Tray(event));
        tray_ctx.request_repaint();
    }));
}

fn decode_icon(size: u32) -> Option<(Vec<u8>, u32, u32)> {
    let image = image::load_from_memory(ICON_PNG).ok()?.to_rgba8();
    let resized =
        image::imageops::resize(&image, size, size, image::imageops::FilterType::Lanczos3);
    Some((resized.into_raw(), size, size))
}

fn apply_dark_titlebar(cc: &eframe::CreationContext<'_>) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::Win32::Foundation::HWND;
    use windows::Win32::Graphics::Dwm::{
        DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE, DwmSetWindowAttribute,
    };

    let Ok(handle) = cc.window_handle() else {
        return;
    };
    let RawWindowHandle::Win32(win) = handle.as_raw() else {
        return;
    };
    let hwnd = HWND(win.hwnd.get() as *mut std::ffi::c_void);

    let dark: i32 = 1;
    let square: i32 = 1; // DWMWCP_DONOTROUND
    // SAFETY: `hwnd` is a live top-level window; both pointers are valid i32 values
    // for the duration of each call.
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &dark as *const i32 as *const core::ffi::c_void,
            std::mem::size_of::<i32>() as u32,
        );
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &square as *const i32 as *const core::ffi::c_void,
            std::mem::size_of::<i32>() as u32,
        );
    }
}

fn nav_item(ui: &mut egui::Ui, label: &str, selected: bool) -> egui::Response {
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(vec2(width, 36.0), Sense::click());
    if selected {
        ui.painter().rect_filled(rect, CornerRadius::ZERO, PANEL_2);
        ui.painter().rect_filled(
            egui::Rect::from_min_size(rect.min, vec2(2.0, rect.height())),
            CornerRadius::ZERO,
            ACCENT,
        );
    }
    ui.painter().text(
        egui::pos2(rect.left() + 14.0, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(13.0),
        if selected { TEXT } else { MUTED },
    );
    response
}

fn chip(ui: &mut egui::Ui, text: &str, on: bool) {
    egui::Frame::NONE
        .fill(PANEL_2)
        .stroke(Stroke::new(1.0, BORDER))
        .corner_radius(CornerRadius::ZERO)
        .inner_margin(Margin::symmetric(9, 4))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                status_dot(ui, if on { GREEN } else { GRAY }, 6.0);
                ui.add_space(2.0);
                ui.label(RichText::new(text).size(10.5).color(MUTED));
            });
        });
}

fn check_row(ui: &mut egui::Ui, check: &setup::Check) {
    ui.horizontal(|ui| {
        status_dot(ui, if check.ok { GREEN } else { AMBER }, 6.0);
        ui.vertical(|ui| {
            ui.label(RichText::new(check.name).size(12.5).color(TEXT));
            ui.label(RichText::new(&check.detail).size(10.5).color(MUTED));
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.label(
                RichText::new(if check.ok { "ready" } else { "needs attention" })
                    .size(10.0)
                    .color(DIM),
            );
        });
    });
    ui.add_space(6.0);
}

fn hairline(ui: &mut egui::Ui) {
    let width = ui.available_size_before_wrap().x.max(1.0);
    let (rect, _) = ui.allocate_exact_size(vec2(width, 1.0), Sense::hover());
    ui.painter().rect_filled(rect, CornerRadius::ZERO, BORDER);
}

fn status_dot(ui: &mut egui::Ui, color: Color32, diameter: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(diameter + 2.0, diameter + 2.0), Sense::hover());
    ui.painter()
        .circle_filled(rect.center(), diameter / 2.0, color);
}

fn card<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    egui::Frame::NONE
        .fill(PANEL)
        .stroke(Stroke::new(1.0, BORDER))
        .corner_radius(CornerRadius::ZERO)
        .inner_margin(Margin::same(20))
        .show(ui, |ui| ui.vertical(|ui| add(ui)).inner)
        .inner
}

fn section_title(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text.to_uppercase()).size(10.0).color(DIM));
}

fn metric(ui: &mut egui::Ui, label: &str, value: &str) {
    ui.label(RichText::new(label.to_uppercase()).size(10.0).color(DIM));
    ui.add_space(4.0);
    ui.label(RichText::new(value).size(14.0).color(TEXT));
}

fn worker_row(ui: &mut egui::Ui, title: &str, description: &str, alive: bool, detail: &str) {
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.label(RichText::new(title).size(13.0).color(TEXT));
            ui.label(RichText::new(description).size(11.5).color(MUTED));
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.label(RichText::new(detail).size(11.5).color(MUTED));
            status_dot(ui, if alive { GREEN } else { RED }, 6.0);
        });
    });
    ui.add_space(4.0);
}

fn setting_switch(
    ui: &mut egui::Ui,
    title: &str,
    description: &str,
    settings: &Settings,
    key: &str,
    enabled: bool,
) -> bool {
    let mut value = settings.boolean(key);
    let mut changed = false;

    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.label(
                RichText::new(title)
                    .size(13.0)
                    .color(if enabled { TEXT } else { MUTED }),
            );
            ui.label(RichText::new(description).size(11.5).color(MUTED));
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if switch(ui, &mut value, enabled, title).changed() {
                changed = true;
            }
        });
    });
    ui.add_space(4.0);

    if changed {
        let _ = settings::save(key, Value::Bool(value));
    }
    changed
}

/// Pure toggle decision for the custom switch (unit-tested without egui).
fn switch_should_toggle(clicked: bool, focused: bool, space: bool, enter: bool) -> bool {
    clicked || (focused && (space || enter))
}

fn switch(ui: &mut egui::Ui, on: &mut bool, enabled: bool, label: &str) -> egui::Response {
    let desired = vec2(38.0, 20.0);
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, mut response) = ui.allocate_exact_size(desired, sense);
    if enabled {
        if response.clicked() {
            response.request_focus();
        }
        let (space, enter) = ui.ctx().input(|i| {
            (
                i.key_pressed(egui::Key::Space),
                i.key_pressed(egui::Key::Enter),
            )
        });
        if switch_should_toggle(response.clicked(), response.has_focus(), space, enter) {
            *on = !*on;
            response.mark_changed();
        }
    }

    let (track, border, knob) = if !enabled {
        (PANEL, BORDER, DIM)
    } else if *on {
        (ACCENT, ACCENT, BG)
    } else {
        (PANEL_2, BORDER, MUTED)
    };

    ui.painter()
        .rect_filled(rect, CornerRadius::same(10), track);
    ui.painter().rect_stroke(
        rect,
        CornerRadius::same(10),
        Stroke::new(1.0, border),
        StrokeKind::Inside,
    );
    if enabled && response.has_focus() {
        ui.painter().rect_stroke(
            rect.expand(2.0),
            CornerRadius::same(12),
            Stroke::new(1.5, ACCENT),
            StrokeKind::Inside,
        );
    }
    let knob_x = if *on {
        rect.right() - 10.0
    } else {
        rect.left() + 10.0
    };
    ui.painter()
        .circle_filled(egui::pos2(knob_x, rect.center().y), 6.5, knob);

    if enabled && !label.is_empty() {
        response = response.on_hover_text(label);
    }
    response
}

fn choice_button(ui: &mut egui::Ui, text: &str, selected: bool) -> egui::Response {
    let (fill, text_color, stroke) = if selected {
        (TEXT, BG, Stroke::NONE)
    } else {
        (PANEL_2, TEXT, Stroke::new(1.0, BORDER))
    };
    ui.add(
        egui::Button::new(RichText::new(text).size(12.0).color(text_color))
            .fill(fill)
            .stroke(stroke)
            .corner_radius(CornerRadius::ZERO)
            .min_size(vec2(0.0, 32.0)),
    )
}

fn tab_button(ui: &mut egui::Ui, label: &str, selected: bool) -> egui::Response {
    let color = if selected { TEXT } else { MUTED };
    let response = ui.add(
        egui::Button::new(RichText::new(label).size(13.0).color(color))
            .frame(false)
            .min_size(vec2(0.0, 26.0)),
    );
    if selected {
        let rect = response.rect;
        ui.painter().line_segment(
            [
                egui::pos2(rect.left(), rect.bottom() + 1.0),
                egui::pos2(rect.right(), rect.bottom() + 1.0),
            ],
            Stroke::new(1.0, ACCENT),
        );
    }
    response
}

fn primary_button(ui: &mut egui::Ui, text: &str) -> egui::Response {
    ui.add(
        egui::Button::new(RichText::new(text).size(13.0).color(BG))
            .fill(ACCENT)
            .stroke(Stroke::NONE)
            .corner_radius(CornerRadius::ZERO)
            .min_size(vec2(0.0, 36.0)),
    )
}

fn primary_button_sized(ui: &mut egui::Ui, text: &str, width: f32) -> egui::Response {
    ui.add(
        egui::Button::new(RichText::new(text).size(13.0).color(BG))
            .fill(ACCENT)
            .stroke(Stroke::NONE)
            .corner_radius(CornerRadius::ZERO)
            .min_size(vec2(width, 36.0)),
    )
}

fn secondary_button(ui: &mut egui::Ui, text: &str) -> egui::Response {
    ui.add(
        egui::Button::new(RichText::new(text).size(12.5).color(TEXT))
            .fill(PANEL_2)
            .stroke(Stroke::new(1.0, BORDER))
            .corner_radius(CornerRadius::ZERO)
            .min_size(vec2(0.0, 36.0)),
    )
}

fn secondary_button_sized(ui: &mut egui::Ui, text: &str, width: f32) -> egui::Response {
    ui.add(
        egui::Button::new(RichText::new(text).size(12.5).color(TEXT))
            .fill(PANEL_2)
            .stroke(Stroke::new(1.0, BORDER))
            .corner_radius(CornerRadius::ZERO)
            .min_size(vec2(width, 36.0)),
    )
}

fn open_path(path: &Path) {
    let _ = Command::new("explorer.exe").arg(path).spawn();
}

fn tail(path: &Path, max_lines: usize) -> String {
    let Ok(bytes) = std::fs::read(path) else {
        return format!("(no log at {})", path.display());
    };
    let text = String::from_utf8_lossy(&bytes);
    let lines: Vec<&str> = text.lines().collect();
    let start = lines.len().saturating_sub(max_lines);
    lines[start..].join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn master_switch_records_which_workers_were_on() {
        let root =
            std::env::temp_dir().join(format!("opencode-keepr-switch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("guard.disabled"), b"1").unwrap();

        set_protection_files_at(&root, false).unwrap();
        let off = root.join("lane").join("opencode-keepr_off.json");
        let body: Value = serde_json::from_slice(&std::fs::read(&off).unwrap()).unwrap();
        assert_eq!(body["was_on"]["keeper"], Value::Bool(true));
        assert_eq!(body["was_on"]["guard"], Value::Bool(false));
        assert!(body["since"].as_f64().unwrap() > 0.0);

        // Turning off again keeps the original `was_on` snapshot.
        let first = std::fs::read(&off).unwrap();
        set_protection_files_at(&root, false).unwrap();
        assert_eq!(std::fs::read(&off).unwrap(), first);

        set_protection_files_at(&root, true).unwrap();
        assert!(!off.exists());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn switch_toggles_on_click_or_focused_space_enter_only() {
        assert!(switch_should_toggle(true, false, false, false));
        assert!(switch_should_toggle(false, true, true, false));
        assert!(switch_should_toggle(false, true, false, true));
        // Keys without focus, and focus alone, never toggle.
        assert!(!switch_should_toggle(false, false, true, true));
        assert!(!switch_should_toggle(false, true, false, false));
    }

    #[test]
    fn error_notices_outlive_info_notices() {
        assert!(!notice_expired(NoticeLevel::Info, Duration::from_secs(5)));
        assert!(notice_expired(NoticeLevel::Info, Duration::from_secs(6)));
        assert!(!notice_expired(NoticeLevel::Error, Duration::from_secs(6)));
        assert!(!notice_expired(NoticeLevel::Error, Duration::from_secs(14)));
        assert!(notice_expired(NoticeLevel::Error, Duration::from_secs(15)));
        assert_eq!(NoticeLevel::Error.color(), RED);
        assert_eq!(NoticeLevel::Info.color(), MUTED);
    }
}
