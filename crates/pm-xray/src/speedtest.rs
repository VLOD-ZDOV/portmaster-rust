//! Node latency and VPN throughput checks.
//!
//! The latency check measures the TCP connect time to a node's address and
//! port, which works for any stored node without connecting to it. The
//! throughput check downloads a test payload through the local Xray inbound
//! proxy (SOCKS5 or HTTP), exercising the full VPN path: local inbound ->
//! Xray outbound -> remote server -> back.
//!
//! The throughput URL must be plain `http://` because the check tunnels raw
//! TCP through the local proxy without a TLS stack.

use std::io::{Read, Write};
use std::net::{IpAddr, TcpStream, ToSocketAddrs};
use std::process::Command;
use std::time::{Duration, Instant};

/// Latency check mode for Xray nodes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PingMode {
    #[default]
    Tcp,
    Icmp,
    Http,
}

impl PingMode {
    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "icmp" | "ping" => Self::Icmp,
            "http" | "https" | "http(s)" => Self::Http,
            _ => Self::Tcp,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Tcp => "tcp",
            Self::Icmp => "icmp",
            Self::Http => "http",
        }
    }
}

/// Default test payloads tried in order when no custom URL is configured.
/// All are plain-HTTP files of a few megabytes.
pub const DEFAULT_SPEEDTEST_URLS: [&str; 3] = [
    "http://speed.cloudflare.com/__down?bytes=5242880",
    "http://cachefly.cachefly.net/5mb.test",
    "http://speed.cloudflare.com/__down?bytes=1048576",
];

/// Result of a latency check against a node.
#[derive(Debug, Clone, serde::Serialize)]
pub struct LatencyResult {
    pub ok: bool,
    /// Probe mode actually used (`"tcp"`, `"icmp"`, or `"http"`).
    pub mode: String,
    /// Lowest round-trip time of the successful samples, in milliseconds.
    pub min_ms: u64,
    /// Average round-trip time of the successful samples, in milliseconds.
    pub avg_ms: u64,
    /// Number of successful samples.
    pub samples: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

fn format_host_port(address: &str, port: u16) -> String {
    let clean = address.trim().trim_start_matches('[').trim_end_matches(']');
    if clean.contains(':') {
        format!("[{clean}]:{port}")
    } else {
        format!("{clean}:{port}")
    }
}

fn finish_latency_samples(
    mode: PingMode,
    times: Vec<u64>,
    last_error: Option<String>,
) -> LatencyResult {
    if times.is_empty() {
        return LatencyResult {
            ok: false,
            mode: mode.as_str().to_string(),
            min_ms: 0,
            avg_ms: 0,
            samples: 0,
            error: Some(last_error.unwrap_or_else(|| "connection failed".to_string())),
        };
    }
    let min_ms = times.iter().copied().min().unwrap_or(0);
    let avg_ms = times.iter().sum::<u64>() / times.len() as u64;
    LatencyResult {
        ok: true,
        mode: mode.as_str().to_string(),
        min_ms,
        avg_ms,
        samples: times.len() as u32,
        error: None,
    }
}

/// Measures the TCP connect time to `address:port` with up to `samples`
/// attempts. Each attempt is limited by `timeout`.
pub fn check_latency(address: &str, port: u16, samples: u32, timeout: Duration) -> LatencyResult {
    check_latency_with_mode(address, port, PingMode::Tcp, samples, timeout, None)
}

/// Measures latency against `address:port` using `mode` (`tcp`, `icmp`, or `http`).
/// When `active_proxy` is `Some((inbound_port, is_socks))` in `Http` mode, traffic
/// is routed end-to-end through the active Xray inbound proxy.
pub fn check_latency_with_mode(
    address: &str,
    port: u16,
    mode: PingMode,
    samples: u32,
    timeout: Duration,
    active_proxy: Option<(u16, bool)>,
) -> LatencyResult {
    let samples = samples.clamp(1, 5);
    match mode {
        PingMode::Tcp => check_tcp_latency(address, port, samples, timeout),
        PingMode::Icmp => check_icmp_latency(address, samples, timeout),
        PingMode::Http => check_http_latency(address, port, samples, timeout, active_proxy),
    }
}

fn check_tcp_latency(address: &str, port: u16, samples: u32, timeout: Duration) -> LatencyResult {
    let target = format_host_port(address, port);
    let mut times = Vec::new();
    let mut last_error: Option<String> = None;
    for _ in 0..samples {
        let started = Instant::now();
        match connect_with_timeout(&target, timeout) {
            Ok(stream) => {
                drop(stream);
                times.push(started.elapsed().as_millis().max(1) as u64);
            }
            Err(error) => last_error = Some(error.to_string()),
        }
    }
    finish_latency_samples(PingMode::Tcp, times, last_error)
}

fn resolve_ping_ip(address: &str) -> Result<IpAddr, String> {
    let clean = address.trim().trim_start_matches('[').trim_end_matches(']');
    if let Ok(ip) = clean.parse::<IpAddr>() {
        return Ok(ip);
    }
    let addrs = (clean, 0)
        .to_socket_addrs()
        .map_err(|e| format!("DNS resolution failed: {e}"))?;
    let mut first_v6 = None;
    for sa in addrs {
        if sa.is_ipv4() {
            return Ok(sa.ip());
        }
        if first_v6.is_none() {
            first_v6 = Some(sa.ip());
        }
    }
    first_v6.ok_or_else(|| "no IP address resolved".to_string())
}

#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn decode_windows_oem_output(bytes: &[u8]) -> String {
    if let Ok(utf8) = std::str::from_utf8(bytes) {
        return utf8.to_string();
    }
    // Windows localized console `ping.exe` emits CP866 OEM bytes on Russian locales.
    let mut out = String::with_capacity(bytes.len());
    for &b in bytes {
        let ch = match b {
            0x00..=0x7F => b as char,
            0x80..=0x9F => char::from_u32(0x0410 + u32::from(b - 0x80)).unwrap_or('\u{FFFD}'),
            0xA0..=0xAF => char::from_u32(0x0430 + u32::from(b - 0xA0)).unwrap_or('\u{FFFD}'),
            0xE0..=0xEF => char::from_u32(0x0440 + u32::from(b - 0xE0)).unwrap_or('\u{FFFD}'),
            0xF0 => 'Ё',
            0xF1 => 'ё',
            _ => ' ',
        };
        out.push(ch);
    }
    out
}

