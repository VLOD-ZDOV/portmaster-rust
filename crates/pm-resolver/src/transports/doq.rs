use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use hickory_proto::op::Message;
use tokio::time::timeout;
use tokio_rustls::rustls::{self, ClientConfig, RootCertStore};

use crate::conn::{BasicResolverConn, Query, ResolverConn};
use crate::error::ResolveError;
use crate::model::Resolver;

pub const DOQ_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
pub const DOQ_REQUEST_TIMEOUT: Duration = Duration::from_secs(5);
const DOQ_ALPN: &[u8] = b"doq";

struct ActiveDoqConn {
    endpoint: quinn::Endpoint,
    conn: quinn::Connection,
}

/// DoQ (DNS over QUIC, RFC 9250) resolver using userspace QUIC via `quinn`.
pub struct DoqResolver {
    resolver: Resolver,
    basic: BasicResolverConn,
    connect_timeout: Duration,
    request_timeout: Duration,
    tls_config: std::sync::Mutex<Option<Arc<ClientConfig>>>,
    active: tokio::sync::Mutex<Option<ActiveDoqConn>>,
}

impl DoqResolver {
    pub fn new(resolver: Resolver) -> Result<Self, ResolveError> {
        Ok(Self::with_timeouts(
            resolver,
            DOQ_CONNECT_TIMEOUT,
            DOQ_REQUEST_TIMEOUT,
        ))
    }

    pub fn with_timeouts(
        resolver: Resolver,
        connect_timeout: Duration,
        request_timeout: Duration,
    ) -> Self {
        Self {
            resolver,
            basic: BasicResolverConn::new(),
            connect_timeout,
            request_timeout,
            tls_config: std::sync::Mutex::new(None),
            active: tokio::sync::Mutex::new(None),
        }
    }

    /// Replaces the default TLS configuration (webpki roots), e.g. to trust a test CA.
    pub fn with_tls_config(self, config: Arc<ClientConfig>) -> Self {
        *self.tls_config.lock().unwrap_or_else(|e| e.into_inner()) = Some(config);
        self
    }

    fn client_tls_config(&self) -> Result<ClientConfig, ResolveError> {
        let base = {
            let mut guard = self.tls_config.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(cfg) = guard.as_ref() {
                (**cfg).clone()
            } else {
                let mut root_store = RootCertStore::empty();
                root_store.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
                let cfg = ClientConfig::builder_with_provider(Arc::new(
                    rustls::crypto::ring::default_provider(),
                ))
                .with_safe_default_protocol_versions()
                .map_err(|e| ResolveError::Tls(e.to_string()))?
                .with_root_certificates(root_store)
                .with_no_client_auth();
                *guard = Some(Arc::new(cfg.clone()));
                cfg
            }
        };
        let mut cfg = base;
        if cfg.alpn_protocols.is_empty() {
            cfg.alpn_protocols = vec![DOQ_ALPN.to_vec()];
        }
        Ok(cfg)
    }

    async fn resolve_target_addr(&self) -> Result<SocketAddr, ResolveError> {
        if let Ok(addr) = self.resolver.server_address.parse::<SocketAddr>() {
            return Ok(addr);
        }
        let mut addrs = timeout(
            self.connect_timeout,
            tokio::net::lookup_host(&self.resolver.server_address),
        )
        .await
        .map_err(|_| ResolveError::Timeout)?
        .map_err(ResolveError::Io)?;
        addrs
            .next()
            .ok_or_else(|| ResolveError::Failure(format!("no addresses for {}", self.resolver.server_address)))
    }

    async fn dial(&self) -> Result<ActiveDoqConn, ResolveError> {
        let target_addr = self.resolve_target_addr().await?;
        let bind_addr: SocketAddr = if target_addr.is_ipv4() {
            "0.0.0.0:0".parse().unwrap()
        } else {
            "[::]:0".parse().unwrap()
        };

        let tls_cfg = self.client_tls_config()?;
        let quic_crypto = quinn::crypto::rustls::QuicClientConfig::try_from(tls_cfg)
            .map_err(|e| ResolveError::Tls(format!("quic tls config error: {e}")))?;
        let mut client_cfg = quinn::ClientConfig::new(Arc::new(quic_crypto));
        let mut transport = quinn::TransportConfig::default();
        transport.keep_alive_interval(Some(Duration::from_secs(15)));
        if let Ok(idle) = Duration::from_secs(60).try_into() {
            transport.max_idle_timeout(Some(idle));
        }
        client_cfg.transport_config(Arc::new(transport));

        let mut endpoint = quinn::Endpoint::client(bind_addr).map_err(ResolveError::Io)?;
        endpoint.set_default_client_config(client_cfg);

        let server_name = if !self.resolver.info.domain.is_empty() {
            self.resolver.info.domain.as_str()
        } else {
            return Err(ResolveError::Tls("missing SNI domain for DoQ resolver".to_string()));
        };

        let connecting = endpoint
            .connect(target_addr, server_name)
            .map_err(|e| ResolveError::Tls(format!("quic connect init failed: {e}")))?;
        let conn = timeout(self.connect_timeout, connecting)
            .await
            .map_err(|_| ResolveError::Timeout)?
            .map_err(|e| ResolveError::Tls(format!("quic handshake failed: {e}")))?;

        Ok(ActiveDoqConn { endpoint, conn })
    }

