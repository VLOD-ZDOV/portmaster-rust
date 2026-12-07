use std::collections::HashMap;
use std::io;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::AsyncReadExt;
use tokio::net::{TcpStream, UdpSocket};
use tokio::sync::{watch, Mutex};
use tokio_util::sync::CancellationToken;
use tracing::{debug, error, info, warn};

use crate::binding::LocalBinding;
use crate::decider::SharedDecider;
use crate::dial::connect_udp;
use crate::egress::{EgressCache, EgressGuard};
use crate::metrics::ProxyMetrics;
use crate::upstream::{socks5, UpstreamProxy};

const UDP_ASSOCIATE_TIMEOUT: Duration = Duration::from_secs(10);

pub struct UdpProxyConfig {
    pub max_sessions: usize,
    pub idle_timeout: Duration,
    pub cleanup_interval: Duration,
}

impl Default for UdpProxyConfig {
    fn default() -> Self {
        Self {
            max_sessions: 10_000,
            idle_timeout: Duration::from_secs(300),
            cleanup_interval: Duration::from_secs(10),
        }
    }
}

struct UdpSession {
    upstream_socket: Arc<UdpSocket>,
    socks5_header: Option<Arc<[u8]>>,
    last_activity: Instant,
    /// Cancelled when the session is evicted or the proxy stops. The reply
    /// relay watches this so an evicted session's socket is released and its
    /// stale relay cannot refresh a new session from the same peer.
    cancel: CancellationToken,
    /// Egress registration lives exactly as long as the session is in the map.
    _egress: EgressGuard,
    _control_egress: Option<EgressGuard>,
}

struct PreparedUdpUpstream {
    socket: Arc<UdpSocket>,
    socks5_header: Option<Arc<[u8]>>,
    control_stream: Option<TcpStream>,
    egress: EgressGuard,
    control_egress: Option<EgressGuard>,
}

async fn send_session_datagram(
    socket: &UdpSocket,
    socks5_header: Option<&[u8]>,
    data: &[u8],
) -> io::Result<()> {
    if let Some(header) = socks5_header {
        let mut framed = Vec::with_capacity(header.len() + data.len());
        framed.extend_from_slice(header);
        framed.extend_from_slice(data);
        socket.send(&framed).await?;
    } else {
        socket.send(data).await?;
    }
    Ok(())
}

async fn open_socks5_udp_upstream(
    proxy: &UpstreamProxy,
    target_addr: SocketAddr,
    binding: Option<&LocalBinding>,
    egress: &Arc<EgressCache>,
) -> io::Result<PreparedUdpUpstream> {
    let header = proxy.encode_socks5_udp_header(target_addr)?;
    let peers = proxy.resolve_peers(UDP_ASSOCIATE_TIMEOUT).await?;
    let mut last_error = None;
    for proxy_addr in peers {
        let control_egress = EgressGuard::new(Arc::clone(egress), proxy_addr);
        let dial_binding = if proxy_addr.ip().is_loopback() {
            None
        } else {
            binding
        };
        match proxy
            .associate_udp_to(proxy_addr, dial_binding, UDP_ASSOCIATE_TIMEOUT)
            .await
        {
            Ok((control_stream, relay_addr)) => {
                let relay_egress = EgressGuard::new(Arc::clone(egress), relay_addr);
                let relay_binding = if relay_addr.ip().is_loopback() {
                    None
                } else {
                    dial_binding
                };
                match connect_udp(relay_addr, relay_binding).await {
                    Ok(socket) => {
                        return Ok(PreparedUdpUpstream {
                            socket: Arc::new(socket),
                            socks5_header: Some(Arc::from(header)),
                            control_stream: Some(control_stream),
                            egress: relay_egress,
                            control_egress: Some(control_egress),
                        });
                    }
                    Err(e) => last_error = Some(e),
                }
            }
            Err(e) => last_error = Some(e),
        }
    }
    Err(last_error.unwrap_or_else(|| {
        io::Error::new(io::ErrorKind::NotFound, "proxy host has no addresses")
    }))
}

pub struct UdpProxy {
    listen_socket: Arc<UdpSocket>,
    decider: SharedDecider,
    config: UdpProxyConfig,
    metrics: Arc<ProxyMetrics>,
    egress: Arc<EgressCache>,
    sessions: Arc<Mutex<HashMap<SocketAddr, UdpSession>>>,
    pending: Arc<Mutex<HashMap<SocketAddr, Vec<Vec<u8>>>>>,
    shutdown_tx: watch::Sender<bool>,
    shutdown_rx: watch::Receiver<bool>,
    running: AtomicBool,
}

