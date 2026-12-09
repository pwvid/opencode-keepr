//! `opencode-keepr --lane ...`: the OpenCode launcher shim.
//!
//! Launches the real OpenCode CLI (or Desktop) through an ephemeral local
//! proxy, unless opencode-keepr is off or the command is informational.

use std::net::{SocketAddr, TcpStream};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

use crate::cli::Console;
use crate::core::opencode;
use crate::core::paths::Paths;
use crate::proxy;
use crate::warp;

const NO_STANDALONE: &[&str] = &["service", "upgrade", "update", "uninstall", "debug"];
const INFO_FLAGS: &[&str] = &["--help", "-h", "--version", "-v", "--completions"];

pub fn run(args: &[String]) -> u8 {
    let (desktop_mode, rest) = match args.first().map(String::as_str) {
        Some("--ouc-desktop") => (true, &args[1..]),
        _ => (false, args),
    };

    if desktop_mode {
        let Some(target) = opencode::find_desktop() else {
            return 1;
        };
        return launcher(&target, rest, true);
    }

    let _console = Console::open();

    let target = match opencode::find_cli() {
        Some(path) => path,
        None => {
            eprintln!("opencode CLI binary not found - set OUC_REAL_BIN or reinstall OpenCode.");
            return 1;
        }
    };

    launcher(&target, rest, false)
}

fn launcher(target: &Path, args: &[String], desktop: bool) -> u8 {
    let off = Paths::off_file().is_file();

    if off || (!desktop && !needs_tunnel(args)) {
        return run_child(target, args, None, !desktop, desktop);
    }

    if !tunnel_looks_available() {
        eprintln!(
            "[opencode-keepr] Network tunnel is not accessible (fail-closed strict mode is active).\n\
             Disable Strict Mode or run: opencode-keepr --doctor"
        );
        return 1;
    }

    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(err) => {
            eprintln!("[opencode-keepr] could not start the local proxy: {err}");
            return 1;
        }
    };

    let addr = SocketAddr::from(([127, 0, 0, 1], 0));
    let (listener, local) = match runtime.block_on(proxy::bind(addr)) {
        Ok(pair) => pair,
        Err(err) => {
            eprintln!("[opencode-keepr] could not start the local proxy: {err}");
            return 1;
        }
    };
    runtime.spawn(proxy::serve(listener));

    let proxy_url = format!("http://127.0.0.1:{}", local.port());
    run_child(target, args, Some(&proxy_url), !desktop, desktop)
}

fn run_child(
    target: &Path,
    args: &[String],
    proxy_url: Option<&str>,
    console: bool,
    desktop: bool,
) -> u8 {
    let mut command = if is_script(target) {
        let mut command =
            Command::new(std::env::var_os("COMSPEC").unwrap_or_else(|| "cmd.exe".into()));
        command.arg("/c").arg(target);
        command
    } else {
        Command::new(target)
    };

    let mut launch_args: Vec<String> = Vec::new();
    if let Some(proxy_url) = proxy_url {
        if desktop {
            launch_args.push(format!("--proxy-server={proxy_url}"));
        } else if needs_tunnel(args) && !has_standalone(args) {
            launch_args.push("--standalone".into());
        }
    }
    launch_args.extend(args.iter().cloned());
    command.args(&launch_args);

    if let Some(proxy_url) = proxy_url {
        for key in ["HTTPS_PROXY", "HTTP_PROXY", "https_proxy", "http_proxy"] {
            command.env(key, proxy_url);
        }
        command.env("NO_PROXY", "127.0.0.1,localhost,::1");
        command.env("no_proxy", "127.0.0.1,localhost,::1");
    }

    if console {
        command
            .stdin(Stdio::inherit())
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit());
    } else {
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
    }

    match command.status() {
        Ok(status) => status.code().unwrap_or(1) as u8,
        Err(err) => {
            eprintln!(
                "[opencode-keepr] could not launch {}: {err}",
                target.display()
            );
            1
        }
    }
}

fn is_script(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.eq_ignore_ascii_case("cmd") || ext.eq_ignore_ascii_case("bat"))
        .unwrap_or(false)
}

fn needs_tunnel(args: &[String]) -> bool {
    if args
        .iter()
        .any(|arg| INFO_FLAGS.contains(&arg.as_str()) || arg.starts_with("--completions="))
    {
        return false;
    }
    for arg in args {
        if !arg.starts_with('-') {
            return !NO_STANDALONE.contains(&arg.as_str());
        }
    }
    true
}

fn has_standalone(args: &[String]) -> bool {
    args.iter()
        .any(|arg| arg == "--standalone" || arg == "--server" || arg.starts_with("--server="))
}

fn warp_proxy_available() -> bool {
    TcpStream::connect_timeout(
        &SocketAddr::from(([127, 0, 0, 1], warp::WARP_PROXY_PORT)),
        Duration::from_millis(500),
    )
    .is_ok()
}

fn tunnel_looks_available() -> bool {
    let strict = std::env::var("OUC_STRICT_PROXY").as_deref() == Ok("1")
        || Paths::lane_dir().join("strict_proxy.flag").is_file();
    if !strict {
        return true;
    }
    let config = crate::core::egress::load();
    if config.isolated() && warp_proxy_available() {
        return true;
    }
    warp::local_v6().is_some()
}
