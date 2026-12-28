//! Local HTTP/CONNECT proxy that keeps OpenCode on the selected egress.
//!
//! Listens on `127.0.0.1:41987`. WARP app-only mode tunnels through WARP's
//! SOCKS5 proxy on port 40000; whole-PC mode uses the WARP adapter's IPv6
//! address; Psiphon mode forwards to the Psiphon core's local HTTP proxy.
//! Proxied traffic is never allowed to fall back to the user's own connection.

use std::collections::HashMap;
use std::io;
use std::net::{IpAddr, SocketAddr, SocketAddrV6};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpSocket, TcpStream};
use tokio::sync::watch;
use url::Url;

use crate::core::{egress, log, paths, pause, psiphon};
use crate::warp;

const MAX_HEAD: usize = 65_536;
const NO_REAL_IP_REASON: &str = "opencode-keepr: WARP isn't protecting the connection right now, so OpenCode \
    was not sent out with your own IP. opencode-keepr is reconnecting WARP - try again in a minute";

pub fn is_opencode_host(host: &str) -> bool {
    let host = host.trim_matches(['[', ']']).to_ascii_lowercase();
    host == "opencode.ai"
        || host == "www.opencode.ai"
        || host == "api.opencode.ai"
        || host == "opencode.com"
        || host == "www.opencode.com"
        || host == "api.opencode.com"
        || host == "inference.opencode.ai"
        || host.ends_with(".opencode.ai")
        || host.ends_with(".opencode.com")
}

/// Bind the proxy and return the listener plus the actual address.
pub async fn bind(addr: SocketAddr) -> io::Result<(TcpListener, SocketAddr)> {
    let listener = TcpListener::bind(addr).await?;
    let local = listener.local_addr()?;
    Ok((listener, local))
}

/// Serve forever. The caller supervises restarts; dropping the runtime closes it.
pub async fn serve(listener: TcpListener) {
    let epoch = watch_epochs();
    loop {
        let (stream, _) = match listener.accept().await {
            Ok(pair) => pair,
            Err(_) => {
                tokio::time::sleep(Duration::from_millis(200)).await;
                continue;
            }
        };
        let epoch = epoch.clone();
        tokio::spawn(async move {
            let _ = handle_client(stream, epoch).await;
        });
    }
}

fn watch_epochs() -> watch::Receiver<u64> {
    let (tx, rx) = watch::channel(egress::epoch());
    tokio::spawn(async move {
        let mut last = *tx.borrow();
        loop {
            tokio::time::sleep(Duration::from_secs(1)).await;
            let now = egress::epoch();
            if now != last {
                last = now;
                if tx.send(now).is_err() {
                    break;
                }
            }
        }
    });
    rx
}