pub(crate) fn parse_icmp_times_ms(output: &str) -> Vec<u64> {
    let mut out = Vec::new();
    for line in output.lines() {
        let lower = line.to_lowercase();
        for kw in ["time=", "time<", "время=", "время<", "zeit=", "temps="] {
            let Some(pos) = lower.find(kw) else {
                continue;
            };
            let rest = &lower[pos + kw.len()..];
            let rest = rest.trim_start();
            let mut num_end = 0;
            for (idx, ch) in rest.char_indices() {
                if ch.is_ascii_digit() || ch == '.' || ch == ',' {
                    num_end = idx + ch.len_utf8();
                } else {
                    break;
                }
            }
            if num_end == 0 {
                continue;
            }
            let unit = rest[num_end..].trim_start();
            if !(unit.starts_with("ms") || unit.starts_with("мс")) {
                continue;
            }
            let num_str = rest[..num_end].replace(',', ".");
            if let Ok(val) = num_str.parse::<f64>() {
                out.push((val.round() as u64).max(1));
                break;
            }
        }
    }
    out
}

fn check_icmp_latency(address: &str, samples: u32, timeout: Duration) -> LatencyResult {
    let ip = match resolve_ping_ip(address) {
        Ok(ip) => ip,
        Err(err) => return finish_latency_samples(PingMode::Icmp, Vec::new(), Some(err)),
    };
    let ip_str = ip.to_string();
    let timeout_ms = timeout.as_millis().max(200) as u64;

    #[cfg(windows)]
    let out = {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let mut cmd = Command::new("ping.exe");
        cmd.arg("-n")
            .arg(samples.to_string())
            .arg("-w")
            .arg(timeout_ms.to_string())
            .arg(&ip_str)
            .creation_flags(CREATE_NO_WINDOW);
        cmd.output()
    };

    #[cfg(not(windows))]
    let out = {
        let _ = timeout_ms;
        let timeout_secs = timeout.as_secs().max(1);
        let mut args = vec![
            "-n".to_string(),
            "-c".to_string(),
            samples.to_string(),
            "-i".to_string(),
            "0.2".to_string(),
            "-W".to_string(),
            timeout_secs.to_string(),
        ];
        if ip.is_ipv6() {
            args.push("-6".to_string());
        }
        args.push(ip_str.clone());
        Command::new("ping")
            .args(&args)
            .output()
            .or_else(|_| Command::new("/bin/ping").args(&args).output())
    };

    match out {
        Ok(res) => {
            #[cfg(windows)]
            let stdout = decode_windows_oem_output(&res.stdout);
            #[cfg(not(windows))]
            let stdout = String::from_utf8_lossy(&res.stdout).into_owned();
            let times = parse_icmp_times_ms(&stdout);
            if !times.is_empty() {
                finish_latency_samples(PingMode::Icmp, times, None)
            } else {
                #[cfg(windows)]
                let stderr = decode_windows_oem_output(&res.stderr).trim().to_string();
                #[cfg(not(windows))]
                let stderr = String::from_utf8_lossy(&res.stderr).trim().to_string();
                let msg = if !stderr.is_empty() {
                    stderr
                } else {
                    "ICMP echo timeout or permission denied".to_string()
                };
                finish_latency_samples(PingMode::Icmp, Vec::new(), Some(msg))
            }
        }
        Err(err) => finish_latency_samples(
            PingMode::Icmp,
            Vec::new(),
            Some(format!("failed to run ping: {err}")),
        ),
    }
}