impl UdpProxy {
    pub async fn bind(
        addr: SocketAddr,
        decider: SharedDecider,
        config: UdpProxyConfig,
    ) -> io::Result<Self> {
        let socket = Arc::new(UdpSocket::bind(addr).await?);
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        Ok(Self {
            listen_socket: socket,
            decider,
            config,
            metrics: Arc::new(ProxyMetrics::new()),
            egress: Arc::new(EgressCache::new()),
            sessions: Arc::new(Mutex::new(HashMap::new())),
            pending: Arc::new(Mutex::new(HashMap::new())),
            shutdown_tx,
            shutdown_rx,
            running: AtomicBool::new(false),
        })
    }

    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.listen_socket.local_addr()
    }

    pub fn metrics(&self) -> Arc<ProxyMetrics> {
        Arc::clone(&self.metrics)
    }

    /// Returns whether a session egresses to the given address, like Go
    /// `HasProxiedEgressConnection`.
    pub fn has_proxied_egress(&self, ip: std::net::IpAddr, port: u16) -> bool {
        self.egress.has(ip, port)
    }

    pub async fn run(&self) -> io::Result<()> {
        self.running.store(true, Ordering::SeqCst);
        let mut shutdown_rx = self.shutdown_rx.clone();

        // Spawn cleanup worker
        let sessions_for_cleanup = Arc::clone(&self.sessions);
        let metrics_for_cleanup = Arc::clone(&self.metrics);
        let idle_timeout = self.config.idle_timeout;
        let cleanup_interval = self.config.cleanup_interval;
        let mut cleanup_shutdown = self.shutdown_rx.clone();

        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(cleanup_interval);
            loop {
                tokio::select! {
                    _ = ticker.tick() => {
                        let mut map = sessions_for_cleanup.lock().await;
                        let now = Instant::now();
                        let mut removed = 0usize;
                        map.retain(|_, session| {
                            let keep = now.duration_since(session.last_activity) < idle_timeout;
                            if !keep {
                                // Signal the reply relay to stop. Dropping the
                                // map entry also drops its EgressGuard (releasing
                                // egress) and one Arc of the upstream socket;
                                // the relay's Arc is dropped when it exits on
                                // cancellation.
                                session.cancel.cancel();
                                removed += 1;
                            }
                            keep
                        });
                        if removed > 0 {
                            debug!("udp_proxy: evicted {} idle sessions", removed);
                            for _ in 0..removed {
                                metrics_for_cleanup.session_finished();
                            }
                        }
                    }
                    _ = cleanup_shutdown.changed() => break,
                }
            }
        });

        let mut buf = vec![0u8; 65535];
        let local_addr = self.listen_socket.local_addr()?;
        let mut err_backoff = Duration::from_millis(5);

        loop {
            tokio::select! {
                res = self.listen_socket.recv_from(&mut buf) => {
                    match res {
                        Ok((len, peer_addr)) => {
                            err_backoff = Duration::from_millis(5);
                            let data = &buf[..len];
                            self.metrics.bytes_rx.fetch_add(len as u64, Ordering::Relaxed);

                            let existing = {
                                let mut sessions_guard = self.sessions.lock().await;
                                if let Some(session) = sessions_guard.get_mut(&peer_addr) {
                                    session.last_activity = Instant::now();
                                    Some((
                                        Arc::clone(&session.upstream_socket),
                                        session.socks5_header.clone(),
                                    ))
                                } else {
                                    if self.config.max_sessions > 0 && sessions_guard.len() >= self.config.max_sessions {
                                        warn!("udp_proxy: max concurrent sessions reached, dropping datagram from {}", peer_addr);
                                        self.metrics.inc_errors();
                                        continue;
                                    }
                                    None
                                }
                            };

                            if let Some((upstream_socket, socks5_header)) = existing {
                                if let Err(e) = send_session_datagram(
                                    &upstream_socket,
                                    socks5_header.as_deref(),
                                    data,
                                )
                                .await
                                {
                                    debug!("udp_proxy: upstream send error: {}", e);
                                    self.metrics.inc_errors();
                                } else {
                                    self.metrics.bytes_tx.fetch_add(len as u64, Ordering::Relaxed);
                                }
                                continue;
                            }

                            let datagram = data.to_vec();
                            {
                                let mut pending_guard = self.pending.lock().await;
                                if let Some(queue) = pending_guard.get_mut(&peer_addr) {
                                    if queue.len() < 16 {
                                        queue.push(datagram);
                                    }
                                    continue;
                                }
                                if pending_guard.len() >= 1024 {
                                    warn!("udp_proxy: too many pending setups, dropping datagram from {}", peer_addr);
                                    self.metrics.inc_errors();
                                    continue;
                                }
                                pending_guard.insert(peer_addr, vec![datagram]);
                            }

                            // Perform decision + SOCKS5 UDP ASSOCIATE asynchronously so the
                            // main recv_from loop never stalls UDP for other apps.
                            let decider = Arc::clone(&self.decider);
                            let egress_cache = Arc::clone(&self.egress);
                            let sessions_ref = Arc::clone(&self.sessions);
                            let pending_ref = Arc::clone(&self.pending);
                            let client_sock = Arc::clone(&self.listen_socket);
                            let metrics_ref = Arc::clone(&self.metrics);
                            let shutdown_rx_setup = self.shutdown_rx.clone();

                            tokio::spawn(async move {
                                struct PendingCleanup {
                                    pending: Arc<Mutex<HashMap<SocketAddr, Vec<Vec<u8>>>>>,
                                    peer: SocketAddr,
                                    armed: bool,
                                }
                                impl Drop for PendingCleanup {
                                    fn drop(&mut self) {
                                        if self.armed {
                                            if let Ok(mut guard) = self.pending.try_lock() {
                                                guard.remove(&self.peer);
                                            } else {
                                                let pending = Arc::clone(&self.pending);
                                                let peer = self.peer;
                                                tokio::spawn(async move {
                                                    pending.lock().await.remove(&peer);
                                                });
                                            }
                                        }
                                    }
                                }

                                let mut cleanup = PendingCleanup {
                                    pending: Arc::clone(&pending_ref),
                                    peer: peer_addr,
                                    armed: true,
                                };

                                let decision = match decider.decide(local_addr, peer_addr) {
                                    Ok(d) => d,
                                    Err(e) => {
                                        debug!("udp_proxy: datagram from {} rejected by decider: {}", peer_addr, e);
                                        metrics_ref.inc_errors();
                                        return;
                                    }
                                };

                                let target_addr = SocketAddr::new(decision.remote_ip, decision.remote_port);
                                let binding = decision.binding.clone();

                                let prepared = if let Some(proxy) = binding.as_ref().and_then(|b| b.upstream.as_deref()) {
                                    if !proxy.supports_udp() {
                                        warn!(
                                            "udp_proxy: UDP cannot be relayed through {:?} proxy, dropping datagram to {}",
                                            proxy.scheme,
                                            target_addr
                                        );
                                        metrics_ref.inc_errors();
                                        return;
                                    }
                                    match open_socks5_udp_upstream(proxy, target_addr, binding.as_ref(), &egress_cache).await {
                                        Ok(prepared) => prepared,
                                        Err(e) => {
                                            error!("udp_proxy: failed to associate SOCKS5 UDP for {}: {}", target_addr, e);
                                            metrics_ref.inc_errors();
                                            return;
                                        }
                                    }
                                } else {
                                    let egress = EgressGuard::new(Arc::clone(&egress_cache), target_addr);
                                    let upstream = match connect_udp(target_addr, binding.as_ref()).await {
                                        Ok(socket) => Arc::new(socket),
                                        Err(e) => {
                                            drop(egress);
                                            error!("udp_proxy: failed to create upstream socket for {}: {}", target_addr, e);
                                            metrics_ref.inc_errors();
                                            return;
                                        }
                                    };
                                    PreparedUdpUpstream {
                                        socket: upstream,
                                        socks5_header: None,
                                        control_stream: None,
                                        egress,
                                        control_egress: None,
                                    }
                                };

                                let queued = {
                                    let mut pg = pending_ref.lock().await;
                                    cleanup.armed = false;
                                    pg.remove(&peer_addr).unwrap_or_default()
                                };
                                if queued.is_empty() {
                                    return;
                                }

                                let race_winner = {
                                    let mut sessions_guard = sessions_ref.lock().await;
                                    if let Some(session) = sessions_guard.get_mut(&peer_addr) {
                                        session.last_activity = Instant::now();
                                        Some((
                                            Arc::clone(&session.upstream_socket),
                                            session.socks5_header.clone(),
                                        ))
                                    } else {
                                        None
                                    }
                                };
                                if let Some((upstream_socket, socks5_header)) = race_winner {
                                    drop(prepared);
                                    for dgram in queued {
                                        if let Err(e) = send_session_datagram(
                                            &upstream_socket,
                                            socks5_header.as_deref(),
                                            &dgram,
                                        )
                                        .await
                                        {
                                            debug!("udp_proxy: upstream send error: {}", e);
                                            metrics_ref.inc_errors();
                                        } else {
                                            metrics_ref.bytes_tx.fetch_add(dgram.len() as u64, Ordering::Relaxed);
                                        }
                                    }
                                    return;
                                }

                                let session_cancel = CancellationToken::new();
                                let is_socks5 = prepared.socks5_header.is_some();
                                let upstream = Arc::clone(&prepared.socket);
                                let socks5_header = prepared.socks5_header.clone();
                                let mut control_stream = prepared.control_stream;
                                {
                                    let mut sessions_guard = sessions_ref.lock().await;
                                    sessions_guard.insert(peer_addr, UdpSession {
                                        upstream_socket: Arc::clone(&upstream),
                                        socks5_header: prepared.socks5_header,
                                        last_activity: Instant::now(),
                                        cancel: session_cancel.clone(),
                                        _egress: prepared.egress,
                                        _control_egress: prepared.control_egress,
                                    });
                                }
                                metrics_ref.session_started();

                                spawn_reply_relay(
                                    Arc::clone(&upstream),
                                    is_socks5,
                                    control_stream.take(),
                                    peer_addr,
                                    client_sock,
                                    sessions_ref,
                                    Arc::clone(&metrics_ref),
                                    session_cancel,
                                    shutdown_rx_setup,
                                );

                                for dgram in queued {
                                    if let Err(e) = send_session_datagram(
                                        &upstream,
                                        socks5_header.as_deref(),
                                        &dgram,
                                    )
                                    .await
                                    {
                                        debug!("udp_proxy: failed to send queued datagram to {}: {}", target_addr, e);
                                        metrics_ref.inc_errors();
                                    } else {
                                        metrics_ref.bytes_tx.fetch_add(dgram.len() as u64, Ordering::Relaxed);
                                    }
                                }
                            });
                        }
                        Err(e) => {
                            if !self.running.load(Ordering::SeqCst) {
                                break;
                            }
                            error!("udp_proxy: recv error: {}", e);
                            tokio::time::sleep(err_backoff).await;
                            err_backoff = (err_backoff * 2).min(Duration::from_secs(1));
                        }
                    }
                }
                _ = shutdown_rx.changed() => {
                    info!("udp_proxy: shutdown signal received");
                    break;
                }
            }
        }

        self.running.store(false, Ordering::SeqCst);
        Ok(())
    }

    pub fn stop(&self) {
        self.running.store(false, Ordering::SeqCst);
        let _ = self.shutdown_tx.send(true);
    }
}