async fn handle_client(mut client: TcpStream, epoch: watch::Receiver<u64>) -> io::Result<()> {
    let _ = client.set_nodelay(true);
    let head = match tokio::time::timeout(Duration::from_secs(20), read_head(&mut client)).await {
        Ok(Ok(head)) => head,
        Ok(Err(err)) => return Err(err),
        Err(_) => return Ok(()),
    };
    let (raw_head, leftover) = head;
    let text = String::from_utf8_lossy(&raw_head);
    let mut lines = text.split("\r\n");
    let Some(request_line) = lines.next() else {
        return send_error(&mut client, 400, "Bad Request").await;
    };
    let mut parts = request_line.split_whitespace();
    let (Some(method), Some(target), Some(proto)) = (parts.next(), parts.next(), parts.next())
    else {
        return send_error(&mut client, 400, "Bad Request").await;
    };
    let method = method.to_ascii_uppercase();

    let mut headers: Vec<String> = Vec::new();
    for line in lines {
        if line.is_empty() {
            break;
        }
        if line.to_ascii_lowercase().starts_with("proxy-connection:") {
            continue;
        }
        headers.push(line.to_string());
    }

    if method == "CONNECT" {
        let (host, port) = match split_host_port(target, 443) {
            Ok(pair) => pair,
            Err(()) => return send_error(&mut client, 400, "Bad Request").await,
        };
        match open_upstream(&host, port).await {
            Ok(mut upstream) => {
                let _ = client
                    .write_all(format!("{proto} 200 Connection Established\r\n\r\n").as_bytes())
                    .await;
                if !leftover.is_empty() {
                    let _ = upstream.write_all(&leftover).await;
                }
                relay(client, upstream, epoch).await;
            }
            Err(err) => {
                let (code, reason) = route_error_reason(&host, &err);
                send_error(&mut client, code, &reason).await?;
            }
        }
        return Ok(());
    }

    let Ok(url) = Url::parse(target) else {
        return send_error(&mut client, 400, "Bad Request").await;
    };
    let Some(host) = url.host_str().map(str::to_string) else {
        return send_error(&mut client, 400, "Bad Request").await;
    };
    let port = url.port_or_known_default().unwrap_or(80);
    let mut path = url.path().to_string();
    if path.is_empty() {
        path.push('/');
    }
    if let Some(query) = url.query() {
        path.push('?');
        path.push_str(query);
    }

    match open_upstream(&host, port).await {
        Ok(mut upstream) => {
            // The Psiphon core is an HTTP proxy: it needs the absolute URL in
            // the request line, not the origin form. Other upstreams are the
            // origin server itself and keep the origin form.
            let request_target = if egress::load().is_psiphon() {
                target.to_string()
            } else {
                path.clone()
            };
            let mut request = format!("{method} {request_target} {proto}\r\n");
            for header in &headers {
                request.push_str(header);
                request.push_str("\r\n");
            }
            request.push_str("\r\n");
            let _ = upstream.write_all(request.as_bytes()).await;
            if !leftover.is_empty() {
                let _ = upstream.write_all(&leftover).await;
            }
            relay(client, upstream, epoch).await;
        }
        Err(err) => {
            let (code, reason) = route_error_reason(&host, &err);
            send_error(&mut client, code, &reason).await?;
        }
    }
    Ok(())
}

async fn read_head(stream: &mut TcpStream) -> io::Result<(Vec<u8>, Vec<u8>)> {
    let mut buffer = Vec::with_capacity(2048);
    let mut chunk = [0u8; 2048];
    loop {
        let read = stream.read(&mut chunk).await?;
        if read == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "client closed before the request header",
            ));
        }
        buffer.extend_from_slice(&chunk[..read]);
        if let Some(end) = find_head_end(&buffer) {
            let leftover = buffer[end..].to_vec();
            buffer.truncate(end);
            return Ok((buffer, leftover));
        }
        if buffer.len() > MAX_HEAD {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "request header too large",
            ));
        }
    }
}

fn find_head_end(buffer: &[u8]) -> Option<usize> {
    buffer
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .map(|i| i + 4)
}

fn split_host_port(target: &str, default_port: u16) -> Result<(String, u16), ()> {
    if let Ok(addr) = target.parse::<SocketAddr>() {
        return Ok((addr.ip().to_string(), addr.port()));
    }
    if let Some(rest) = target.strip_prefix('[') {
        let (host, tail) = rest.split_once(']').ok_or(())?;
        let port = tail
            .strip_prefix(':')
            .map(|port| port.parse::<u16>().map_err(|_| ()))
            .transpose()?
            .unwrap_or(default_port);
        return Ok((host.to_string(), port));
    }
    match target.rsplit_once(':') {
        Some((host, port)) if !host.is_empty() && !port.is_empty() => {
            let port = port.parse::<u16>().map_err(|_| ())?;
            Ok((host.to_string(), port))
        }
        Some(_) => Err(()),
        None => Ok((target.to_string(), default_port)),
    }
}

async fn relay(mut client: TcpStream, mut upstream: TcpStream, mut epoch: watch::Receiver<u64>) {
    let start = *epoch.borrow();
    tokio::select! {
        _ = tokio::io::copy_bidirectional(&mut client, &mut upstream) => {}
        _ = async {
            while epoch.changed().await.is_ok() {
                if *epoch.borrow() != start {
                    break;
                }
            }
        } => {}
    }
}

async fn send_error(stream: &mut TcpStream, code: u16, reason: &str) -> io::Result<()> {
    let reason = reason.split_whitespace().collect::<Vec<_>>().join(" ");
    let reason: String = reason.chars().take(220).collect();
    let message =
        format!("HTTP/1.1 {code} {reason}\r\nConnection: close\r\nContent-Length: 0\r\n\r\n");
    let _ = stream.write_all(message.as_bytes()).await;
    let _ = stream.shutdown().await;
    Ok(())
}

