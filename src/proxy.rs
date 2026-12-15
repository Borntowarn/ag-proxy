//! Strict fail-closed local loopback proxy (127.0.0.1:53129).
//!
//! Policy:
//! - Loopback targets (`localhost`, `127.0.0.1`, `::1`, `127.0.0.0/8`) connect directly
//!   (Electron <-> language_server IPC). Self-loops to our own listener port are rejected.
//! - Everything else goes STRICTLY through the configured upstream proxy (`Config::load().upstream`),
//!   sending hostnames untouched (remote DNS).
//! - Zero direct fallback, zero local DNS resolution for target hosts. On missing/broken upstream,
//!   writes `HTTP/1.1 502 Bad Gateway\r\n\r\n` and closes.

use std::fs;
use std::io::{self, Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use crate::config::Config;
use crate::paths;
use crate::upstream;

pub const LISTEN_IP: &str = "127.0.0.1";
pub const DEFAULT_PORT: u16 = 53129;
const FALLBACK_PORTS: [u16; 6] = [43129, 44129, 45129, 46129, 47129, 48129];

const REQUEST_IDLE: Duration = Duration::from_secs(120);
const LOOPBACK_CONNECT_BUDGET: Duration = Duration::from_secs(3);
const REBIND_EVERY: Duration = Duration::from_secs(15);

const RESP_ESTABLISHED: &[u8] = b"HTTP/1.1 200 Connection Established\r\n\r\n";
const RESP_BAD_GATEWAY: &[u8] = b"HTTP/1.1 502 Bad Gateway\r\n\r\n";
const RESP_NOT_ALLOWED: &[u8] = b"HTTP/1.1 405 Method Not Allowed\r\n\r\n";

static BOUND_PORT: AtomicU16 = AtomicU16::new(0);
static BOUND: AtomicBool = AtomicBool::new(false);

fn valid_slot_port(port: u16) -> bool {
    port == DEFAULT_PORT || FALLBACK_PORTS.contains(&port)
}

pub fn port() -> u16 {
    let p = BOUND_PORT.load(Ordering::Relaxed);
    if p != 0 {
        return p;
    }
    fs::read_to_string(paths::port_file())
        .ok()
        .and_then(|s| s.trim().parse::<u16>().ok())
        .filter(|p| valid_slot_port(*p))
        .unwrap_or(DEFAULT_PORT)
}

pub fn url_at(p: u16) -> String {
    format!("http://{LISTEN_IP}:{p}")
}

pub fn proxy_url() -> String {
    url_at(port())
}

fn addr_at(p: u16) -> SocketAddr {
    SocketAddr::from((LISTEN_IP.parse::<Ipv4Addr>().unwrap(), p))
}

pub fn listener_answers() -> bool {
    TcpStream::connect_timeout(&addr_at(port()), Duration::from_millis(600)).is_ok()
}

pub fn wait_for_listener(budget: Duration) -> Option<u16> {
    let deadline = Instant::now() + budget;
    loop {
        let p = port();
        if TcpStream::connect_timeout(&addr_at(p), Duration::from_millis(400)).is_ok() {
            return Some(p);
        }
        if Instant::now() >= deadline {
            return None;
        }
        thread::sleep(Duration::from_millis(200));
    }
}

fn adopt_port(p: u16) {
    BOUND_PORT.store(p, Ordering::Relaxed);
    if cfg!(test) {
        return;
    }
    let file = paths::port_file();
    if p == DEFAULT_PORT {
        let _ = fs::remove_file(file);
    } else {
        if let Some(dir) = file.parent() {
            let _ = fs::create_dir_all(dir);
        }
        let _ = fs::write(file, p.to_string());
    }
}

pub fn is_loopback_host(host: &str) -> bool {
    let clean = host
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .trim_end_matches('.');
    if clean.eq_ignore_ascii_case("localhost") {
        return true;
    }
    match clean.parse::<IpAddr>() {
        Ok(ip) => ip.is_loopback(),
        Err(_) => false,
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Request {
    Connect(String, u16),
    Http(String, u16, Vec<u8>),
    Malformed,
    Gone,
}

fn parse_connect(head: &str) -> Option<(String, u16)> {
    let line = head.lines().next()?;
    let mut parts = line.split_whitespace();
    if !parts.next()?.eq_ignore_ascii_case("CONNECT") {
        return None;
    }
    let target = parts.next()?;
    let (host, port_str) = target.rsplit_once(':')?;
    let host = host.trim_start_matches('[').trim_end_matches(']');
    if host.is_empty() {
        return None;
    }
    let port: u16 = port_str.parse().ok()?;
    if port == 0 {
        return None;
    }
    Some((host.to_string(), port))
}

fn parse_plain_http(head: &str) -> Option<(String, u16, Vec<u8>)> {
    let mut lines = head.split("\r\n");
    let first = lines.next()?;
    let mut parts = first.split_whitespace();
    let method = parts.next()?;
    let uri = parts.next()?;
    let version = parts.next()?;
    if parts.next().is_some()
        || method.eq_ignore_ascii_case("CONNECT")
        || !version.starts_with("HTTP/1.")
    {
        return None;
    }
    let rest = uri.strip_prefix("http://")?;
    let (authority, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    let (host, port) = if let Some(stripped) = authority.strip_prefix('[') {
        let (h, tail) = stripped.split_once(']')?;
        let p = if let Some(p_str) = tail.strip_prefix(':') {
            p_str.parse::<u16>().ok()?
        } else if tail.is_empty() {
            80
        } else {
            return None;
        };
        (h.to_string(), p)
    } else if let Some((h, p_str)) = authority.rsplit_once(':') {
        (h.to_string(), p_str.parse::<u16>().ok()?)
    } else {
        (authority.to_string(), 80)
    };
    if host.is_empty() || port == 0 {
        return None;
    }

    let mut rebuilt = String::with_capacity(head.len());
    rebuilt.push_str(method);
    rebuilt.push(' ');
    rebuilt.push_str(path);
    rebuilt.push(' ');
    rebuilt.push_str(version);
    rebuilt.push_str("\r\n");

    for line in lines {
        if line.is_empty() {
            break;
        }
        let lower = line.to_ascii_lowercase();
        if lower.starts_with("proxy-connection:") || lower.starts_with("proxy-authorization:") {
            continue;
        }
        rebuilt.push_str(line);
        rebuilt.push_str("\r\n");
    }
    rebuilt.push_str("\r\n");
    Some((host, port, rebuilt.into_bytes()))
}

fn read_request(sock: &mut impl Read) -> Request {
    let mut head = Vec::with_capacity(512);
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        if head.len() > 8 * 1024 {
            return Request::Malformed;
        }
        match sock.read(&mut byte) {
            Ok(0) | Err(_) => return Request::Gone,
            Ok(_) => head.push(byte[0]),
        }
    }
    let text = String::from_utf8_lossy(&head);
    if let Some((host, port)) = parse_connect(&text) {
        return Request::Connect(host, port);
    }
    if let Some((host, port, rewritten)) = parse_plain_http(&text) {
        return Request::Http(host, port, rewritten);
    }
    Request::Malformed
}

fn connect_loopback(host: &str, port: u16) -> io::Result<TcpStream> {
    let clean = host.trim_start_matches('[').trim_end_matches(']');
    if port == BOUND_PORT.load(Ordering::Relaxed) {
        return Err(io::Error::new(
            io::ErrorKind::ConnectionRefused,
            "self-loop to local proxy refused",
        ));
    }
    let ip: IpAddr = if clean.eq_ignore_ascii_case("localhost") {
        IpAddr::V4(Ipv4Addr::LOCALHOST)
    } else {
        clean
            .parse()
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?
    };
    TcpStream::connect_timeout(&SocketAddr::from((ip, port)), LOOPBACK_CONNECT_BUDGET)
}

fn splice(mut client: TcpStream, mut upstream: TcpStream) {
    for s in [&client, &upstream] {
        let _ = s.set_read_timeout(None);
        let _ = s.set_write_timeout(None);
    }
    let Ok(mut client_w) = client.try_clone() else {
        return;
    };
    let Ok(mut upstream_w) = upstream.try_clone() else {
        return;
    };
    let up = thread::spawn(move || {
        let moved = io::copy(&mut client, &mut upstream_w);
        match moved {
            Ok(_) => {
                let _ = upstream_w.shutdown(std::net::Shutdown::Write);
            }
            Err(_) => {
                let _ = upstream_w.shutdown(std::net::Shutdown::Both);
            }
        }
    });
    let _ = io::copy(&mut upstream, &mut client_w);
    let _ = client_w.shutdown(std::net::Shutdown::Write);
    thread::sleep(Duration::from_millis(50));
    let _ = client_w.shutdown(std::net::Shutdown::Both);
    let _ = up.join();
}

fn serve_client(mut client: TcpStream) {
    let _ = client.set_read_timeout(Some(REQUEST_IDLE));
    let (host, port, plain_http) = match read_request(&mut client) {
        Request::Connect(h, p) => (h, p, None),
        Request::Http(h, p, head) => (h, p, Some(head)),
        Request::Malformed => {
            let _ = client.write_all(RESP_NOT_ALLOWED);
            return;
        }
        Request::Gone => return,
    };

    if is_loopback_host(&host) {
        let Ok(mut target) = connect_loopback(&host, port) else {
            let _ = client.write_all(RESP_BAD_GATEWAY);
            return;
        };
        if let Some(head) = plain_http {
            if target.write_all(&head).is_err() {
                let _ = client.write_all(RESP_BAD_GATEWAY);
                return;
            }
        } else if client.write_all(RESP_ESTABLISHED).is_err() {
            return;
        }
        splice(client, target);
        return;
    }

    // Strict fail-closed: only proceed via the user-configured upstream proxy.
    let cfg = Config::load();
    let Some(raw_upstream) = cfg.upstream.as_deref() else {
        paths::log_line(&format!("502 {host}:{port}: апстрим-прокси не задан"));
        let _ = client.write_all(RESP_BAD_GATEWAY);
        return;
    };
    let up = match upstream::parse(raw_upstream) {
        Ok(u) => u,
        Err(err) => {
            paths::log_line(&format!("502 {host}:{port}: некорректный прокси ({err})"));
            let _ = client.write_all(RESP_BAD_GATEWAY);
            return;
        }
    };

    let mut upstream_sock = match upstream::open_tunnel(&up, &host, port, upstream::LIVE_OPEN_BUDGET)
    {
        Ok(sock) => sock,
        Err(err) => {
            paths::log_line(&format!(
                "502 {host}:{port} через {}: {err}",
                up.display_masked()
            ));
            let _ = client.write_all(RESP_BAD_GATEWAY);
            return;
        }
    };

    if let Some(head) = plain_http {
        if upstream_sock.write_all(&head).is_err() {
            let _ = client.write_all(RESP_BAD_GATEWAY);
            return;
        }
    } else if client.write_all(RESP_ESTABLISHED).is_err() {
        return;
    }

    splice(client, upstream_sock);
}

fn bind_listener() -> Result<TcpListener, String> {
    let preferred = port();
    for p in std::iter::once(preferred).chain(FALLBACK_PORTS.iter().copied()) {
        if let Ok(listener) = TcpListener::bind(addr_at(p)) {
            adopt_port(p);
            return Ok(listener);
        }
    }
    Err(format!(
        "не удалось занять порт {preferred} или резервные порты на 127.0.0.1"
    ))
}

pub fn run() -> Result<(), String> {
    let mut logged_err = false;
    let listener = loop {
        match bind_listener() {
            Ok(l) => break l,
            Err(e) => {
                if !logged_err {
                    paths::log_line(&format!("локальный прокси: {e}"));
                    logged_err = true;
                }
                thread::sleep(REBIND_EVERY);
            }
        }
    };
    BOUND.store(true, Ordering::Relaxed);
    paths::log_line(&format!("локальный прокси слушает 127.0.0.1:{}", port()));

    for stream in listener.incoming() {
        let Ok(stream) = stream else { continue };
        thread::spawn(move || serve_client(stream));
    }
    BOUND.store(false, Ordering::Relaxed);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loopback_detection_only_matches_local_loopback() {
        assert!(is_loopback_host("localhost"));
        assert!(is_loopback_host("127.0.0.1"));
        assert!(is_loopback_host("127.0.0.5"));
        assert!(is_loopback_host("[::1]"));
        assert!(!is_loopback_host("daily-cloudcode-pa.googleapis.com"));
        assert!(!is_loopback_host("192.168.1.1"));
    }

    #[test]
    fn plain_http_proxy_request_strips_proxy_headers() {
        let raw = "GET http://example.com:8080/test?a=1 HTTP/1.1\r\nHost: example.com:8080\r\nProxy-Connection: keep-alive\r\nProxy-Authorization: Basic abc\r\nUser-Agent: test\r\n\r\n";
        let (host, port, out) = parse_plain_http(raw).unwrap();
        assert_eq!(host, "example.com");
        assert_eq!(port, 8080);
        let text = String::from_utf8(out).unwrap();
        assert!(text.starts_with("GET /test?a=1 HTTP/1.1\r\n"));
        assert!(!text.contains("Proxy-Connection"));
        assert!(!text.contains("Proxy-Authorization"));
        assert!(text.contains("User-Agent: test\r\n"));
    }
}