#[allow(clippy::too_many_arguments)]
fn spawn_reply_relay(
    upstream: Arc<UdpSocket>,
    is_socks5: bool,
    mut control_stream: Option<TcpStream>,
    peer_addr: SocketAddr,
    client_sock: Arc<UdpSocket>,
    sessions_ref: Arc<Mutex<HashMap<SocketAddr, UdpSession>>>,
    metrics_ref: Arc<ProxyMetrics>,
    session_cancel: CancellationToken,
    mut reply_shutdown: watch::Receiver<bool>,
) {
    tokio::spawn(async move {
        let mut reply_buf = vec![0u8; 65535];
        let mut control_buf = [0u8; 64];
        loop {
            tokio::select! {
                res = upstream.recv(&mut reply_buf) => {
                    match res {
                        Ok(reply_len) => {
                            if session_cancel.is_cancelled() {
                                break;
                            }
                            let payload = if is_socks5 {
                                match socks5::decode_udp_packet(&reply_buf[..reply_len]) {
                                    Ok(slice) => slice,
                                    Err(e) => {
                                        debug!("udp_proxy: invalid socks5 udp packet: {}", e);
                                        metrics_ref.inc_errors();
                                        continue;
                                    }
                                }
                            } else {
                                &reply_buf[..reply_len]
                            };
                            metrics_ref.bytes_rx.fetch_add(payload.len() as u64, Ordering::Relaxed);
                            if let Err(e) = client_sock.send_to(payload, peer_addr).await {
                                debug!("udp_proxy: client reply send error: {}", e);
                                metrics_ref.inc_errors();
                                break;
                            }
                            metrics_ref.bytes_tx.fetch_add(payload.len() as u64, Ordering::Relaxed);
                            let mut map = sessions_ref.lock().await;
                            if let Some(s) = map.get_mut(&peer_addr) {
                                if !s.cancel.is_cancelled() {
                                    s.last_activity = Instant::now();
                                }
                            }
                        }
                        Err(e) => {
                            #[cfg(windows)]
                            if e.raw_os_error() == Some(10054) {
                                // Ignore transient ICMP Port Unreachable (WSAECONNRESET) on Windows connected UDP sockets.
                                debug!("udp_proxy: ignoring WSAECONNRESET on upstream recv for {}", peer_addr);
                                continue;
                            }
                            debug!("udp_proxy: upstream recv error: {}", e);
                            break;
                        }
                    }
                }
                _ = async {
                    if let Some(ref mut stream) = control_stream {
                        loop {
                            match stream.read(&mut control_buf).await {
                                Ok(0) | Err(_) => break,
                                Ok(_) => continue,
                            }
                        }
                    }
                }, if control_stream.is_some() => {
                    debug!("udp_proxy: SOCKS5 UDP control channel closed for {}", peer_addr);
                    break;
                }
                _ = reply_shutdown.changed() => break,
                _ = session_cancel.cancelled() => break,
            }
        }

        // Remove the session on any relay exit so dead sockets cannot blackhole peer traffic.
        let mut map = sessions_ref.lock().await;
        if let Some(s) = map.get(&peer_addr) {
            if Arc::ptr_eq(&s.upstream_socket, &upstream) {
                if let Some(removed) = map.remove(&peer_addr) {
                    removed.cancel.cancel();
                    metrics_ref.session_finished();
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decider::Decision;
    use std::net::Ipv4Addr;

    #[tokio::test]
    async fn idle_session_is_evicted_and_releases_egress() {
        // Echo upstream so the first datagram succeeds and a session is created.
        let echo = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let echo_addr = echo.local_addr().unwrap();
        tokio::spawn(async move {
            let mut buf = [0u8; 256];
            if let Ok((len, peer)) = echo.recv_from(&mut buf).await {
                let _ = echo.send_to(&buf[..len], peer).await;
            }
        });

        let decider: SharedDecider = Arc::new(move |_, _| Ok(Decision::new(echo_addr.ip(), echo_addr.port())));
        let config = UdpProxyConfig {
            max_sessions: 10,
            idle_timeout: Duration::from_millis(150),
            cleanup_interval: Duration::from_millis(20),
        };
        let proxy = Arc::new(
            UdpProxy::bind("127.0.0.1:0".parse().unwrap(), decider, config)
                .await
                .unwrap(),
        );
        let proxy_addr = proxy.local_addr().unwrap();
        let run_proxy = Arc::clone(&proxy);
        let proxy_handle = tokio::spawn(async move {
            let _ = run_proxy.run().await;
        });
        let client = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        client.send_to(b"ping", proxy_addr).await.unwrap();

        let mut buf = [0u8; 256];
        let (n, _) = client.recv_from(&mut buf).await.unwrap();
        assert_eq!(&buf[..n], b"ping");

        // Wait for the session to be created and its egress registered.
        tokio::time::sleep(Duration::from_millis(30)).await;
        assert_eq!(proxy.metrics().snapshot().active_sessions, 1);
        assert!(proxy.has_proxied_egress(
            std::net::IpAddr::V4(Ipv4Addr::LOCALHOST),
            echo_addr.port()
        ));

        // After the idle timeout + a cleanup tick the session must be gone,
        // its cancel token signalled and its egress released.
        tokio::time::sleep(Duration::from_millis(250)).await;
        assert_eq!(proxy.metrics().snapshot().active_sessions, 0);
        assert!(!proxy.has_proxied_egress(
            std::net::IpAddr::V4(Ipv4Addr::LOCALHOST),
            echo_addr.port()
        ));

        proxy.stop();
        proxy_handle.abort();
    }

    #[tokio::test]
    async fn dead_upstream_session_is_removed_on_reply_error() {
        let dead_port = {
            let tmp = UdpSocket::bind("127.0.0.1:0").await.unwrap();
            tmp.local_addr().unwrap().port()
        };
        let decider: SharedDecider =
            Arc::new(move |_, _| Ok(Decision::new(std::net::IpAddr::V4(Ipv4Addr::LOCALHOST), dead_port)));
        let proxy = Arc::new(
            UdpProxy::bind("127.0.0.1:0".parse().unwrap(), decider, UdpProxyConfig::default())
                .await
                .unwrap(),
        );
        let proxy_addr = proxy.local_addr().unwrap();
        let run_proxy = Arc::clone(&proxy);
        let proxy_handle = tokio::spawn(async move {
            let _ = run_proxy.run().await;
        });

        let client = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        client.send_to(b"hello", proxy_addr).await.unwrap();
        // Give the async setup + reply task time to create and evict the dead session.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
        loop {
            let snap = proxy.metrics().snapshot();
            if snap.total_sessions >= 1 && snap.active_sessions == 0 {
                break;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "dead session was not removed in time: {:?}",
                snap
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(proxy.metrics().snapshot().active_sessions, 0);

        proxy.stop();
        proxy_handle.abort();
    }
}