fn route_error_reason(host: &str, err: &RouteError) -> (u16, String) {
    if is_opencode_host(host) {
        (503, NO_REAL_IP_REASON.to_string())
    } else {
        (
            503,
            format!(
                "opencode-keepr: upstream unavailable ({err}) - check your internet / WARP connection"
            ),
        )
    }
}

#[derive(Debug)]
enum RouteError {
    NoRealIp(String),
    Unavailable(String),
}

impl std::fmt::Display for RouteError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RouteError::NoRealIp(text) | RouteError::Unavailable(text) => f.write_str(text),
        }
    }
}

impl From<io::Error> for RouteError {
    fn from(err: io::Error) -> Self {
        RouteError::Unavailable(err.to_string())
    }
}

/// How long a keeper trace record may age before the path counts as unproven.
/// The keeper's path watch traces every 20 seconds while it is active.
const PROVEN_MAX_AGE: u64 = 120;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Route {
    Socks,
    Pinned,
    FailClosed,
}

/// The only routes worth taking: WARP's SOCKS proxy (app-only) or a socket
/// pinned to the WARP adapter (whole-PC). Anything else fails closed.
fn route_decision(isolated: bool, socks_ok: bool, pinned_ok: bool) -> Route {
    if isolated {
        if socks_ok {
            Route::Socks
        } else if pinned_ok {
            Route::Pinned
        } else {
            Route::FailClosed
        }
    } else if pinned_ok {
        Route::Pinned
    } else {
        Route::FailClosed
    }
}

async fn open_upstream(host: &str, port: u16) -> Result<TcpStream, RouteError> {
    let clean = host.trim_matches(['[', ']']).to_ascii_lowercase();
    if clean == "127.0.0.1" || clean == "localhost" || clean == "::1" {
        return Ok(connect_direct(host, port, Duration::from_secs(10)).await?);
    }

    let config = egress::load();
    let opencode = is_opencode_host(&clean);

    // Psiphon mode: forward to the Psiphon core's HTTP proxy. The tunnel is
    // established (CONNECT) here so failures stay fail-closed; the REST of
    // the request handling differs from a direct origin connection.
    if config.is_psiphon() {
        let timeout = Duration::from_secs(10);
        let stream = match http_proxy_connect(psiphon::http_port(), host, port, timeout).await {
            Ok(stream) => stream,
            Err(err) => {
                log_throttled(
                    &clean,
                    format!("proxy: cannot reach {clean} through Psiphon: {err}"),
                );
                return Err(RouteError::NoRealIp(format!(
                    "Psiphon isn't answering ({err}); not sending this out with your own IP"
                )));
            }
        };
        return Ok(stream);
    }

    // Fail closed unless a fresh keeper trace proves the path leaves through
    // WARP. While paused the keeper writes no traces, so there only a record
    // that positively proves a leak blocks traffic.
    if pause::is_paused() {
        if opencode && config.isolated() && egress::path_leaking(120) {
            return Err(RouteError::NoRealIp(
                "WARP says connected but is sending traffic out with the real IP".into(),
            ));
        }
    } else if !config.is_psiphon() && !egress::path_proven(PROVEN_MAX_AGE) {
        // One synchronous refresh (egress_ip records the trace itself). The
        // 10 s budget matches the SOCKS attempt timeout: WARP's proxy-mode
        // handshake to the trace endpoints routinely takes longer than 4 s.
        // Psiphon mode skips this gate (its CONNECT above already failed
        // closed if the core wasn't answering).
        let scope = config.warp_scope.clone();
        let _ = tokio::task::spawn_blocking(move || warp::egress_ip(&scope, 10)).await;
        if !egress::path_proven(PROVEN_MAX_AGE) {
            log_throttled(
                &clean,
                format!(
                    "proxy: no fresh WARP trace proves the path for {clean}; \
                     not sending it out with your own IP"
                ),
            );
            return Err(RouteError::NoRealIp(
                "WARP hasn't proven it's carrying this connection yet, so it was not \
                 sent out with your own IP. opencode-keepr is reconnecting WARP - \
                 try again in a minute"
                    .into(),
            ));
        }
    }

    if config.isolated() {
        let attempts = if opencode { 3 } else { 1 };
        let timeout = if opencode {
            Duration::from_secs(10)
        } else {
            Duration::from_secs(4)
        };
        let mut last_error = String::new();
        let mut socks_stream = None;
        for attempt in 0..attempts {
            match socks5_connect(
                SocketAddr::from(([127, 0, 0, 1], warp::WARP_PROXY_PORT)),
                &clean,
                port,
                timeout,
            )
            .await
            {
                Ok(stream) => {
                    socks_stream = Some(stream);
                    break;
                }
                Err(err) => {
                    last_error = err.to_string();
                    if attempt + 1 < attempts {
                        tokio::time::sleep(Duration::from_secs(1)).await;
                    }
                }
            }
        }

        // WARP may be running as a full tunnel instead of proxy mode. Its adapter
        // is then up, so pinning to it still keeps traffic on WARP. Only worth
        // trying when the SOCKS route already failed.
        let mut pinned_stream = None;
        if socks_stream.is_none() {
            pinned_stream = match warp::local_v6() {
                Some(local) if paths::is_cloudflare_v6(&local) => {
                    pinned_connect(&clean, port, local).await.ok()
                }
                _ => None,
            };
        }

        return match route_decision(true, socks_stream.is_some(), pinned_stream.is_some()) {
            Route::Socks => Ok(socks_stream
                .take()
                .expect("route_decision(Socks) requires socks_ok")),
            Route::Pinned => Ok(pinned_stream
                .take()
                .expect("route_decision(Pinned) requires pinned_ok")),
            Route::FailClosed => {
                log_throttled(
                    &clean,
                    format!("proxy: cannot reach {clean} through WARP: {last_error}"),
                );
                Err(RouteError::NoRealIp(format!(
                    "WARP proxy isn't answering ({last_error}); not sending this out with your own IP"
                )))
            }
        };
    }

    // Whole-PC mode: only a socket pinned to the WARP adapter is trusted to
    // stay inside the tunnel; an unpinned direct socket is not.
    let mut pinned_stream = match warp::local_v6() {
        Some(local) if paths::is_cloudflare_v6(&local) => {
            pinned_connect(&clean, port, local).await.ok()
        }
        _ => None,
    };
    match route_decision(false, false, pinned_stream.is_some()) {
        Route::Pinned => Ok(pinned_stream
            .take()
            .expect("route_decision(Pinned) requires pinned_ok")),
        _ => {
            log_throttled(
                &clean,
                format!(
                    "proxy: WARP adapter is down or unreachable; not sending {clean} \
                     out with your own IP"
                ),
            );
            Err(RouteError::NoRealIp(
                "WARP's adapter is down; not sending this out with your own IP".into(),
            ))
        }
    }
}

