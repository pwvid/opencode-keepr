//! opencode-keepr — native Rust control center for OpenCode.
//!
//! One binary, several modes:
//!   opencode-keepr                  GUI
//!   opencode-keepr --worker keeper  background keeper (proxy + WARP)
//!   opencode-keepr --worker guard   free-limit guard
//!   opencode-keepr --hop            rotate the WARP address once
//!   opencode-keepr --doctor         environment check
//!   opencode-keepr --lane ...       OpenCode launcher shim

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod cli;
mod core;
mod desktop_brand;
mod guard;
mod keeper;
mod lane;
mod monitor;
mod proxy;
mod setup;
mod theme;
mod tray;
mod warp;
mod workers;

use std::net::Ipv6Addr;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = match args.first().map(String::as_str) {
        Some("--version") | Some("-V") => {
            let mut out = cli::Console::open();
            out.line(format!("opencode-keepr {}", env!("CARGO_PKG_VERSION")));
            0
        }
        Some("--help") | Some("-h") => {
            let mut out = cli::Console::open();
            for line in help_text().lines() {
                out.line(line);
            }
            0
        }
        Some("--doctor") => doctor(),
        Some("--check-update") => check_update(),
        Some("--self-update") => self_update(),
        Some("--desktop-sync") => desktop_sync(),
        Some("--desktop-restore") => desktop_restore(),
        Some("--stop-backend") => stop_backend(),
        Some("--worker") => worker(args.get(1).map(String::as_str)),
        Some("--hop") => hop(),
        Some("--lane") => lane::run(&args[1..]),
        _ => match app::run() {
            Ok(()) => 0,
            Err(err) => {
                eprintln!("opencode-keepr: {err:#}");
                1
            }
        },
    };
    ExitCode::from(code)
}

fn help_text() -> String {
    format!(
        "opencode-keepr {}\n\
         \n\
         Usage:\n\
           opencode-keepr                  open the control center\n\
           opencode-keepr --worker keeper  run background protection\n\
           opencode-keepr --worker guard   run the free-limit guard\n\
           opencode-keepr --hop            get a new WARP address\n\
           opencode-keepr --lane ...       launch OpenCode through opencode-keepr (shim)\n\
           opencode-keepr --desktop-sync   apply the OpenCode Desktop wordmark/limit patch\n\
           opencode-keepr --desktop-restore  remove the wordmark/limit patch\n\
           opencode-keepr --doctor         check the environment\n\
           opencode-keepr --check-update   check for a newer release\n\
           opencode-keepr --self-update    download, verify and install the latest release\n\
           opencode-keepr --stop-backend   stop the shared OpenCode backend service\n\
           opencode-keepr --version        print the version\n",
        env!("CARGO_PKG_VERSION")
    )
}

fn check_update() -> u8 {
    let mut out = cli::Console::open();
    match core::update::check_latest() {
        Ok(Some(info)) => {
            out.line(format!(
                "opencode-keepr {} is available (installed {})",
                info.version,
                env!("CARGO_PKG_VERSION")
            ));
            0
        }
        Ok(None) => {
            out.line(format!(
                "opencode-keepr {} is up to date",
                env!("CARGO_PKG_VERSION")
            ));
            0
        }
        Err(err) => {
            out.line(format!("update check failed: {err}"));
            1
        }
    }
}

fn self_update() -> u8 {
    let mut out = cli::Console::open();
    match core::update::check_latest() {
        Ok(Some(info)) => {
            out.line(format!("downloading opencode-keepr {}…", info.version));
            match core::update::download_and_verify(&info) {
                Ok(path) => {
                    let dest = if workers::runs_from_install() {
                        setup::installed_exe()
                    } else {
                        std::env::current_exe().unwrap_or_default()
                    };
                    match core::update::apply_update(&path, &dest) {
                        Ok(()) => {
                            out.line(
                                "update staged; the app will close, swap in the new binary and reopen",
                            );
                            0
                        }
                        Err(err) => {
                            core::update::clear_updating();
                            out.line(format!("could not stage the update: {err}"));
                            1
                        }
                    }
                }
                Err(err) => {
                    out.line(format!("download failed: {err}"));
                    1
                }
            }
        }
        Ok(None) => {
            out.line(format!(
                "opencode-keepr {} is up to date",
                env!("CARGO_PKG_VERSION")
            ));
            0
        }
        Err(err) => {
            out.line(format!("update check failed: {err}"));
            1
        }
    }
}

