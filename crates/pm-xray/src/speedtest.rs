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
use std::net::{TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

/// Default test payloads tried in order when no custom URL is configured.
/// All are plain-HTTP files of a few megabytes.
pub const DEFAULT_SPEEDTEST_URLS: [&str; 3] = [
    "http://speed.cloudflare.com/__down?bytes=5242880",
    "http://cachefly.cachefly.net/5mb.test",
    "http://speed.cloudflare.com/__down?bytes=1048576",
];

/// Result of a TCP latency check against a node.
#[derive(Debug, Clone, serde::Serialize)]
pub struct LatencyResult {
    pub ok: bool,
    /// Lowest round-trip time of the successful samples, in milliseconds.
    pub min_ms: u64,
    /// Average round-trip time of the successful samples, in milliseconds.
    pub avg_ms: u64,
    /// Number of successful samples.
    pub samples: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Measures the TCP connect time to `address:port` with up to `samples`
/// attempts. Each attempt is limited by `timeout`.
pub fn check_latency(address: &str, port: u16, samples: u32, timeout: Duration) -> LatencyResult {
    let target = format!("{address}:{port}");
    let mut times = Vec::new();
    let mut last_error: Option<String> = None;
    for _ in 0..samples.max(1) {
        let started = Instant::now();
        match connect_with_timeout(&target, timeout) {
            Ok(stream) => {
                drop(stream);
                times.push(started.elapsed().as_millis() as u64);
            }
            Err(error) => last_error = Some(error.to_string()),
        }
    }
    if times.is_empty() {
        return LatencyResult {
            ok: false,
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
        min_ms,
        avg_ms,
        samples: times.len() as u32,
        error: None,
    }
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
}