fn check_http_latency(
    address: &str,
    port: u16,
    samples: u32,
    timeout: Duration,
    active_proxy: Option<(u16, bool)>,
) -> LatencyResult {
    let mut times = Vec::new();
    let mut last_error: Option<String> = None;

    if let Some((inbound_port, socks)) = active_proxy {
        for _ in 0..samples {
            let started = Instant::now();
            match http_probe_via_proxy(inbound_port, socks, timeout) {
                Ok(()) => times.push(started.elapsed().as_millis().max(1) as u64),
                Err(err) => last_error = Some(err),
            }
        }
        return finish_latency_samples(PingMode::Http, times, last_error);
    }

    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(timeout))
        .http_status_as_error(false)
        .tls_config(
            ureq::tls::TlsConfig::builder()
                .disable_verification(true)
                .build(),
        )
        .build()
        .into();

    let host_port = format_host_port(address, port);
    let tls_first = matches!(port, 443 | 8443 | 2053 | 2083 | 2087 | 2096);
    let primary_scheme = if tls_first { "https" } else { "http" };
    let fallback_scheme = if tls_first { "http" } else { "https" };

    for _ in 0..samples {
        let primary_url = format!("{primary_scheme}://{host_port}/");
        let started = Instant::now();
        match agent.head(&primary_url).call() {
            Ok(_) => {
                times.push(started.elapsed().as_millis().max(1) as u64);
                continue;
            }
            Err(primary_err) => {
                // Retry once with alternate scheme if peer speaks plain HTTP on TLS port (or vice versa).
                let fallback_url = format!("{fallback_scheme}://{host_port}/");
                let fb_start = Instant::now();
                match agent.head(&fallback_url).call() {
                    Ok(_) => times.push(fb_start.elapsed().as_millis().max(1) as u64),
                    Err(_) => last_error = Some(primary_err.to_string()),
                }
            }
        }
    }

    finish_latency_samples(PingMode::Http, times, last_error)
}

fn http_probe_via_proxy(inbound_port: u16, socks: bool, timeout: Duration) -> Result<(), String> {
    let mut stream = connect_with_timeout(&format!("127.0.0.1:{inbound_port}"), timeout)
        .map_err(|e| format!("local proxy unreachable: {e}"))?;
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));
    if socks {
        socks5_connect(&mut stream, "cp.cloudflare.com", 80)?;
    } else {
        http_connect(&mut stream, "cp.cloudflare.com", 80)?;
    }
    stream
        .write_all(b"GET /generate_204 HTTP/1.1\r\nHost: cp.cloudflare.com\r\nConnection: close\r\n\r\n")
        .map_err(|e| format!("HTTP probe write failed: {e}"))?;
    let mut buf = [0u8; 256];
    let n = stream
        .read(&mut buf)
        .map_err(|e| format!("HTTP probe read failed: {e}"))?;
    if n == 0 {
        return Err("empty HTTP probe response".to_string());
    }
    parse_http_status_code(&buf[..n])
        .ok_or_else(|| "invalid HTTP probe response".to_string())?;
    Ok(())
}

