//! Upstream proxy client supporting HTTP CONNECT and SOCKS5 (remote DNS).
//! Target hostnames are NEVER resolved locally — always sent as hostnames to the upstream proxy.

use std::io::{self, Read, Write};
use std::net::{IpAddr, TcpStream, ToSocketAddrs};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use rustls::pki_types::ServerName;
use rustls::{ClientConfig, ClientConnection, RootCertStore};

pub const LIVE_OPEN_BUDGET: Duration = Duration::from_secs(8);
pub const PROBE_BUDGET: Duration = Duration::from_secs(15);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Protocol {
    Http,
    Socks5,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Upstream {
    pub protocol: Protocol,
    pub host: String,
    pub port: u16,
    pub auth: Option<(String, String)>,
}

#[derive(Debug, Clone)]
pub struct ProbeResult {
    pub exit_ip: String,
    pub exit_loc: String,
    pub trace_ms: u128,
    pub cloudcode_status: String,
    pub cloudcode_region_blocked: bool,
    pub cloudcode_ms: u128,
}

impl Upstream {
    pub fn display_masked(&self) -> String {
        let scheme = match self.protocol {
            Protocol::Http => "http",
            Protocol::Socks5 => "socks5h",
        };
        let host = if self.host.contains(':') {
            format!("[{}]", self.host)
        } else {
            self.host.clone()
        };
        match &self.auth {
            Some((user, _)) => format!("{scheme}://{user}:***@{host}:{}", self.port),
            None => format!("{scheme}://{host}:{}", self.port),
        }
    }

    pub fn as_url(&self) -> String {
        let scheme = match self.protocol {
            Protocol::Http => "http",
            Protocol::Socks5 => "socks5h",
        };
        let host = if self.host.contains(':') {
            format!("[{}]", self.host)
        } else {
            self.host.clone()
        };
        match &self.auth {
            Some((user, pass)) => format!("{scheme}://{user}:{pass}@{host}:{}", self.port),
            None => format!("{scheme}://{host}:{}", self.port),
        }
    }
}

pub fn parse(input: &str) -> Result<Upstream, String> {
    let raw = input.trim();
    if raw.is_empty() {
        return Err("пустая строка".to_string());
    }
    let (protocol, rest) = if let Some(r) = raw.strip_prefix("http://") {
        (Protocol::Http, r)
    } else if let Some(r) = raw.strip_prefix("socks5h://") {
        (Protocol::Socks5, r)
    } else if let Some(r) = raw.strip_prefix("socks5://") {
        (Protocol::Socks5, r)
    } else if raw.contains("://") {
        return Err("поддерживаются только http://, socks5:// или socks5h://".to_string());
    } else {
        (Protocol::Http, raw)
    };

    let (auth, hostport) = match rest.rsplit_once('@') {
        Some((a, hp)) => {
            let (user, pass) = a
                .split_once(':')
                .ok_or_else(|| "логин без пароля — нужно логин:пароль@хост:порт".to_string())?;
            if user.is_empty() {
                return Err("пустой логин в прокси".to_string());
            }
            (Some((user.to_string(), pass.to_string())), hp)
        }
        None => (None, rest),
    };

    let hostport = hostport.trim_end_matches('/');
    let (host, port_str) = if let Some(stripped) = hostport.strip_prefix('[') {
        let (h, tail) = stripped
            .split_once(']')
            .ok_or_else(|| "незакрытая скобка IPv6 адреса".to_string())?;
        let p = tail
            .strip_prefix(':')
            .ok_or_else(|| "не указан порт — нужно [хост]:порт".to_string())?;
        (h, p)
    } else {
        hostport
            .rsplit_once(':')
            .ok_or_else(|| "не указан порт — нужно хост:порт".to_string())?
    };

    if host.is_empty() {
        return Err("не указан адрес".to_string());
    }
    let port: u16 = port_str
        .parse()
        .map_err(|_| "порт должен быть числом от 1 до 65535".to_string())?;
    if port == 0 {
        return Err("порт не может быть 0".to_string());
    }

    Ok(Upstream {
        protocol,
        host: host.to_string(),
        port,
        auth,
    })
}

fn base64_encode(data: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let n = ((chunk[0] as u32) << 16)
            | ((*chunk.get(1).unwrap_or(&0) as u32) << 8)
            | (*chunk.get(2).unwrap_or(&0) as u32);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(A[((n >> (18 - 6 * i)) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

fn connect_upstream(host: &str, port: u16, deadline: Instant) -> Result<TcpStream, String> {
    let addrs: Vec<_> = (host, port)
        .to_socket_addrs()
        .map_err(|e| format!("адрес прокси не разрешается: {e}"))?
        .collect();
    if addrs.is_empty() {
        return Err("адрес прокси не разрешается".to_string());
    }
    let mut last = "таймаут подключения".to_string();
    for addr in addrs {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        match TcpStream::connect_timeout(&addr, left) {
            Ok(sock) => return Ok(sock),
            Err(e) => last = e.to_string(),
        }
    }
    Err(format!("прокси недоступен: {last}"))
}

fn set_remaining_timeouts(sock: &TcpStream, deadline: Instant) -> Result<(), String> {
    let left = deadline.saturating_duration_since(Instant::now());
    if left.is_zero() {
        return Err("прокси не ответил вовремя".to_string());
    }
    sock.set_read_timeout(Some(left)).ok();
    sock.set_write_timeout(Some(left)).ok();
    Ok(())
}

fn format_target_host(host: &str) -> String {
    let clean = host.trim_start_matches('[').trim_end_matches(']');
    if clean.contains(':') {
        format!("[{clean}]")
    } else {
        clean.to_string()
    }
}

fn open_http_connect(
    up: &Upstream,
    target_host: &str,
    target_port: u16,
    deadline: Instant,
) -> Result<TcpStream, String> {
    let mut sock = connect_upstream(&up.host, up.port, deadline)?;
    set_remaining_timeouts(&sock, deadline)?;

    let target = format!("{}:{}", format_target_host(target_host), target_port);
    let mut req = format!("CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n");
    if let Some((user, pass)) = &up.auth {
        let token = base64_encode(format!("{user}:{pass}").as_bytes());
        req.push_str(&format!("Proxy-Authorization: Basic {token}\r\n"));
    }
    req.push_str("\r\n");
    sock.write_all(req.as_bytes())
        .map_err(|e| format!("ошибка записи CONNECT: {e}"))?;

    let mut head = Vec::with_capacity(512);
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        if head.len() >= 8192 {
            return Err("слишком длинный ответ CONNECT от прокси".to_string());
        }
        match sock.read(&mut byte) {
            Ok(0) => return Err("прокси закрыл соединение при CONNECT".to_string()),
            Ok(_) => head.push(byte[0]),
            Err(e) => return Err(format!("ошибка чтения ответа CONNECT: {e}")),
        }
    }

    let text = String::from_utf8_lossy(&head);
    let status_line = text.lines().next().unwrap_or("");
    let code = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or(0);
    if !(200..300).contains(&code) {
        return Err(format!("прокси отклонил CONNECT: {status_line}"));
    }
    Ok(sock)
}

fn build_socks5_connect_packet(target_host: &str, target_port: u16) -> Result<Vec<u8>, String> {
    let clean = target_host.trim_start_matches('[').trim_end_matches(']');
    let mut req = Vec::with_capacity(7 + clean.len());
    req.push(0x05); // VER
    req.push(0x01); // CMD = CONNECT
    req.push(0x00); // RSV
    if let Ok(ip) = clean.parse::<IpAddr>() {
        match ip {
            IpAddr::V4(v4) => {
                req.push(0x01);
                req.extend_from_slice(&v4.octets());
            }
            IpAddr::V6(v6) => {
                req.push(0x04);
                req.extend_from_slice(&v6.octets());
            }
        }
    } else {
        let bytes = clean.as_bytes();
        if bytes.is_empty() || bytes.len() > 255 {
            return Err("некорректная длина домена для SOCKS5".to_string());
        }
        req.push(0x03); // ATYP = DOMAINNAME (remote DNS)
        req.push(bytes.len() as u8);
        req.extend_from_slice(bytes);
    }
    req.extend_from_slice(&target_port.to_be_bytes());
    Ok(req)
}

fn open_socks5(
    up: &Upstream,
    target_host: &str,
    target_port: u16,
    deadline: Instant,
) -> Result<TcpStream, String> {
    let mut sock = connect_upstream(&up.host, up.port, deadline)?;
    set_remaining_timeouts(&sock, deadline)?;

    // 1. Method negotiation
    let greeting: &[u8] = if up.auth.is_some() {
        &[0x05, 0x02, 0x00, 0x02]
    } else {
        &[0x05, 0x01, 0x00]
    };
    sock.write_all(greeting)
        .map_err(|e| format!("SOCKS5 greeting write: {e}"))?;

    let mut method_resp = [0u8; 2];
    sock.read_exact(&mut method_resp)
        .map_err(|e| format!("SOCKS5 method read: {e}"))?;
    if method_resp[0] != 0x05 {
        return Err(format!("некорректная версия SOCKS: {}", method_resp[0]));
    }
    match method_resp[1] {
        0x00 => {}
        0x02 => {
            let Some((user, pass)) = &up.auth else {
                return Err("SOCKS5 требует логин/пароль".to_string());
            };
            let u = user.as_bytes();
            let p = pass.as_bytes();
            if u.len() > 255 || p.len() > 255 {
                return Err("слишком длинный логин или пароль для SOCKS5".to_string());
            }
            let mut auth_pkt = Vec::with_capacity(3 + u.len() + p.len());
            auth_pkt.push(0x01); // subnegotiation version
            auth_pkt.push(u.len() as u8);
            auth_pkt.extend_from_slice(u);
            auth_pkt.push(p.len() as u8);
            auth_pkt.extend_from_slice(p);
            sock.write_all(&auth_pkt)
                .map_err(|e| format!("SOCKS5 auth write: {e}"))?;
            let mut auth_resp = [0u8; 2];
            sock.read_exact(&mut auth_resp)
                .map_err(|e| format!("SOCKS5 auth read: {e}"))?;
            if auth_resp[1] != 0x00 {
                return Err("SOCKS5 отклонил логин/пароль".to_string());
            }
        }
        0xff => return Err("SOCKS5 не принял метод авторизации".to_string()),
        m => return Err(format!("неподдерживаемый метод SOCKS5: 0x{m:02x}")),
    }

    // 2. CONNECT request (always ATYP=0x03 for domains -> remote DNS)
    let connect_pkt = build_socks5_connect_packet(target_host, target_port)?;
    sock.write_all(&connect_pkt)
        .map_err(|e| format!("SOCKS5 CONNECT write: {e}"))?;

    let mut hdr = [0u8; 4];
    sock.read_exact(&mut hdr)
        .map_err(|e| format!("SOCKS5 reply read: {e}"))?;
    if hdr[0] != 0x05 {
        return Err(format!("некорректный ответ SOCKS5: {}", hdr[0]));
    }
    // Drain BND.ADDR + BND.PORT before reporting status so stream is aligned.
    match hdr[3] {
        0x01 => {
            let mut tail = [0u8; 4 + 2];
            sock.read_exact(&mut tail)
                .map_err(|e| format!("SOCKS5 IPv4 tail read: {e}"))?;
        }
        0x04 => {
            let mut tail = [0u8; 16 + 2];
            sock.read_exact(&mut tail)
                .map_err(|e| format!("SOCKS5 IPv6 tail read: {e}"))?;
        }
        0x03 => {
            let mut len_buf = [0u8; 1];
            sock.read_exact(&mut len_buf)
                .map_err(|e| format!("SOCKS5 domain len read: {e}"))?;
            let mut tail = vec![0u8; (len_buf[0] as usize) + 2];
            sock.read_exact(&mut tail)
                .map_err(|e| format!("SOCKS5 domain tail read: {e}"))?;
        }
        a => return Err(format!("неизвестный ATYP в ответе SOCKS5: 0x{a:02x}")),
    }

    if hdr[1] != 0x00 {
        let reason = match hdr[1] {
            0x01 => "general SOCKS server failure",
            0x02 => "connection not allowed by ruleset",
            0x03 => "network unreachable",
            0x04 => "host unreachable",
            0x05 => "connection refused",
            0x06 => "TTL expired",
            0x07 => "command not supported",
            0x08 => "address type not supported",
            code => return Err(format!("SOCKS5 CONNECT отклонён (код 0x{code:02x})")),
        };
        return Err(format!("SOCKS5 CONNECT: {reason}"));
    }
    Ok(sock)
}

/// Opens a tunnel through the upstream proxy to `target_host:target_port`.
/// NEVER resolves `target_host` locally.
pub fn open_tunnel(
    up: &Upstream,
    target_host: &str,
    target_port: u16,
    budget: Duration,
) -> Result<TcpStream, String> {
    let deadline = Instant::now() + budget;
    match up.protocol {
        Protocol::Http => open_http_connect(up, target_host, target_port, deadline),
        Protocol::Socks5 => open_socks5(up, target_host, target_port, deadline),
    }
}

fn tls_client_config() -> Arc<ClientConfig> {
    static CFG: OnceLock<Arc<ClientConfig>> = OnceLock::new();
    CFG.get_or_init(|| {
        let roots = RootCertStore {
            roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
        };
        let mut cfg = ClientConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .expect("TLS protocol versions")
        .with_root_certificates(roots)
        .with_no_client_auth();
        cfg.alpn_protocols = vec![b"http/1.1".to_vec()];
        Arc::new(cfg)
    })
    .clone()
}

fn https_over_upstream(
    up: &Upstream,
    host: &str,
    request: &str,
    budget: Duration,
) -> Result<String, String> {
    let mut sock = open_tunnel(up, host, 443, budget)?;
    sock.set_read_timeout(Some(budget)).ok();
    sock.set_write_timeout(Some(budget)).ok();
    let server_name =
        ServerName::try_from(host.to_string()).map_err(|e| format!("SNI {host}: {e}"))?;
    let mut tls =
        ClientConnection::new(tls_client_config(), server_name).map_err(|e| e.to_string())?;
    let mut stream = rustls::Stream::new(&mut tls, &mut sock);
    stream
        .write_all(request.as_bytes())
        .map_err(|e| format!("TLS write {host}: {e}"))?;
    let mut resp = Vec::new();
    let mut buf = [0u8; 2048];
    loop {
        match stream.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                resp.extend_from_slice(&buf[..n]);
                if resp.len() >= 32 * 1024 {
                    break;
                }
            }
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) && !resp.is_empty() =>
            {
                break;
            }
            Err(e) if resp.is_empty() => return Err(format!("TLS read {host}: {e}")),
            Err(_) => break,
        }
    }
    Ok(String::from_utf8_lossy(&resp).into_owned())
}

pub fn probe_proxy(up: &Upstream) -> Result<ProbeResult, String> {
    let t0 = Instant::now();
    let trace_req = "GET /cdn-cgi/trace HTTP/1.1\r\nHost: cloudflare.com\r\nAccept-Encoding: identity\r\nConnection: close\r\n\r\n";
    let trace_raw = https_over_upstream(up, "cloudflare.com", trace_req, PROBE_BUDGET)?;
    let trace_ms = t0.elapsed().as_millis();

    let mut exit_ip = String::new();
    let mut exit_loc = String::new();
    for line in trace_raw.lines() {
        if let Some(v) = line.strip_prefix("ip=") {
            exit_ip = v.trim().to_string();
        } else if let Some(v) = line.strip_prefix("loc=") {
            exit_loc = v.trim().to_string();
        }
    }
    if exit_ip.is_empty() {
        return Err("не удалось определить внешний IP через прокси".to_string());
    }

    let t1 = Instant::now();
    let cc_req = "POST /v1internal:loadCodeAssist HTTP/1.1\r\nHost: daily-cloudcode-pa.googleapis.com\r\nContent-Type: application/json\r\nContent-Length: 2\r\nAccept-Encoding: identity\r\nConnection: close\r\n\r\n{}";
    let cc_raw = https_over_upstream(
        up,
        "daily-cloudcode-pa.googleapis.com",
        cc_req,
        PROBE_BUDGET,
    )?;
    let cloudcode_ms = t1.elapsed().as_millis();

    let status_line = cc_raw
        .lines()
        .next()
        .unwrap_or("нет ответа")
        .trim()
        .to_string();
    let blocked = cc_raw
        .to_ascii_lowercase()
        .contains("user location is not supported");

    Ok(ProbeResult {
        exit_ip,
        exit_loc,
        trace_ms,
        cloudcode_status: status_line,
        cloudcode_region_blocked: blocked,
        cloudcode_ms,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_http_and_socks5_urls() {
        let a = parse("1.2.3.4:8080").unwrap();
        assert_eq!(a.protocol, Protocol::Http);
        assert_eq!(a.host, "1.2.3.4");
        assert_eq!(a.port, 8080);
        assert_eq!(a.auth, None);

        let b = parse("socks5://user:p@ss@proxy.example.com:1080/").unwrap();
        assert_eq!(b.protocol, Protocol::Socks5);
        assert_eq!(b.host, "proxy.example.com");
        assert_eq!(b.port, 1080);
        assert_eq!(b.auth, Some(("user".into(), "p@ss".into())));
        assert_eq!(
            b.display_masked(),
            "socks5h://user:***@proxy.example.com:1080"
        );

        let c = parse("socks5h://[::1]:1080").unwrap();
        assert_eq!(c.protocol, Protocol::Socks5);
        assert_eq!(c.host, "::1");
        assert_eq!(c.port, 1080);
    }

    #[test]
    fn socks5_packet_uses_domain_atyp_for_hostnames() {
        let pkt = build_socks5_connect_packet("daily-cloudcode-pa.googleapis.com", 443).unwrap();
        assert_eq!(pkt[0], 0x05);
        assert_eq!(pkt[1], 0x01);
        assert_eq!(pkt[3], 0x03);
        assert_eq!(pkt[4], 33);
        assert_eq!(&pkt[5..38], b"daily-cloudcode-pa.googleapis.com");
        assert_eq!(&pkt[38..40], &443u16.to_be_bytes());
    }
}
