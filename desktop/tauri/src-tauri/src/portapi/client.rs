use futures_util::{SinkExt, StreamExt};
use http::Uri;
use log::{debug, error, warn};
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::sync::mpsc::{channel, Receiver, Sender};
use tokio::sync::RwLock;
use tokio::time::{interval, Duration, Instant};
use tokio_websockets::{ClientBuilder, Error};
use bytes::Bytes;

use super::message::*;
use super::types::*;

/// An internal representation of a Command that
/// contains the PortAPI message as well as a response
/// channel that will receive all responses sent from the
/// server.
///
/// Users should normally not need to use the Command struct
/// directly since `PortAPI` already abstracts the creation of
/// mpsc channels.
struct Command {
    msg: Message,
    response: Sender<Response>,
}

/// The client implementation for PortAPI.
#[derive(Clone)]
pub struct PortAPI {
    dispatch: Sender<Command>,
}

/// The map type used to store message subscribers.
type SubscriberMap = RwLock<HashMap<usize, Sender<Response>>>;

/// Locate Portmaster's local Unix Domain Socket (`api.sock`) candidates, if present.
#[cfg(unix)]
pub fn find_api_sockets() -> Vec<std::path::PathBuf> {
    let mut found = Vec::new();
    if let Ok(custom) = std::env::var("PORTMASTER_API_SOCKET") {
        let trimmed = custom.trim();
        if !trimmed.is_empty() {
            let p = std::path::PathBuf::from(trimmed);
            if p.exists() {
                found.push(p);
            }
        }
    }
    let candidates = [
        "/run/portmaster/api.sock",
        "/var/lib/portmaster/api.sock",
        "/opt/safing/portmaster/api.sock",
    ];
    for c in candidates {
        let p = std::path::PathBuf::from(c);
        if p.exists() && !found.contains(&p) {
            found.push(p);
        }
    }
    found
}

/// Locate Portmaster's primary local Unix Domain Socket (`api.sock`), if present.
#[cfg(unix)]
pub fn find_api_socket() -> Option<std::path::PathBuf> {
    find_api_sockets().into_iter().next()
}

