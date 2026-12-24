//! Bounded UDP transport checks. No Discord credentials, voice streams or audio.
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, Instant};

use pm_proxy::upstream::socks5;
use tokio::net::{TcpStream, UdpSocket};
use tokio_rustls::rustls::{self, RootCertStore};

use crate::autotune::YOUTUBE;

#[derive(Clone, Copy, Debug)]
pub(crate) struct VoiceTarget {
    pub addr: SocketAddr,
    ssrc: [u8; 4],
}

impl VoiceTarget {
    pub fn from_request(addr: SocketAddr, packet: &[u8]) -> Option<Self> {
        if !matches!(addr.port(), 19294..=19344 | 50000..=65535)
            || packet.len() != 74
            || packet[..4] != [0, 1, 0, 70]
            || packet[8..].iter().any(|b| *b != 0)
        {
            return None;
        }
        Some(Self {
            addr,
            ssrc: packet[4..8].try_into().ok()?,
        })
    }

    fn request(self) -> [u8; 74] {
        let mut packet = [0; 74];
        packet[..4].copy_from_slice(&[0, 1, 0, 70]);
        packet[4..8].copy_from_slice(&self.ssrc);
        packet
    }

    fn valid_response(self, data: &[u8]) -> bool {
        if data.len() != 74
            || data[..4] != [0, 2, 0, 70]
            || data[4..8] != self.ssrc
            || data[72..] == [0, 0]
        {
            return false;
        }
        let Some(end) = data[8..72].iter().position(|b| *b == 0) else {
            return false;
        };
        std::str::from_utf8(&data[8..8 + end])
            .ok()
            .and_then(|s| s.parse::<IpAddr>().ok())
            .is_some_and(|ip| !ip.is_unspecified() && !ip.is_multicast())
    }
}

type Error = Box<dyn std::error::Error + Send + Sync>;
const TIMEOUT: Duration = Duration::from_secs(4);

/// Single-destination UDP relay for a SOCKS5 candidate. Keep its control
/// channel open. Never fall back to a direct socket if ASSOCIATE fails.
struct Relay {
    _control: TcpStream,
    socket: UdpSocket,
    header: Vec<u8>,
}

impl Relay {
    async fn new(port: u16, addr: SocketAddr) -> Result<Self, Error> {
        let mut control = TcpStream::connect(("127.0.0.1", port)).await?;
        let peer = control.peer_addr()?;
        let relay = socks5::socks5_udp_associate(&mut control, None, None, peer.ip()).await?;
        if !relay.ip().is_loopback() {
            return Err("unexpected external SOCKS5 relay".into());
        }
        let socket = UdpSocket::bind("127.0.0.1:0").await?;
        socket.connect(relay).await?;
        let header = socks5::encode_udp_header(&addr.ip().to_string(), addr.port())?;
        Ok(Self {
            _control: control,
            socket,
            header,
        })
    }

    async fn forward(self, local: UdpSocket, client: SocketAddr) -> Result<(), Error> {
        local.connect(client).await?;
        let mut outgoing = [0; 4096];
        let mut incoming = [0; 4096];
        let offset = self.header.len();
        outgoing[..offset].copy_from_slice(&self.header);
        loop {
            tokio::select! {
                len = local.recv(&mut outgoing[offset..]) => {
                    self.socket.send(&outgoing[..offset+len?]).await?;
                },
                len = self.socket.recv(&mut incoming) => {
                    let data = &incoming[..len?];
                    if let Some(payload) = data.strip_prefix(self.header.as_slice()) {
                        local.send(payload).await?;
                    }
                }
            }
        }
    }
}

async fn exchange(
    socket: std::net::UdpSocket,
    target: SocketAddr,
    voice: Option<VoiceTarget>,
    roots: RootCertStore,
) -> Result<(), Error> {
    if let Some(v) = voice {
        let socket = UdpSocket::from_std(socket)?;
        socket.connect(target).await?;
        socket.send(&v.request()).await?;
        let mut buf = [0; 128];
        let n = socket.recv(&mut buf).await?;
        if !v.valid_response(&buf[..n]) {
            return Err("invalid Discord IP discovery response".into());
        }
    } else {
        let mut tls = rustls::ClientConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()?
        .with_root_certificates(roots)
        .with_no_client_auth();
        tls.alpn_protocols = vec![b"h3".to_vec()];
        let crypto = quinn::crypto::rustls::QuicClientConfig::try_from(tls)?;
        let mut endpoint = quinn::Endpoint::new(
            quinn::EndpointConfig::default(),
            None,
            socket,
            Arc::new(quinn::TokioRuntime),
        )?;
        endpoint.set_default_client_config(quinn::ClientConfig::new(Arc::new(crypto)));
        let conn = endpoint.connect(target, YOUTUBE)?.await?;
        let info = conn
            .handshake_data()
            .and_then(|h| h.downcast::<quinn::crypto::rustls::HandshakeData>().ok());
        if info.and_then(|h| h.protocol) != Some(b"h3".to_vec()) {
            return Err("QUIC did not negotiate h3".into());
        }
        conn.close(0u32.into(), b"");
    }
    Ok(())
}