async fn connect_direct(host: &str, port: u16, timeout: Duration) -> io::Result<TcpStream> {
    let host = host.trim_matches(['[', ']']);
    let connect = async {
        if let Ok(ip) = host.parse::<IpAddr>() {
            TcpStream::connect(SocketAddr::new(ip, port)).await
        } else {
            TcpStream::connect((host, port)).await
        }
    };
    let stream = tokio::time::timeout(timeout, connect)
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "connect timed out"))??;
    let _ = stream.set_nodelay(true);
    Ok(stream)
}

async fn pinned_connect(host: &str, port: u16, local: std::net::Ipv6Addr) -> io::Result<TcpStream> {
    let target = host.trim_matches(['[', ']']);
    let addrs: Vec<SocketAddr> = if let Ok(ip) = target.parse::<IpAddr>() {
        vec![SocketAddr::new(ip, port)]
    } else {
        tokio::time::timeout(
            Duration::from_secs(5),
            tokio::net::lookup_host((target, port)),
        )
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "DNS timed out"))??
        .collect()
    };

    let mut last = io::Error::new(io::ErrorKind::AddrNotAvailable, "no IPv6 address");
    for addr in addrs.into_iter().filter(SocketAddr::is_ipv6) {
        let socket = TcpSocket::new_v6()?;
        if socket
            .bind(SocketAddr::V6(SocketAddrV6::new(local, 0, 0, 0)))
            .is_err()
        {
            continue;
        }
        match tokio::time::timeout(Duration::from_secs(8), socket.connect(addr)).await {
            Ok(Ok(stream)) => {
                let _ = stream.set_nodelay(true);
                return Ok(stream);
            }
            Ok(Err(err)) => last = err,
            Err(_) => last = io::Error::new(io::ErrorKind::TimedOut, "connect timed out"),
        }
    }
    Err(last)
}

