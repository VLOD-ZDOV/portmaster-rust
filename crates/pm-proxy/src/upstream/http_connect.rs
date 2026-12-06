use std::io;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

const MAX_HTTP_CONNECT_HEADER_BYTES: usize = 16 * 1024;

pub async fn http_connect(
    stream: &mut TcpStream,
    username: Option<&str>,
    password: Option<&str>,
    host: &str,
    port: u16,
) -> io::Result<()> {
    // Defense in depth: the host is validated before it reaches this point,
    // but never let control characters into the CONNECT request line.
    if host.is_empty()
        || host.len() > 253
        || host.bytes().any(|b| b.is_ascii_control() || b.is_ascii_whitespace())
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid host in CONNECT request",
        ));
    }

    let authority = if host.contains(':') && !host.starts_with('[') {
        format!("[{}]:{}", host, port)
    } else {
        format!("{}:{}", host, port)
    };

    let mut req = format!("CONNECT {} HTTP/1.1\r\nHost: {}\r\n", authority, authority);

    if let Some(user) = username {
        let auth_raw = format!("{}:{}", user, password.unwrap_or(""));
        let encoded = base64_simple(auth_raw.as_bytes());
        req.push_str(&format!("Proxy-Authorization: Basic {}\r\n", encoded));
    }
    req.push_str("Proxy-Connection: Keep-Alive\r\n\r\n");

    stream.write_all(req.as_bytes()).await?;

    // Read response headers byte-by-byte without buffering past the `\r\n\r\n` terminator;
    // a BufReader would swallow early server banners (e.g. SSH/SMTP) sent in the same packet.
    let mut header_buf = Vec::with_capacity(512);
    loop {
        if header_buf.len() >= MAX_HTTP_CONNECT_HEADER_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "proxy HTTP CONNECT response headers too large",
            ));
        }
        let byte = stream.read_u8().await?;
        header_buf.push(byte);
        if header_buf.ends_with(b"\r\n\r\n") || header_buf.ends_with(b"\n\n") {
            break;
        }
    }

    let header_str = std::str::from_utf8(&header_buf).map_err(|_| {
        io::Error::new(io::ErrorKind::InvalidData, "non-UTF-8 HTTP CONNECT response from proxy")
    })?;
    let status_line = header_str.lines().next().unwrap_or("");
    let parts: Vec<&str> = status_line.split_whitespace().collect();
    if parts.len() < 2 || !parts[0].starts_with("HTTP/") {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "malformed HTTP response from proxy"));
    }

    let status_code: u16 = parts[1].parse().map_err(|_| {
        io::Error::new(io::ErrorKind::InvalidData, "invalid status code in proxy response")
    })?;

    if !(200..300).contains(&status_code) {
        return Err(io::Error::new(
            io::ErrorKind::ConnectionRefused,
            format!("proxy returned HTTP status {}", status_code),
        ));
    }

    Ok(())
}

fn base64_simple(input: &[u8]) -> String {
    const TABLE: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in input.chunks(3) {
        let b0 = chunk[0];
        let b1 = if chunk.len() > 1 { chunk[1] } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] } else { 0 };

        out.push(TABLE[(b0 >> 2) as usize] as char);
        out.push(TABLE[(((b0 & 0x03) << 4) | (b1 >> 4)) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[(((b1 & 0x0f) << 2) | (b2 >> 6)) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(b2 & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn preserves_pipelined_server_banner_after_connect_headers() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut req_buf = [0u8; 512];
            let _ = sock.read(&mut req_buf).await.unwrap();
            sock.write_all(
                b"HTTP/1.1 200 Connection Established\r\nProxy-Agent: test\r\n\r\nSSH-2.0-OpenSSH\r\n",
            )
            .await
            .unwrap();
        });

        let mut client = TcpStream::connect(addr).await.unwrap();
        http_connect(&mut client, None, None, "example.com", 22)
            .await
            .unwrap();
        let mut banner = [0u8; 17];
        client.read_exact(&mut banner).await.unwrap();
        assert_eq!(&banner, b"SSH-2.0-OpenSSH\r\n");
        let _ = server.await;
    }

    #[tokio::test]
    async fn rejects_oversized_connect_headers() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut req_buf = [0u8; 512];
            let _ = sock.read(&mut req_buf).await.unwrap();
            let huge = format!("HTTP/1.1 200 OK\r\nX-Pad: {}\r\n\r\n", "a".repeat(20_000));
            let _ = sock.write_all(huge.as_bytes()).await;
        });

        let mut client = TcpStream::connect(addr).await.unwrap();
        let err = http_connect(&mut client, None, None, "example.com", 443)
            .await
            .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
        let _ = server.await;
    }
}