/// Result of a throughput check through the local Xray inbound proxy.
#[derive(Debug, Clone, serde::Serialize)]
pub struct SpeedtestResult {
    pub ok: bool,
    /// Download speed in bits per second over the VPN.
    pub download_bps: f64,
    /// Download speed in bytes per second.
    pub download_bytes_per_sec: f64,
    /// Bytes actually downloaded.
    pub download_bytes: u64,
    /// Total elapsed time of the successful download, in milliseconds.
    pub elapsed_ms: u64,
    /// The URL that was actually used (after fallbacks).
    pub url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Downloads from the first reachable URL in `urls` through the local Xray
/// inbound proxy, up to `max_bytes` or `timeout`, and measures the speed.
pub fn speedtest_via_proxy(
    inbound_port: u16,
    socks: bool,
    urls: &[String],
    max_bytes: u64,
    timeout: Duration,
) -> SpeedtestResult {
    let mut last_error = None;
    for url in urls {
        match download_through_proxy(inbound_port, socks, url, max_bytes, timeout) {
            Ok(result) => return result,
            Err(error) => last_error = Some(error),
        }
    }
    SpeedtestResult {
        ok: false,
        download_bps: 0.0,
        download_bytes_per_sec: 0.0,
        download_bytes: 0,
        elapsed_ms: 0,
        url: urls.first().cloned().unwrap_or_default(),
        error: Some(last_error.unwrap_or_else(|| "no test URL configured".to_string())),
    }
}

fn connect_with_timeout(target: &str, timeout: Duration) -> std::io::Result<TcpStream> {
    let addrs = target
        .to_socket_addrs()
        .map_err(|error| std::io::Error::new(error.kind(), error.to_string()))?;
    let mut last_error = None;
    for addr in addrs {
        match TcpStream::connect_timeout(&addr, timeout) {
            Ok(stream) => {
                let _ = stream.set_nodelay(true);
                return Ok(stream);
            }
            Err(error) => last_error = Some(error),
        }
    }
    Err(last_error.unwrap_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::AddrNotAvailable,
            "no address available",
        )
    }))
}

/// Splits a URL into (host, port, path) for plain http:// URLs.
fn parse_http_url(url: &str) -> Option<(String, u16, String)> {
    let rest = url.strip_prefix("http://")?;
    let (authority, path) = match rest.split_once('/') {
        Some((authority, path)) => (authority, format!("/{path}")),
        None => (rest, "/".to_string()),
    };
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) => (host.to_string(), port.parse().ok()?),
        None => (authority.to_string(), 80u16),
    };
    if host.is_empty() {
        return None;
    }
    Some((host, port, path))
}

fn parse_http_status_code(headers: &[u8]) -> Option<(u16, String)> {
    let line_end = find_subslice(headers, b"\r\n").unwrap_or(headers.len());
    let status_line = String::from_utf8_lossy(&headers[..line_end]).trim().to_string();
    let code = status_line
        .split_ascii_whitespace()
        .nth(1)?
        .parse::<u16>()
        .ok()?;
    Some((code, status_line))
}