async fn socks5_connect(
    proxy: SocketAddr,
    host: &str,
    port: u16,
    timeout: Duration,
) -> io::Result<TcpStream> {
    let stream = connect_direct(&proxy.ip().to_string(), proxy.port(), timeout).await?;
    tokio::time::timeout(timeout, socks5_handshake(stream, host, port))
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "SOCKS5 handshake timed out"))?
}

async fn socks5_handshake(mut stream: TcpStream, host: &str, port: u16) -> io::Result<TcpStream> {
    stream.write_all(&[0x05, 0x01, 0x00]).await?;
    let mut reply = [0u8; 2];
    stream.read_exact(&mut reply).await?;
    if reply != [0x05, 0x00] {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "WARP's SOCKS5 proxy refused the handshake",
        ));
    }

    let mut request = vec![0x05, 0x01, 0x00];
    if let Ok(ip) = host.parse::<IpAddr>() {
        match ip {
            IpAddr::V4(ip) => {
                request.push(0x01);
                request.extend_from_slice(&ip.octets());
            }
            IpAddr::V6(ip) => {
                request.push(0x04);
                request.extend_from_slice(&ip.octets());
            }
        }
    } else {
        let bytes = host.as_bytes();
        if bytes.len() > 255 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "host name is too long for SOCKS5",
            ));
        }
        request.push(0x03);
        request.push(bytes.len() as u8);
        request.extend_from_slice(bytes);
    }
    request.extend_from_slice(&port.to_be_bytes());
    stream.write_all(&request).await?;

    let mut head = [0u8; 4];
    stream.read_exact(&mut head).await?;
    if head[0] != 0x05 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid SOCKS5 reply",
        ));
    }
    if head[1] != 0x00 {
        return Err(io::Error::new(
            io::ErrorKind::ConnectionRefused,
            format!(
                "WARP's SOCKS5 proxy refused the connection (code {})",
                head[1]
            ),
        ));
    }
    match head[3] {
        0x01 => {
            let mut skip = [0u8; 4 + 2];
            stream.read_exact(&mut skip).await?;
        }
        0x04 => {
            let mut skip = [0u8; 16 + 2];
            stream.read_exact(&mut skip).await?;
        }
        0x03 => {
            let mut len = [0u8; 1];
            stream.read_exact(&mut len).await?;
            let mut skip = vec![0u8; len[0] as usize + 2];
            stream.read_exact(&mut skip).await?;
        }
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid SOCKS5 address type",
            ));
        }
    }
    Ok(stream)
}

/// Open a tunnel through a local HTTP proxy (the Psiphon core) with CONNECT.
async fn http_proxy_connect(
    proxy_port: u16,
    host: &str,
    port: u16,
    timeout: Duration,
) -> io::Result<TcpStream> {
    let mut stream = connect_direct(
        &SocketAddr::from(([127, 0, 0, 1], proxy_port))
            .ip()
            .to_string(),
        proxy_port,
        timeout,
    )
    .await?;
    let target = if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    };
    let request = format!("CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n\r\n");
    stream.write_all(request.as_bytes()).await?;
    let mut head = Vec::with_capacity(256);
    let mut byte = [0u8; 1];
    let deadline = Instant::now() + timeout;
    loop {
        if Instant::now() >= deadline {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "HTTP proxy CONNECT timed out",
            ));
        }
        let read =
            tokio::time::timeout(Duration::from_millis(250), stream.read_exact(&mut byte)).await;
        match read {
            Ok(Ok(1)) => {
                head.push(byte[0]);
                if head.ends_with(b"\r\n\r\n") {
                    break;
                }
                if head.len() > 8192 {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "HTTP proxy CONNECT response too large",
                    ));
                }
            }
            Ok(Ok(_)) => {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "HTTP proxy closed during CONNECT",
                ));
            }
            Ok(Err(err)) => return Err(err),
            Err(_) => continue,
        }
    }
    let text = String::from_utf8_lossy(&head);
    let status = connect_status(&text);
    match status {
        Some(200..=299) => Ok(stream),
        Some(code) => Err(io::Error::new(
            io::ErrorKind::ConnectionRefused,
            format!("HTTP proxy CONNECT refused ({code})"),
        )),
        None => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "HTTP proxy CONNECT response is not HTTP",
        )),
    }
}

