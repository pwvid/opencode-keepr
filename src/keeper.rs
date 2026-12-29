//! The background keeper: owns the local proxy and keeps WARP connected.
//!
//! Runs as `opencode-keepr --worker keeper`, either from the logon task or from
//! the GUI. A named mutex makes a second copy exit immediately.

use std::net::SocketAddr;
use std::thread;
use std::time::{Duration, Instant};

use crate::core::egress;
use crate::core::log;
use crate::core::mutex::NamedMutex;
use crate::core::paths::{self, Paths};
use crate::core::pause;
use crate::desktop_brand;
use crate::proxy;
use crate::warp;

const TICK: Duration = Duration::from_secs(45);
const HEARTBEAT_EVERY: Duration = Duration::from_secs(5);
const PATH_CHECK: Duration = Duration::from_secs(20);
const PATH_REPAIR_GAP: Duration = Duration::from_secs(120);

pub fn run() -> anyhow::Result<()> {
    Paths::ensure()?;
    if Paths::off_file().is_file() {
        return Ok(());
    }

    let Some(_mutex) = NamedMutex::acquire(crate::workers::mutex_name(crate::workers::KEEPER))
    else {
        return Ok(());
    };

    let warp_bin = warp::find_warp_cli();
    log::append(
        &Paths::keeper_log(),
        format!(
            "keeper up (tick={}s, warp={}, native)",
            TICK.as_secs(),
            if warp_bin.is_some() { "found" } else { "none" }
        ),
    );
    heartbeat();

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?;

    let port = paths::service_proxy_port();
    runtime.spawn(proxy_supervisor(port));

    if warp_bin.is_some() {
        thread::Builder::new()
            .name("opencode-keepr-warp-path".into())
            .spawn(path_watch)?;
    }
    thread::Builder::new()
        .name("opencode-keepr-desktop-brand".into())
        .spawn(desktop_brand_watch)?;

    let mut last_tick: Option<Instant> = None;
    loop {
        if Paths::off_file().is_file() {
            log::append(
                &Paths::keeper_log(),
                "keeper: protection turned off, exiting",
            );
            break;
        }
        heartbeat();

        let due = last_tick.map(|last| last.elapsed() >= TICK).unwrap_or(true);
        if due && !pause::is_paused() {
            last_tick = Some(Instant::now());
            let config = egress::load();
            if config.is_psiphon() {
                if crate::core::psiphon::exit_ip().is_none()
                    && let Err(err) = crate::core::psiphon::start("")
                {
                    log::append(&Paths::keeper_log(), format!("psiphon: {err}"));
                }
            } else if config.manual_warp() {
                warp::ensure_connected(&config.warp_scope);
            }
        }

        // Short sleeps keep the master switch responsive while the heartbeat is
        // still written often enough for the GUI's liveness check.
        let mut slept = Duration::ZERO;
        while slept < HEARTBEAT_EVERY {
            thread::sleep(Duration::from_secs(1));
            slept += Duration::from_secs(1);
            if Paths::off_file().is_file() {
                break;
            }
        }
    }

    Ok(())
}

async fn proxy_supervisor(port: u16) {
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    loop {
        match proxy::bind(addr).await {
            Ok((listener, local)) => {
                log::append(
                    &Paths::keeper_log(),
                    format!(
                        "desktop/service proxy listening on 127.0.0.1:{} (native)",
                        local.port()
                    ),
                );
                proxy::serve(listener).await;
            }
            Err(err) => {
                // Port held by another opencode-keepr process (a duplicate
                // keeper the mutex somehow missed): exit so the duplicate
                // stops log-spamming bind failures and stops double-repairing
                // WARP. A foreign holder keeps the retry loop.
                if port_held_by_keepr(port) {
                    log::append(
                        &Paths::keeper_log(),
                        format!(
                            "port {port} already held by another opencode-keepr; exiting duplicate keeper"
                        ),
                    );
                    return;
                }
                log::append(
                    &Paths::keeper_log(),
                    format!("service proxy bind failed on port {port}: {err} (retrying)"),
                );
            }
        }
        tokio::time::sleep(Duration::from_secs(3)).await;
    }
}

fn port_owner_process_name(port: u16) -> Option<String> {
    let script = format!(
        "(Get-Process -Id ((Get-NetTCPConnection -LocalPort {port} -State Listen -ErrorAction SilentlyContinue | Select-Object -First 1).OwningProcess) -ErrorAction SilentlyContinue).ProcessName"
    );
    let output = std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    let name = String::from_utf8_lossy(&output.stdout).trim().to_string();
    (!name.is_empty()).then_some(name)
}

fn port_held_by_keepr(port: u16) -> bool {
    port_owner_process_name(port).is_some_and(|name| name.eq_ignore_ascii_case("opencode-keepr"))
}

fn heartbeat() {
    let _ = std::fs::write(Paths::keeper_heartbeat(), paths::unix_now().to_string());
}

/// Keep OpenCode Desktop's start screen in line with the settings: first try
/// after 20 s, then every 120 s.
fn desktop_brand_watch() -> anyhow::Result<()> {
    thread::sleep(Duration::from_secs(20));
    let mut last = String::new();
    loop {
        if Paths::off_file().is_file() {
            break;
        }
        let line = match desktop_brand::sync() {
            desktop_brand::Sync::Changed(msg) | desktop_brand::Sync::Failed(msg) => {
                format!("desktop wordmark: {msg}")
            }
            desktop_brand::Sync::Ok
            | desktop_brand::Sync::Skip(_)
            | desktop_brand::Sync::Unsupported(_) => String::new(),
        };
        if !line.is_empty() && line != last {
            log::append(&Paths::keeper_log(), &line);
        }
        last = line;
        thread::sleep(Duration::from_secs(120));
    }
    Ok(())
}

fn path_watch() -> anyhow::Result<()> {
    thread::sleep(Duration::from_secs(10));
    let mut leaks = 0u32;
    let mut last_repair = Instant::now() - PATH_REPAIR_GAP;
    let mut reported = false;

    loop {
        if !Paths::off_file().is_file() && !pause::is_paused() {
            let config = egress::load();
            if config.manual_warp() && warp::find_warp_cli().is_some() {
                let connected = warp::status().map(|s| s.connected).unwrap_or(false);
                if connected && let Some(trace) = warp::trace(&config.warp_scope, 6) {
                    egress::record_path(&trace);
                    if trace.warp == "off" {
                        leaks += 1;
                        if !reported {
                            reported = true;
                            log::append(
                                &Paths::keeper_log(),
                                "WARP says Connected, but traffic is leaving with your own IP \
                                     (warp=off). Blocking OpenCode traffic and repairing WARP.",
                            );
                        }
                        if leaks >= 2
                            && last_repair.elapsed() >= PATH_REPAIR_GAP
                            && !pause::is_paused()
                        {
                            last_repair = Instant::now();
                            if warp::repair_leaking(&config.warp_scope) {
                                leaks = 0;
                                reported = false;
                            }
                        }
                    } else if trace.warp == "on" || trace.warp == "plus" {
                        if reported {
                            log::append(&Paths::keeper_log(), "traffic goes through WARP again");
                        }
                        leaks = 0;
                        reported = false;
                    }
                }
            }
        }
        thread::sleep(PATH_CHECK);
    }
}