fn doctor() -> u8 {
    let mut out = cli::Console::open();
    out.line(format!(
        "opencode-keepr {} — doctor",
        env!("CARGO_PKG_VERSION")
    ));
    out.line(format!(
        "data dir        {}",
        core::paths::Paths::root().display()
    ));
    out.line(format!(
        "settings        {}",
        core::paths::Paths::settings().display()
    ));

    match warp::find_warp_cli() {
        Some(path) => out.line(format!("warp-cli        {}", path.display())),
        None => out.line("warp-cli        not found"),
    }

    match warp::status() {
        Ok(status) => out.line(format!(
            "warp status     {} ({})",
            if status.connected {
                "connected"
            } else {
                "disconnected"
            },
            status.mode
        )),
        Err(err) => out.line(format!("warp status     unavailable ({err})")),
    }

    let egress = core::egress::load();
    let egress_ip = warp::egress_ip(&egress.warp_scope, 8).or_else(|| {
        warp::local_v6()
            .filter(core::paths::is_cloudflare_v6)
            .map(|addr| addr.to_string())
    });
    match egress_ip {
        Some(addr) => out.line(format!("warp egress     {addr}")),
        None => out.line("warp egress     not found"),
    }

    out.line(format!(
        "egress          {} ({})",
        egress.mode,
        if egress.isolated() {
            "app-only"
        } else {
            "whole PC"
        }
    ));
    out.line(format!(
        "warp protocol   {}",
        match warp::protocol().as_str() {
            "" => "unknown",
            protocol => protocol,
        }
    ));

    out.line(format!(
        "administrator   {}",
        if warp::is_admin() { "yes" } else { "no" }
    ));
    let port = core::paths::service_proxy_port();
    out.line(format!(
        "proxy port      {} ({})",
        port,
        if core::paths::port_in_use(port) {
            "in use"
        } else {
            "free"
        }
    ));
    out.line(format!(
        "protection      {}",
        if core::paths::Paths::off_file().is_file() {
            "off"
        } else {
            "on"
        }
    ));
    0
}

fn desktop_sync() -> u8 {
    let mut out = cli::Console::open();
    match desktop_brand::sync() {
        desktop_brand::Sync::Ok => {
            out.line("OpenCode Desktop is already up to date.");
            0
        }
        desktop_brand::Sync::Skip(message) => {
            out.line(message);
            0
        }
        desktop_brand::Sync::Unsupported(message) => {
            out.line(message);
            0
        }
        desktop_brand::Sync::Changed(message) => {
            out.line(message);
            0
        }
        desktop_brand::Sync::Failed(err) => {
            out.line(format!("Couldn't update OpenCode Desktop: {err}"));
            1
        }
    }
}

fn desktop_restore() -> u8 {
    let mut out = cli::Console::open();
    match desktop_brand::restore() {
        desktop_brand::Sync::Ok => {
            out.line("OpenCode Desktop already has its original look.");
            0
        }
        desktop_brand::Sync::Skip(message) => {
            out.line(message);
            0
        }
        desktop_brand::Sync::Unsupported(message) => {
            out.line(message);
            0
        }
        desktop_brand::Sync::Changed(message) => {
            out.line(message);
            0
        }
        desktop_brand::Sync::Failed(err) => {
            out.line(format!("Couldn't restore OpenCode Desktop: {err}"));
            1
        }
    }
}

fn stop_backend() -> u8 {
    let mut out = cli::Console::open();
    match core::service::stop_backend() {
        Ok(message) => {
            out.line(message);
            0
        }
        Err(err) => {
            out.line(format!("couldn't stop the OpenCode backend: {err}"));
            1
        }
    }
}

fn worker(role: Option<&str>) -> u8 {
    match role {
        Some("keeper") => match keeper::run() {
            Ok(()) => 0,
            Err(err) => {
                core::log::append(
                    &core::paths::Paths::keeper_log(),
                    format!("keeper: {err:#}"),
                );
                1
            }
        },
        Some("guard") => match guard::run() {
            Ok(()) => 0,
            Err(err) => {
                core::log::append(&core::paths::Paths::guard_log(), format!("guard: {err:#}"));
                1
            }
        },
        _ => 64,
    }
}

fn hop() -> u8 {
    let mut out = cli::Console::open();
    if core::paths::Paths::off_file().is_file() {
        out.line("Turn on opencode-keepr before changing IP.");
        return 1;
    }
    if warp::find_warp_cli().is_none() {
        out.line("warp-cli.exe not found");
        return 1;
    }

    let scope = core::egress::scope();
    let old = warp::egress_ip(&scope, 8)
        .or_else(|| {
            warp::local_v6()
                .and_then(|addr| core::paths::is_cloudflare_v6(&addr).then(|| addr.to_string()))
        })
        .unwrap_or_default();
    out.line(format!(
        "old /64: {}",
        if old.is_empty() { "?" } else { &old }
    ));
    out.line("-- rotating (keeper paused) --");

    if core::pacing::next_address_at("warp", core::paths::unix_now() as i64) > 0 {
        out.line(core::pacing::busy_message());
        return 1;
    }

    core::pause::pause_for(180, "hop");
    let result = warp::hop_once(&scope, 5);
    core::pause::clear();

    let Some(new) = result else {
        out.line("-- registration/tunnel failed — keeper will keep retrying --");
        return 1;
    };
    let _ = core::opencode_db::clear_free_limit();
    out.line(format!("new /64: {new}"));

    if prefix64(&new) != prefix64(&old) || new != old {
        out.line("== FRESH /64 ✓ — re-send your message ==");
        return 0;
    }
    out.line("== cloudflare handed back the same block — run me again ==");
    1
}

fn prefix64(addr: &str) -> String {
    let clean = addr.split('%').next().unwrap_or(addr);
    match clean.parse::<Ipv6Addr>() {
        Ok(addr) => {
            let segments = addr.segments();
            format!(
                "{:x}:{:x}:{:x}:{:x}::",
                segments[0], segments[1], segments[2], segments[3]
            )
        }
        Err(_) => clean.to_string(),
    }
}