    async fn send_on_conn(conn: &quinn::Connection, wire_bytes: &[u8]) -> Result<Message, ResolveError> {
        if wire_bytes.len() > u16::MAX as usize {
            return Err(ResolveError::Protocol("DNS query exceeds 65535 bytes".to_string()));
        }

        let (mut send, mut recv) = conn
            .open_bi()
            .await
            .map_err(|e| ResolveError::Protocol(format!("quic open_bi failed: {e}")))?;

        let len_prefix = (wire_bytes.len() as u16).to_be_bytes();
        send.write_all(&len_prefix)
            .await
            .map_err(|e| ResolveError::Protocol(format!("quic write length failed: {e}")))?;
        send.write_all(wire_bytes)
            .await
            .map_err(|e| ResolveError::Protocol(format!("quic write payload failed: {e}")))?;
        send.finish()
            .map_err(|e| ResolveError::Protocol(format!("quic finish stream failed: {e}")))?;

        let mut resp_len_buf = [0u8; 2];
        recv.read_exact(&mut resp_len_buf)
            .await
            .map_err(|e| ResolveError::Protocol(format!("quic read length failed: {e}")))?;
        let resp_len = u16::from_be_bytes(resp_len_buf) as usize;
        if resp_len == 0 {
            return Err(ResolveError::Protocol("empty DoQ response".to_string()));
        }

        let mut resp_buf = vec![0u8; resp_len];
        recv.read_exact(&mut resp_buf)
            .await
            .map_err(|e| ResolveError::Protocol(format!("quic read payload failed: {e}")))?;

        Ok(Message::from_vec(&resp_buf)?)
    }

    async fn execute_query(&self, q: &Query) -> Result<Message, ResolveError> {
        // RFC 9250 §4.2.1: clients MUST set the DNS Message ID to 0 over DoQ.
        let query_msg = q.to_message(0)?;
        let wire_bytes = query_msg.to_vec()?;

        for attempt in 0..2 {
            let (conn, conn_id, was_cached) = timeout(self.request_timeout, async {
                let mut guard = self.active.lock().await;
                if let Some(existing) = guard.as_ref() {
                    if existing.conn.close_reason().is_none() {
                        Ok::<_, ResolveError>((existing.conn.clone(), existing.conn.stable_id(), true))
                    } else {
                        existing.endpoint.close(0u32.into(), b"reconnect");
                        *guard = None;
                        let fresh = self.dial().await?;
                        let conn = fresh.conn.clone();
                        let id = conn.stable_id();
                        *guard = Some(fresh);
                        Ok((conn, id, false))
                    }
                } else {
                    let fresh = self.dial().await?;
                    let conn = fresh.conn.clone();
                    let id = conn.stable_id();
                    *guard = Some(fresh);
                    Ok((conn, id, false))
                }
            })
            .await
            .map_err(|_| ResolveError::Timeout)??;

            match timeout(self.request_timeout, Self::send_on_conn(&conn, &wire_bytes)).await {
                Ok(Ok(reply)) => {
                    if self.resolver.is_blocked_upstream(&reply) {
                        return Err(ResolveError::BlockedUpstream(
                            self.resolver.info.descriptive_name(),
                        ));
                    }
                    return Ok(reply);
                }
                Ok(Err(err)) => {
                    {
                        let mut guard = self.active.lock().await;
                        if guard.as_ref().is_some_and(|cur| cur.conn.stable_id() == conn_id) {
                            if let Some(old) = guard.take() {
                                old.endpoint.close(0u32.into(), b"error");
                            }
                        }
                    }
                    if was_cached && attempt == 0 {
                        continue;
                    }
                    return Err(err);
                }
                Err(_) => {
                    let mut guard = self.active.lock().await;
                    if guard.as_ref().is_some_and(|cur| cur.conn.stable_id() == conn_id) {
                        if let Some(old) = guard.take() {
                            old.endpoint.close(0u32.into(), b"timeout");
                        }
                    }
                    return Err(ResolveError::Timeout);
                }
            }
        }

        Err(ResolveError::Timeout)
    }
}

#[async_trait::async_trait]
impl ResolverConn for DoqResolver {
    async fn query(&self, q: Query) -> Result<Message, ResolveError> {
        self.execute_query(&q).await
    }

    fn report_failure(&self) -> bool {
        self.basic.report_failure()
    }

    fn is_failing(&self) -> bool {
        self.basic.is_failing()
    }

    fn reset_failure(&self) {
        self.basic.reset_failure();
    }

    async fn force_reconnect(&self) {
        let mut guard = self.active.lock().await;
        if let Some(old) = guard.take() {
            old.endpoint.close(0u32.into(), b"force_reconnect");
        }
    }
}