fn connect_status(head: &str) -> Option<u16> {
    head.lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse().ok())
}

fn log_throttled(host: &str, message: String) {
    static LAST: OnceLock<Mutex<HashMap<String, Instant>>> = OnceLock::new();
    let map = LAST.get_or_init(|| Mutex::new(HashMap::new()));
    let Ok(mut map) = map.lock() else {
        return;
    };
    let now = Instant::now();
    if map
        .get(host)
        .map(|last| now.duration_since(*last) < Duration::from_secs(30))
        .unwrap_or(false)
    {
        return;
    }
    map.insert(host.to_string(), now);
    log::append(&paths::Paths::keeper_log(), message);
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_opencode_hosts() {
        assert!(is_opencode_host("opencode.ai"));
        assert!(is_opencode_host("API.opencode.ai"));
        assert!(is_opencode_host("cdn.opencode.com"));
        assert!(!is_opencode_host("example.com"));
        assert!(!is_opencode_host("notopencode.ai"));
    }

    #[test]
    fn connect_response_status_parses() {
        assert_eq!(
            connect_status("HTTP/1.1 200 Connection Established\r\n\r\n"),
            Some(200)
        );
        assert_eq!(connect_status("HTTP/1.1 403 Forbidden\r\n\r\n"), Some(403));
        assert_eq!(connect_status("garbage\r\n\r\n"), None);
    }

    #[test]
    fn route_decision_fails_closed_without_a_warp_route() {
        // App-only: SOCKS first, then the pinned adapter, never direct.
        assert_eq!(route_decision(true, true, true), Route::Socks);
        assert_eq!(route_decision(true, true, false), Route::Socks);
        assert_eq!(route_decision(true, false, true), Route::Pinned);
        assert_eq!(route_decision(true, false, false), Route::FailClosed);
        // Whole-PC: only the pinned adapter counts; SOCKS is not attempted.
        assert_eq!(route_decision(false, true, true), Route::Pinned);
        assert_eq!(route_decision(false, false, true), Route::Pinned);
        assert_eq!(route_decision(false, true, false), Route::FailClosed);
        assert_eq!(route_decision(false, false, false), Route::FailClosed);
    }

    #[test]
    fn splits_connect_targets() {
        assert_eq!(
            split_host_port("example.com:443", 443).unwrap(),
            ("example.com".into(), 443)
        );
        assert_eq!(
            split_host_port("[2606:4700::1]:443", 443).unwrap(),
            ("2606:4700::1".into(), 443)
        );
        assert_eq!(
            split_host_port("example.com", 443).unwrap(),
            ("example.com".into(), 443)
        );
    }

    #[test]
    fn finds_header_end() {
        assert_eq!(find_head_end(b"GET / HTTP/1.1\r\n\r\nbody"), Some(18));
    }

    /// Live smoke test for the whole CONNECT -> WARP SOCKS5 -> Cloudflare path.
    /// Run with: cargo test live_trace_through_warp_proxy -- --ignored --nocapture
    #[test]
    #[ignore = "requires Cloudflare WARP running in proxy mode and internet access"]
    fn live_trace_through_warp_proxy() {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("runtime");
        let (listener, local) = runtime
            .block_on(bind(SocketAddr::from(([127, 0, 0, 1], 0))))
            .expect("bind ephemeral proxy");
        runtime.spawn(serve(listener));

        let output = std::process::Command::new("curl.exe")
            .args([
                "-x",
                &format!("http://127.0.0.1:{}", local.port()),
                "-s",
                "-m",
                "30",
                "https://opencode.ai/cdn-cgi/trace",
            ])
            .stdin(std::process::Stdio::null())
            .output()
            .expect("run curl");
        let text = String::from_utf8_lossy(&output.stdout);
        assert!(
            text.contains("warp=on") || text.contains("warp=plus"),
            "expected WARP trace through the proxy, got: {text:?} (stderr: {})",
            String::from_utf8_lossy(&output.stderr)
        );
        runtime.shutdown_background();
    }
}