#[cfg(unix)]
fn post_api_port_lease(lease: &str) {
    use std::io::{Read, Write};
    use std::os::unix::net::UnixStream;

    let mut stream_opt = None;
    for sock in find_api_sockets() {
        if let Ok(stream) = UnixStream::connect(&sock) {
            stream_opt = Some(stream);
            break;
        }
    }
    let Some(mut stream) = stream_opt else {
        return;
    };
    let _ = stream.set_read_timeout(Some(std::time::Duration::from_millis(600)));
    let _ = stream.set_write_timeout(Some(std::time::Duration::from_millis(600)));
    let body = format!(r#"{{"lease":"{lease}"}}"#);
    let req = format!(
        "POST /api/v1/core/api-port HTTP/1.1\r\nHost: 127.0.0.1:817\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(req.as_bytes());
    let mut buf = [0u8; 512];
    let _ = stream.read(&mut buf);
}

/// Ensures TCP `127.0.0.1:817` is leased open when opening a WebView/Browser UI.
pub fn lease_api_port_open() {
    #[cfg(unix)]
    {
        if std::net::TcpStream::connect_timeout(
            &std::net::SocketAddr::from(([127, 0, 0, 1], 817)),
            std::time::Duration::from_millis(80),
        )
        .is_ok()
        {
            return;
        }
        post_api_port_lease("open");
        for _ in 0..15 {
            if std::net::TcpStream::connect_timeout(
                &std::net::SocketAddr::from(([127, 0, 0, 1], 817)),
                std::time::Duration::from_millis(50),
            )
            .is_ok()
            {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
    }
}

/// Releases the temporary WebView/Browser lease on TCP `:817` (closes `:817`
/// automatically if `core/keepApiPortOpen` is `false`).
pub fn release_api_port_lease() {
    #[cfg(unix)]
    {
        std::thread::spawn(|| {
            post_api_port_lease("close");
        });
    }
}

/// Connect to PortAPI at the specified URI, falling back to the local Unix
/// Domain Socket on Linux/Unix when TCP `:817` is kept closed (`core/keepApiPortOpen=false`).
pub async fn connect(uri: &str) -> Result<PortAPI, Error> {
    let parsed = match uri.parse::<Uri>() {
        Ok(u) => u,
        Err(_e) => {
            return Err(Error::NoUriConfigured); // TODO(ppacher): fix the return error type.
        }
    };

    match ClientBuilder::from_uri(parsed.clone()).connect().await {
        Ok((client, _)) => Ok(spawn_ws_loop(client)),
        Err(tcp_err) => {
            #[cfg(unix)]
            for sock_path in find_api_sockets() {
                if let Ok(unix_stream) = tokio::net::UnixStream::connect(&sock_path).await {
                    if let Ok((client, _)) = ClientBuilder::from_uri(parsed.clone())
                        .connect_on(unix_stream)
                        .await
                    {
                        return Ok(spawn_ws_loop(client));
                    }
                }
            }
            Err(tcp_err)
        }
    }
}

fn spawn_ws_loop<S>(mut client: tokio_websockets::WebSocketStream<S>) -> PortAPI
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    let (tx, mut dispatch) = channel::<Command>(64);

    tauri::async_runtime::spawn(async move {
        let subscribers: SubscriberMap = RwLock::new(HashMap::new());
        let next_id = AtomicUsize::new(0);
        
        // Ping/pong keep-alive mechanism
        let mut ping_interval = interval(Duration::from_secs(10));  // Send ping every 10 seconds
        let mut timeout_check = interval(Duration::from_secs(1));   // Check for timeout every 1 second
        let mut last_ping = Instant::now();
        let mut last_pong = Instant::now();
        const PONG_TIMEOUT: Duration = Duration::from_secs(5);      // Declare connection dead if no pong within 5 seconds after ping

        loop {
            tokio::select! {
                _ = ping_interval.tick() => {
                    // Send ping frame
                    if let Err(err) = client.send(tokio_websockets::Message::ping(Bytes::new())).await {
                        error!("failed to send ping: {}", err);
                        dispatch.close();
                        return;
                    }
                    last_ping = Instant::now();
                    // debug!("sent websocket ping");
                },

                _ = timeout_check.tick() => {
                    // Check if pong timeout expired after last ping
                    if last_ping > last_pong && last_ping.elapsed() > PONG_TIMEOUT {
                        warn!("no pong received for {:?} after ping, connection appears dead", PONG_TIMEOUT);
                        dispatch.close();
                        return;
                    }
                },

                msg = client.next() => {
                    let msg = match msg {
                        Some(msg) => msg,
                        None => {
                            warn!("websocket connection lost");

                            dispatch.close();
                            return;
                        }
                    };

                    match msg {
                        Err(err) => {
                            error!("failed to receive frame from websocket: {}", err);

                            dispatch.close();
                            return;
                        },
                        Ok(msg) => {
                            // Handle pong frames
                            if msg.is_pong() {
                                last_pong = Instant::now();
                                // debug!("received websocket pong");
                                continue;
                            }

                            if msg.is_ping() {
                                // debug!("received websocket ping");
                                continue;
                            }
                            
                            let text = match std::str::from_utf8(msg.as_payload()) {
                                Ok(t) => t,
                                Err(err) => {
                                    warn!("received non-utf8 websocket payload: {err}");
                                    continue;
                                }
                            };

                            match text.parse::<Message>() {
                                Ok(msg) => {
                                    let id = msg.id;
                                    let map = subscribers
                                        .read()
                                        .await;

                                    if let Some(sub) = map.get(&id) {
                                        let res: Result<Response, MessageError> = msg.try_into();
                                        match res {
                                            Ok(response) => {
                                                if let Err(err) = sub.send(response).await {
                                                    // The receiver side has been closed already,
                                                    // drop the read lock and remove the subscriber
                                                    // from our hashmap
                                                    drop(map);

                                                    subscribers
                                                        .write()
                                                        .await
                                                        .remove(&id);

                                                    debug!("subscriber for command {} closed read side: {}", id, err);
                                                }
                                            },
                                            Err(err) => {
                                                error!("invalid command: {}", err);
                                            }
                                        }
                                    }
                                },
                                Err(err) => {
                                    error!("failed to deserialize message: {}", err)
                                }
                            }
                        }
                    }

                },

                Some(mut cmd) = dispatch.recv() => {
                    let id = next_id.fetch_add(1, Ordering::Relaxed);
                    cmd.msg.id = id;
                    let blob: String = cmd.msg.into();

                    debug!("Sending websocket frame: {}", blob);

                    match client.send(tokio_websockets::Message::text(blob)).await {
                        Ok(_) => {
                            subscribers
                                .write()
                                .await
                                .insert(id, cmd.response);
                        },
                        Err(err) => {
                            error!("failed to dispatch command: {}", err);

                            // TODO(ppacher): we should send some error to cmd.response here.
                            // Otherwise, the sender of cmd might get stuck waiting for responses
                            // if they don't check for PortAPI.is_closed().

                            return
                        }
                    }
                }
            }
        }
    });

    PortAPI { dispatch: tx }
}

impl PortAPI {
    /// `request` sends a PortAPI `portapi::types::Request` to the server and returns a mpsc receiver channel
    /// where all server responses are forwarded.
    ///
    /// If the caller does not intend to read any responses the returned receiver may be closed or
    /// dropped. As soon as the async-thread launched in `connect` detects a closed receiver it is remove
    /// from the subscription map.
    ///
    /// The default buffer size for the channel is 64. Use `request_with_buffer_size` to specify a dedicated buffer size.
    pub async fn request(
        &self,
        r: Request,
    ) -> std::result::Result<Receiver<Response>, MessageError> {
        self.request_with_buffer_size(r, 64).await
    }

    // Like `request` but supports explicitly specifying a channel buffer size.
    pub async fn request_with_buffer_size(
        &self,
        r: Request,
        buffer: usize,
    ) -> std::result::Result<Receiver<Response>, MessageError> {
        let (tx, rx) = channel(buffer);

        let msg: Message = r.try_into()?;

        let _ = self.dispatch.send(Command { response: tx, msg }).await;

        Ok(rx)
    }

    /// Reports whether or not the websocket connection to the Portmaster Database API has been closed
    /// due to errors.
    ///
    /// Users are expected to check this field on a regular interval to detect any issues and perform
    /// a clean re-connect by calling `connect` again.
    pub fn is_closed(&self) -> bool {
        self.dispatch.is_closed()
    }
}