async fn routed(
    proxy: Option<u16>,
    addr: SocketAddr,
    voice: Option<VoiceTarget>,
    roots: RootCertStore,
) -> Result<(), Error> {
    if let Some(port) = proxy {
        let relay = Relay::new(port, addr).await?;
        let local = UdpSocket::bind("127.0.0.1:0").await?;
        let client = std::net::UdpSocket::bind("127.0.0.1:0")?;
        client.set_nonblocking(true)?;
        let dest = local.local_addr()?;
        let src = client.local_addr()?;
        tokio::select! {
            r = relay.forward(local, src) => r,
            r = exchange(client, dest, voice, roots) => r,
        }
    } else {
        let client = std::net::UdpSocket::bind(if addr.is_ipv4() {
            "0.0.0.0:0"
        } else {
            "[::]:0"
        })?;
        client.set_nonblocking(true)?;
        exchange(client, addr, voice, roots).await
    }
}

pub(crate) fn run(
    proxy: Option<u16>,
    addr: SocketAddr,
    voice: Option<VoiceTarget>,
) -> Result<u64, String> {
    // Also used by synchronous watchdog calls on runtime worker threads.
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| e.to_string())?;
        let roots = RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        let start = Instant::now();
        rt.block_on(async {
            tokio::time::timeout(TIMEOUT, routed(proxy, addr, voice, roots))
                .await
                .map_err(|_| "UDP probe timeout".to_string())?
                .map_err(|e| e.to_string())
        })?;
        Ok(start.elapsed().as_millis().max(1) as u64)
    })
    .join()
    .unwrap_or_else(|_| Err("UDP worker failed".into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio_rustls::rustls::pki_types::PrivatePkcs8KeyDer;

    #[test]
    fn voice_requires_matching_discovery_response() {
        let v = VoiceTarget {
            addr: "192.0.2.20:50123".parse().unwrap(),
            ssrc: [1, 2, 3, 4],
        };
        let mut data = v.request();
        assert_eq!(
            VoiceTarget::from_request(v.addr, &data).unwrap().ssrc,
            v.ssrc
        );
        assert!(!v.valid_response(&data));
        data[1] = 2;
        data[8..17].copy_from_slice(b"192.0.2.1");
        data[72..].copy_from_slice(&50000u16.to_be_bytes());
        assert!(v.valid_response(&data));
        assert!(VoiceTarget::from_request(v.addr, &data).is_none());
        assert!(!v.valid_response(&data[..73]));
        data[4] ^= 1;
        assert!(!v.valid_response(&data));
    }

    async fn roundtrip(proxy: Option<u16>) {
        let key = rcgen::KeyPair::generate().unwrap();
        let cert = rcgen::CertificateParams::new(vec![YOUTUBE.to_owned()])
            .unwrap()
            .self_signed(&key)
            .unwrap();
        let mut roots = RootCertStore::empty();
        roots.add(cert.der().clone()).unwrap();
        let mut tls = rustls::ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![cert.der().clone()],
            PrivatePkcs8KeyDer::from(key.serialize_der()).into(),
        )
        .unwrap();
        tls.alpn_protocols = vec![b"h3".to_vec()];
        let server = quinn::crypto::rustls::QuicServerConfig::try_from(tls).unwrap();
        let server = quinn::Endpoint::server(
            quinn::ServerConfig::with_crypto(Arc::new(server)),
            "127.0.0.1:0".parse().unwrap(),
        )
        .unwrap();
        let addr = server.local_addr().unwrap();
        let job = tokio::spawn(async move {
            while let Some(conn) = server.accept().await {
                tokio::spawn(async move {
                    if let Ok(c) = conn.await {
                        c.closed().await;
                    }
                });
            }
        });
        tokio::time::timeout(TIMEOUT, routed(proxy, addr, None, roots))
            .await
            .expect("h3 timeout")
            .unwrap();
        assert!(
            tokio::time::timeout(TIMEOUT, routed(proxy, addr, None, RootCertStore::empty()))
                .await
                .unwrap()
                .is_err()
        );
        job.abort();

        let server = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let target = VoiceTarget {
            addr: server.local_addr().unwrap(),
            ssrc: [1, 2, 3, 4],
        };
        let reply = tokio::spawn(async move {
            let mut buf = [0; 1500];
            loop {
                let (n, src) = server.recv_from(&mut buf).await.unwrap();
                if buf[..n] != target.request() {
                    continue;
                }
                buf[1] = 2;
                buf[8..17].copy_from_slice(b"127.0.0.1");
                buf[72..74].copy_from_slice(&src.port().to_be_bytes());
                server.send_to(&buf[..74], src).await.unwrap();
                break;
            }
        });
        tokio::time::timeout(
            TIMEOUT,
            routed(proxy, target.addr, Some(target), RootCertStore::empty()),
        )
        .await
        .expect("discovery timeout")
        .unwrap();
        reply.await.unwrap();
    }

    #[tokio::test]
    async fn local_quic_and_discovery() {
        roundtrip(None).await;
    }

    #[tokio::test]
    #[ignore = "requires PM_BIN_DIR with ciadpi"]
    async fn local_quic_and_discovery_through_byedpi() {
        let data = std::env::temp_dir().join(format!("pm-udp-{}", std::process::id()));
        let bin = std::path::PathBuf::from(std::env::var("PM_BIN_DIR").unwrap());
        let mgr = crate::manager::ZapretManager::new(bin, data.clone(), Arc::default());
        let profile = crate::presets::builtin_byedpi_profiles().remove(0);
        let (_child, port) = mgr
            .spawn_byedpi_autotune_candidate(&profile, false, &[], &[])
            .unwrap();
        roundtrip(Some(port)).await;
        std::fs::remove_dir_all(data).unwrap();
    }
}