fn download_through_proxy(
    inbound_port: u16,
    socks: bool,
    url: &str,
    max_bytes: u64,
    timeout: Duration,
) -> Result<SpeedtestResult, String> {
    let (host, port, path) =
        parse_http_url(url).ok_or_else(|| "test URL must be a plain http:// URL".to_string())?;
    let mut stream = connect_with_timeout(
        &format!("127.0.0.1:{inbound_port}"),
        Duration::from_millis(2500),
    )
    .map_err(|error| format!("local inbound proxy unreachable: {error}"))?;
    stream
        .set_read_timeout(Some(timeout))
        .map_err(|error| error.to_string())?;
    stream
        .set_write_timeout(Some(timeout))
        .map_err(|error| error.to_string())?;

    if socks {
        socks5_connect(&mut stream, &host, port)?;
    } else {
        http_connect(&mut stream, &host, port)?;
    }

    // Plain HTTP GET through the tunnel.
    let host_header = if port == 80 {
        host.clone()
    } else {
        format!("{host}:{port}")
    };
    let request = format!(
        "GET {path} HTTP/1.1\r\nHost: {host_header}\r\nUser-Agent: Portmaster-Speedtest\r\nConnection: close\r\n\r\n"
    );
    stream
        .write_all(request.as_bytes())
        .map_err(|error| format!("failed to send request: {error}"))?;

    let started = Instant::now();
    let mut transfer_started: Option<Instant> = None;
    let mut header_buf: Vec<u8> = Vec::new();
    let mut headers_done = false;
    let mut body_bytes: u64 = 0;
    let mut chunk = [0u8; 16 * 1024];
    loop {
        if started.elapsed() > timeout {
            break;
        }
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(read) => {
                if !headers_done {
                    header_buf.extend_from_slice(&chunk[..read]);
                    if let Some(pos) = find_subslice(&header_buf, b"\r\n\r\n") {
                        let header_end = pos + 4;
                        let (status_code, status_line) =
                            parse_http_status_code(&header_buf[..pos])
                                .ok_or_else(|| "invalid HTTP response status line".to_string())?;
                        if !(200..=299).contains(&status_code) {
                            return Err(format!("unexpected HTTP status: {status_line}"));
                        }
                        headers_done = true;
                        transfer_started = Some(Instant::now());
                        let initial = (header_buf.len() - header_end) as u64;
                        header_buf.clear();
                        body_bytes = body_bytes.saturating_add(initial).min(max_bytes);
                        if body_bytes >= max_bytes {
                            break;
                        }
                    } else if header_buf.len() > 64 * 1024 {
                        return Err("invalid response: headers too large".to_string());
                    }
                } else {
                    body_bytes = body_bytes.saturating_add(read as u64).min(max_bytes);
                    if body_bytes >= max_bytes {
                        break;
                    }
                }
            }
            Err(error) => {
                if !headers_done {
                    return Err(format!("download failed: {error}"));
                }
                // A timeout after some data arrived is fine: use what we got.
                break;
            }
        }
    }

    if !headers_done {
        return Err("no HTTP response received through the proxy".to_string());
    }
    let elapsed = transfer_started
        .map(|t| t.elapsed())
        .filter(|d| !d.is_zero())
        .unwrap_or_else(|| started.elapsed());
    if body_bytes == 0 || elapsed.is_zero() {
        return Err("download produced no data".to_string());
    }
    let seconds = elapsed.as_secs_f64();
    let bytes_per_sec = body_bytes as f64 / seconds;
    Ok(SpeedtestResult {
        ok: true,
        download_bps: bytes_per_sec * 8.0,
        download_bytes_per_sec: bytes_per_sec,
        download_bytes: body_bytes,
        elapsed_ms: elapsed.as_millis() as u64,
        url: url.to_string(),
        error: None,
    })
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

/// SOCKS5 handshake + CONNECT (no auth), like the exit-IP probe in the manager.
fn socks5_connect(stream: &mut TcpStream, host: &str, port: u16) -> Result<(), String> {
    stream
        .write_all(&[0x05, 0x01, 0x00])
        .map_err(|error| format!("SOCKS5 greeting failed: {error}"))?;
    let mut resp = [0u8; 2];
    stream
        .read_exact(&mut resp)
        .map_err(|error| format!("SOCKS5 greeting response failed: {error}"))?;
    if resp != [0x05, 0x00] {
        return Err("SOCKS5 proxy requires authentication (unsupported)".to_string());
    }

    let domain = host.as_bytes();
    if domain.len() > 255 {
        return Err("hostname too long for SOCKS5".to_string());
    }
    let mut req = Vec::with_capacity(7 + domain.len());
    req.extend_from_slice(&[0x05, 0x01, 0x00, 0x03, domain.len() as u8]);
    req.extend_from_slice(domain);
    req.extend_from_slice(&port.to_be_bytes());
    stream
        .write_all(&req)
        .map_err(|error| format!("SOCKS5 connect failed: {error}"))?;

    let mut reply_hdr = [0u8; 4];
    stream
        .read_exact(&mut reply_hdr)
        .map_err(|error| format!("SOCKS5 connect response failed: {error}"))?;
    if reply_hdr[1] != 0x00 {
        return Err(format!("SOCKS5 connect rejected with code {}", reply_hdr[1]));
    }
    match reply_hdr[3] {
        0x01 => {
            let mut skip = [0u8; 4 + 2];
            stream
                .read_exact(&mut skip)
                .map_err(|error| error.to_string())?;
        }
        0x03 => {
            let mut len = [0u8; 1];
            stream.read_exact(&mut len).map_err(|error| error.to_string())?;
            let mut skip = vec![0u8; len[0] as usize + 2];
            stream
                .read_exact(&mut skip)
                .map_err(|error| error.to_string())?;
        }
        0x04 => {
            let mut skip = [0u8; 16 + 2];
            stream
                .read_exact(&mut skip)
                .map_err(|error| error.to_string())?;
        }
        _ => return Err("SOCKS5 connect: unsupported address type".to_string()),
    }
    Ok(())
}

/// HTTP proxy CONNECT tunnel.
fn http_connect(stream: &mut TcpStream, host: &str, port: u16) -> Result<(), String> {
    let request = format!("CONNECT {host}:{port} HTTP/1.1\r\nHost: {host}:{port}\r\n\r\n");
    stream
        .write_all(request.as_bytes())
        .map_err(|error| format!("HTTP CONNECT failed: {error}"))?;
    let mut headers = Vec::new();
    let mut byte = [0u8; 1];
    loop {
        match stream.read(&mut byte) {
            Ok(0) => return Err("HTTP CONNECT proxy closed connection".to_string()),
            Ok(_) => {
                headers.push(byte[0]);
                if headers.ends_with(b"\r\n\r\n") {
                    break;
                }
                if headers.len() > 16 * 1024 {
                    return Err("HTTP CONNECT headers too large".to_string());
                }
            }
            Err(error) => return Err(format!("HTTP CONNECT response failed: {error}")),
        }
    }
    let Some((code, status_line)) = parse_http_status_code(&headers) else {
        return Err("HTTP CONNECT invalid status line".to_string());
    };
    if code != 200 {
        return Err(format!("HTTP CONNECT rejected: {status_line}"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn parses_plain_http_urls() {
        let (host, port, path) = parse_http_url("http://example.com/files/test.zip").unwrap();
        assert_eq!(host, "example.com");
        assert_eq!(port, 80);
        assert_eq!(path, "/files/test.zip");

        let (host, port, path) = parse_http_url("http://127.0.0.1:8080/x").unwrap();
        assert_eq!(host, "127.0.0.1");
        assert_eq!(port, 8080);
        assert_eq!(path, "/x");

        assert!(parse_http_url("https://example.com/x").is_none());
        assert!(parse_http_url("not a url").is_none());
    }

    #[test]
    fn latency_check_reports_unreachable_target() {
        // Port 1 on loopback is closed; the check must report an error.
        let result = check_latency("127.0.0.1", 1, 2, Duration::from_millis(300));
        assert!(!result.ok);
        assert!(result.error.is_some());
    }

    #[test]
    fn speedtest_without_proxy_fails_gracefully() {
        let urls = vec!["http://127.0.0.1:1/test.bin".to_string()];
        let result = speedtest_via_proxy(1, true, &urls, 1024, Duration::from_millis(300));
        assert!(!result.ok);
        assert!(result.error.is_some());
    }

    #[test]
    fn speedtest_via_http_connect_proxy_succeeds() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut req = [0u8; 512];
            let _ = stream.read(&mut req);
            stream
                .write_all(b"HTTP/1.1 200 Connection Established\r\nProxy-Agent: test\r\n\r\n")
                .unwrap();
            let _ = stream.read(&mut req);
            let body = vec![b'a'; 4096];
            let hdr = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", body.len());
            stream.write_all(hdr.as_bytes()).unwrap();
            stream.write_all(&body).unwrap();
        });

        let urls = vec!["http://example.com/payload.bin".to_string()];
        let result = speedtest_via_proxy(port, false, &urls, 8192, Duration::from_secs(2));
        handle.join().unwrap();
        assert!(result.ok, "unexpected error: {:?}", result.error);
        assert_eq!(result.download_bytes, 4096);
    }

    #[test]
    fn speedtest_http_fallback_skips_403_and_uses_200_mirror() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = std::thread::spawn(move || {
            for idx in 0..2 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut req = [0u8; 512];
                let _ = stream.read(&mut req);
                stream
                    .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                    .unwrap();
                let _ = stream.read(&mut req);
                if idx == 0 {
                    stream
                        .write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 9\r\n\r\nforbidden")
                        .unwrap();
                } else {
                    stream
                        .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2048\r\n\r\n")
                        .unwrap();
                    stream.write_all(&vec![b'b'; 2048]).unwrap();
                }
            }
        });

        let urls = vec![
            "http://bad.example/file".to_string(),
            "http://good.example/file".to_string(),
        ];
        let result = speedtest_via_proxy(port, false, &urls, 8192, Duration::from_secs(2));
        handle.join().unwrap();
        assert!(result.ok, "unexpected error: {:?}", result.error);
        assert_eq!(result.url, "http://good.example/file");
        assert_eq!(result.download_bytes, 2048);
    }

    #[test]
    fn speedtest_via_socks5_proxy_succeeds() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = [0u8; 512];
            let _ = stream.read(&mut buf);
            stream.write_all(&[0x05, 0x00]).unwrap();
            let _ = stream.read(&mut buf);
            stream
                .write_all(&[0x05, 0x00, 0x00, 0x01, 127, 0, 0, 1, 0, 80])
                .unwrap();
            let _ = stream.read(&mut buf);
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 1024\r\n\r\n")
                .unwrap();
            stream.write_all(&vec![b'c'; 1024]).unwrap();
        });

        let urls = vec!["http://example.com/test.bin".to_string()];
        let result = speedtest_via_proxy(port, true, &urls, 8192, Duration::from_secs(2));
        handle.join().unwrap();
        assert!(result.ok, "unexpected error: {:?}", result.error);
        assert_eq!(result.download_bytes, 1024);
    }

    #[test]
    fn parses_ping_mode_variants() {
        assert_eq!(PingMode::parse("tcp"), PingMode::Tcp);
        assert_eq!(PingMode::parse("ICMP"), PingMode::Icmp);
        assert_eq!(PingMode::parse("http"), PingMode::Http);
        assert_eq!(PingMode::parse("HTTPS"), PingMode::Http);
        assert_eq!(PingMode::parse("HTTP(S)"), PingMode::Http);
        assert_eq!(PingMode::parse("unknown"), PingMode::Tcp);
    }

    #[test]
    fn parses_icmp_output_across_locales() {
        let linux_out = "\
PING 1.1.1.1 (1.1.1.1) 56(84) bytes of data.
64 bytes from 1.1.1.1: icmp_seq=1 ttl=57 time=14.2 ms
64 bytes from 1.1.1.1: icmp_seq=2 ttl=57 time=15.8 ms";
        assert_eq!(parse_icmp_times_ms(linux_out), vec![14, 16]);

        let win_en = "\
Reply from 1.1.1.1: bytes=32 time<1ms TTL=57
Reply from 1.1.1.1: bytes=32 time=23ms TTL=57";
        assert_eq!(parse_icmp_times_ms(win_en), vec![1, 23]);

        let win_ru = "\
Ответ от 1.1.1.1: число байт=32 время=18мс TTL=57
Ответ от 1.1.1.1: число байт=32 время<1мс TTL=57";
        assert_eq!(parse_icmp_times_ms(win_ru), vec![18, 1]);
    }

    #[test]
    fn http_latency_probe_measures_local_listener() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = std::thread::spawn(move || {
            for _ in 0..2 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut buf = [0u8; 512];
                let _ = stream.read(&mut buf);
                stream
                    .write_all(b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\n\r\n")
                    .unwrap();
            }
        });

        let result = check_latency_with_mode(
            "127.0.0.1",
            port,
            PingMode::Http,
            2,
            Duration::from_secs(2),
            None,
        );
        handle.join().unwrap();
        assert!(result.ok, "http probe failed: {:?}", result.error);
        assert_eq!(result.mode, "http");
        assert_eq!(result.samples, 2);
        assert!(result.min_ms >= 1);
    }

    #[test]
    fn decodes_cp866_russian_windows_ping_output() {
        // CP866 bytes for "Ответ от 1.1.1.1: число байт=32 время=25мс TTL=57"
        let cp866: &[u8] = &[
            0x8E, 0xE2, 0xA2, 0xA5, 0xE2, b' ', 0xAE, 0xE2, b' ', b'1', b'.', b'1', b'.', b'1',
            b'.', b'1', b':', b' ', 0xE7, 0xA8, 0xE1, 0xAB, 0xAE, b' ', 0xA1, 0xA0, 0xA9, 0xE2,
            b'=', b'3', b'2', b' ', 0xA2, 0xE0, 0xA5, 0xAC, 0xEF, b'=', b'2', b'5', 0xAC, 0xE1,
            b' ', b'T', b'T', b'L', b'=', b'5', b'7',
        ];
        let decoded = decode_windows_oem_output(cp866);
        assert!(decoded.contains("время=25мс"), "decoded={decoded:?}");
        assert_eq!(parse_icmp_times_ms(&decoded), vec![25]);
    }
}
