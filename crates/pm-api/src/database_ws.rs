//! Database WebSocket API, served at `/api/database/v1`.
//!
//! Frames are `opID|type|key|data`, split like Go's `bytes.SplitN(msg, "|", 3)`.
//! Record data is `J` (the JSON format byte) followed by the JSON payload with a
//! `_meta` object that includes the record key.
//!
//! Supported operations: `get`, `query`, `sub`, `qsub`, `create`, `update`,
//! `insert`, `delete` and `cancel`. See [`DatabaseApi::handle`] for the exact
//! replies.
//!
//! # Compatibility notes
//!
//! * Deleted records are reported as `del` frames before marshalling. The Go
//!   implementation tries to marshal deleted records first, fails, and sends a
//!   `warning` instead; the documented protocol and the UI expect `del`.
//! * Queries are executed synchronously (the Rust storage returns a vector), so
//!   `cancel` only affects subscriptions; a cancelled query has already sent
//!   `done`.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{FromRequestParts, State};
use pm_database::{Databases, Interface, Key, Meta, Options, Query, Record};
use serde_json::Value;
use tokio::sync::mpsc::{self, Receiver, Sender};
use tokio_util::sync::CancellationToken;

use crate::{Api, Response, WsWriteGuard, PERMIT_ADMIN};

pub const DB_API_PATH: &str = "/api/database/v1";

const SEPARATOR: u8 = b'|';
const OUTBOUND_FRAME_CAPACITY: usize = 256;
const SYNC_QUERY_THRESHOLD: usize = 128;

struct SubEntry {
    id: u64,
    token: CancellationToken,
    replaced: Arc<AtomicBool>,
}

/// A database API connection.
pub struct DatabaseApi {
    db: Arc<Interface>,
    sender: Sender<Vec<u8>>,
    shutdown: CancellationToken,
    next_sub_id: AtomicU64,
    subscriptions: Mutex<HashMap<String, SubEntry>>,
    insert_lock: Mutex<()>,
    write_guard: Option<WsWriteGuard>,
    admin_token: Option<String>,
    peer_addr: Option<String>,
}

impl DatabaseApi {
    /// Creates an API around the given databases and returns the frame receiver.
    pub fn new(databases: Arc<Databases>) -> (Arc<DatabaseApi>, Receiver<Vec<u8>>) {
        Self::with_guards(databases, None, None, None)
    }

    /// Creates a DB API connection attaching optional admin-lock write enforcement.
    pub fn with_guards(
        databases: Arc<Databases>,
        write_guard: Option<WsWriteGuard>,
        admin_token: Option<String>,
        peer_addr: Option<String>,
    ) -> (Arc<DatabaseApi>, Receiver<Vec<u8>>) {
        let (sender, receiver) = mpsc::channel(OUTBOUND_FRAME_CAPACITY);
        let api = Arc::new(DatabaseApi {
            db: Arc::new(databases.interface(Options::default())),
            sender,
            shutdown: CancellationToken::new(),
            next_sub_id: AtomicU64::new(1),
            subscriptions: Mutex::new(HashMap::new()),
            insert_lock: Mutex::new(()),
            write_guard,
            admin_token,
            peer_addr,
        });
        (api, receiver)
    }

    fn check_write(&self, op: &[u8], key: &str) -> bool {
        if let Some(guard) = &self.write_guard {
            if let Err(reason) = guard(self.admin_token.as_deref(), self.peer_addr.as_deref(), key) {
                self.send(op, "error", Some(&reason), None);
                return false;
            }
        }
        true
    }

    /// Shuts the API down: cancels all subscriptions and stops delivery.
    pub fn shutdown(&self) {
        self.shutdown.cancel();
    }

    /// Handles one frame from the client.
    ///
    /// ``opID|get|<key>``
    ///     ``opID|ok|<key>|<data>`` / ``opID|error|<message>``
    ///
    /// ``opID|query|<query>``
    ///     ``ok`` per record, then ``done``, or ``error``
    ///
    /// ``opID|sub|<query>``
    ///     ``upd``/``new``/``del`` frames, ``warning`` for bad records
    ///
    /// ``opID|qsub|<query>``
    ///     ``ok`` per record, ``done``, then subscription updates
    ///
    /// ``opID|cancel``
    ///     cancels a subscription, which replies with ``done``
    ///
    /// ``opID|create|<key>|<data>``/``update``/``insert``/``delete``
    ///     ``success`` or ``error``
    pub fn handle(self: &Arc<Self>, message: &[u8]) {
        let parts: Vec<&[u8]> = message.splitn(3, |&byte| byte == SEPARATOR).collect();

        if parts.len() == 2 && parts[1] == b"cancel" {
            self.handle_cancel(parts[0]);
            return;
        }
        if parts.len() != 3 {
            self.send(&[], "error", Some("bad request: malformed message"), None);
            return;
        }

        let op = parts[0];
        match parts[1] {
            b"get" => self.handle_get(op, parts[2]),
            b"query" => self.handle_query(op, parts[2]),
            b"sub" => self.handle_sub(op, parts[2]),
            b"qsub" => self.handle_qsub(op, parts[2]),
            b"create" | b"update" | b"insert" => {
                let mut data_parts = parts[2].splitn(2, |&byte| byte == SEPARATOR);
                let (Some(key), Some(data)) = (data_parts.next(), data_parts.next()) else {
                    self.send(&[], "error", Some("bad request: malformed message"), None);
                    return;
                };
                if !self.check_write(op, &scheme(key)) {
                    return;
                }
                match parts[1] {
                    b"create" => self.handle_put(op, key, data, true),
                    b"update" => self.handle_put(op, key, data, false),
                    _ => self.handle_insert(op, key, data),
                }
            }
            b"delete" => {
                if !self.check_write(op, &scheme(parts[2])) {
                    return;
                }
                self.handle_delete(op, parts[2])
            }
            _ => self.send(op, "error", Some("bad request: unknown method"), None),
        }
    }

    fn send(&self, op: &[u8], message_type: &str, key: Option<&str>, data: Option<&[u8]>) {
        if let Err(err) = self
            .sender
            .try_send(build_frame(op, message_type, key, data))
        {
            tracing::warn!(%err, message_type, "database_ws: dropping frame due to full or closed channel");
        }
    }

    async fn send_async(
        &self,
        op: &[u8],
        message_type: &str,
        key: Option<&str>,
        data: Option<&[u8]>,
    ) -> bool {
        self.sender
            .send(build_frame(op, message_type, key, data))
            .await
            .is_ok()
    }

    fn handle_get(&self, op: &[u8], key: &[u8]) {
        let key = scheme(key);
        let record = match self.db.get(&key) {
            Ok(record) => record,
            Err(err) => {
                self.send(op, "error", Some(&err.to_string()), None);
                return;
            }
        };
        match record.to_json_with_meta(true) {
            Ok(data) => self.send(op, "ok", Some(&record.key.to_string()), Some(&data)),
            Err(err) => self.send(op, "error", Some(&err.to_string()), None),
        }
    }

    fn handle_query(self: &Arc<Self>, op: &[u8], query_text: &[u8]) {
        let query = match pm_query::parse_query(&scheme(query_text)) {
            Ok(query) => query,
            Err(err) => {
                self.send(op, "error", Some(&err.to_string()), None);
                return;
            }
        };
        let records = match self.db.query(&query) {
            Ok(records) => records,
            Err(err) => {
                self.send(op, "error", Some(&err.to_string()), None);
                return;
            }
        };
        if records.len() > SYNC_QUERY_THRESHOLD && tokio::runtime::Handle::try_current().is_ok() {
            let api = Arc::clone(self);
            let op = op.to_vec();
            let cancel = self.shutdown.child_token();
            tokio::spawn(async move {
                let _ = api.stream_records(&op, records, &cancel).await;
            });
            return;
        }
        for record in records {
            let key = record.key.to_string();
            match record.to_json_with_meta(true) {
                Ok(data) => self.send(op, "ok", Some(&key), Some(&data)),
                Err(err) => self.send(op, "warning", Some(&err.to_string()), None),
            }
        }
        self.send(op, "done", None, None);
    }

    async fn stream_records(
        &self,
        op: &[u8],
        records: Vec<Record>,
        cancel: &CancellationToken,
    ) -> bool {
        for record in records {
            if cancel.is_cancelled() {
                return false;
            }
            let key = record.key.to_string();
            let sent = match record.to_json_with_meta(true) {
                Ok(data) => self.send_async(op, "ok", Some(&key), Some(&data)).await,
                Err(err) => {
                    self.send_async(op, "warning", Some(&err.to_string()), None)
                        .await
                }
            };
            if !sent {
                return false;
            }
        }
        self.send_async(op, "done", None, None).await
    }

    fn handle_sub(self: &Arc<Self>, op: &[u8], query_text: &[u8]) {
        let query = match pm_query::parse_query(&scheme(query_text)) {
            Ok(query) => query,
            Err(err) => {
                self.send(op, "error", Some(&err.to_string()), None);
                return;
            }
        };

        if let Some(subscription) = self.subscribe(op, &query) {
            self.spawn_subscription_reader(op, subscription, None);
        }
    }

    fn handle_qsub(self: &Arc<Self>, op: &[u8], query_text: &[u8]) {
        let query = match pm_query::parse_query(&scheme(query_text)) {
            Ok(query) => query,
            Err(err) => {
                self.send(op, "error", Some(&err.to_string()), None);
                return;
            }
        };

        // Subscribe before querying, so that no update can be missed.
        let Some(mut subscription) = self.subscribe(op, &query) else {
            return;
        };
        let records = match self.db.query(&query) {
            Ok(records) => records,
            Err(err) => {
                subscription.cancel();
                self.send(op, "error", Some(&err.to_string()), None);
                return;
            }
        };
        if records.len() > SYNC_QUERY_THRESHOLD && tokio::runtime::Handle::try_current().is_ok() {
            self.spawn_subscription_reader(op, subscription, Some(records));
            return;
        }
        for record in records {
            let key = record.key.to_string();
            match record.to_json_with_meta(true) {
                Ok(data) => self.send(op, "ok", Some(&key), Some(&data)),
                Err(err) => self.send(op, "warning", Some(&err.to_string()), None),
            }
        }
        self.send(op, "done", None, None);
        self.spawn_subscription_reader(op, subscription, None);
    }

    fn subscribe(&self, op: &[u8], query: &Query) -> Option<pm_database::Subscription> {
        match self.db.subscribe(query.clone()) {
            Ok(subscription) => Some(subscription),
            Err(err) => {
                self.send(op, "error", Some(&err.to_string()), None);
                None
            }
        }
    }

    fn spawn_subscription_reader(
        self: &Arc<Self>,
        op: &[u8],
        mut subscription: pm_database::Subscription,
        initial_records: Option<Vec<Record>>,
    ) {
        let token = self.shutdown.child_token();
        let sub_id = self.next_sub_id.fetch_add(1, Ordering::Relaxed);
        let replaced = Arc::new(AtomicBool::new(false));
        let op_string = scheme(op);
        if let Some(previous) = self
            .subscriptions
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .insert(
                op_string.clone(),
                SubEntry {
                    id: sub_id,
                    token: token.clone(),
                    replaced: Arc::clone(&replaced),
                },
            )
        {
            previous.replaced.store(true, Ordering::SeqCst);
            previous.token.cancel();
        }

        let api = Arc::clone(self);
        let op = op.to_vec();
        tokio::spawn(async move {
            if let Some(records) = initial_records {
                if !api.stream_records(&op, records, &token).await {
                    subscription.cancel();
                    let mut subs = api.subscriptions.lock().unwrap_or_else(|e| e.into_inner());
                    if subs.get(&op_string).is_some_and(|e| e.id == sub_id) {
                        subs.remove(&op_string);
                    }
                    return;
                }
            }
            loop {
                tokio::select! {
                    _ = token.cancelled() => {
                        subscription.cancel();
                        if !replaced.load(Ordering::SeqCst) {
                            let _ = api.send_async(&op, "done", None, None).await;
                        }
                        break;
                    }
                    record = subscription.recv() => {
                        let Some(record) = record else {
                            let _ = api.send_async(&op, "done", None, None).await;
                            break;
                        };
                        if !api.send_subscription_record_async(&op, &record).await {
                            subscription.cancel();
                            break;
                        }
                    }
                }
            }
            let mut subs = api.subscriptions.lock().unwrap_or_else(|e| e.into_inner());
            if subs.get(&op_string).is_some_and(|e| e.id == sub_id) {
                subs.remove(&op_string);
            }
        });
    }

    async fn send_subscription_record_async(&self, op: &[u8], record: &Record) -> bool {
        let key = record.key.to_string();
        if record.meta.is_deleted() {
            return self.send_async(op, "del", Some(&key), None).await;
        }
        match record.to_json_with_meta(true) {
            Ok(data) => {
                let message_type = if record.meta.created == record.meta.modified {
                    "new"
                } else {
                    "upd"
                };
                self.send_async(op, message_type, Some(&key), Some(&data))
                    .await
            }
            Err(err) => {
                self.send_async(op, "warning", Some(&err.to_string()), None)
                    .await
            }
        }
    }

    fn handle_cancel(&self, op: &[u8]) {
        let entry = self
            .subscriptions
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(&scheme(op));
        match entry {
            Some(entry) => entry.token.cancel(),
            // Queries finish by themselves; only subscriptions can be missing.
            None => self.send(op, "error", Some("could not find subscription"), None),
        }
    }

    fn handle_put(&self, op: &[u8], key: &[u8], data: &[u8], create: bool) {
        if data.len() < 2 {
            self.send(op, "error", Some("bad request: malformed message"), None);
            return;
        }

        let record = Record {
            key: Key::parse(&scheme(key)),
            meta: Meta::default(),
            format: data[0],
            data: data[1..].to_vec(),
        };
        let result = if create {
            self.db.put_new(record)
        } else {
            self.db.put(record)
        };
        match result {
            Ok(()) => self.send(op, "success", None, None),
            Err(err) => self.send(op, "error", Some(&err.to_string()), None),
        }
    }

    fn handle_insert(&self, op: &[u8], key: &[u8], data: &[u8]) {
        let _insert_guard = self
            .insert_lock
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let key = scheme(key);
        let mut record = match self.db.get(&key) {
            Ok(record) => record,
            Err(err) => {
                self.send(op, "error", Some(&err.to_string()), None);
                return;
            }
        };

        let value: Value = match serde_json::from_slice(data) {
            Ok(value) => value,
            Err(err) => {
                self.send(op, "error", Some(&err.to_string()), None);
                return;
            }
        };
        let values = match value {
            Value::Object(values) => values,
            Value::Array(_) => {
                self.send(op, "error", Some("keys must be strings"), None);
                return;
            }
            _ => {
                self.send(op, "error", Some("could not find any valid values"), None);
                return;
            }
        };
        if values.is_empty() {
            self.send(op, "error", Some("could not find any valid values"), None);
            return;
        }

        let Some(mut accessor) = record.accessor() else {
            self.send(op, "error", Some("invalid data"), None);
            return;
        };
        for (name, value) in values {
            if value.is_null() {
                self.send(op, "error", Some("non-existent value"), None);
                return;
            }
            if let Err(err) = accessor.set(&name, value) {
                self.send(op, "error", Some(&err.to_string()), None);
                return;
            }
        }

        match pm_dsd::gojson::to_vec(accessor.value()) {
            Ok(data) => record.data = data,
            Err(err) => {
                self.send(op, "error", Some(&err.to_string()), None);
                return;
            }
        }
        match self.db.put(record) {
            Ok(()) => self.send(op, "success", None, None),
            Err(err) => self.send(op, "error", Some(&err.to_string()), None),
        }
    }

    fn handle_delete(&self, op: &[u8], key: &[u8]) {
        match self.db.delete(&scheme(key)) {
            Ok(()) => self.send(op, "success", None, None),
            Err(err) => self.send(op, "error", Some(&err.to_string()), None),
        }
    }
}

/// Builds one frame.
fn build_frame(op: &[u8], message_type: &str, key: Option<&str>, data: Option<&[u8]>) -> Vec<u8> {
    let mut frame = Vec::with_capacity(64);
    frame.extend_from_slice(op);
    frame.push(SEPARATOR);
    frame.extend_from_slice(message_type.as_bytes());
    if let Some(key) = key {
        if !key.is_empty() {
            frame.push(SEPARATOR);
            frame.extend_from_slice(key.as_bytes());
        }
    }
    if let Some(data) = data {
        if !data.is_empty() {
            frame.push(SEPARATOR);
            frame.extend_from_slice(data);
        }
    }
    frame
}

fn scheme(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// Builds the request used for the HTTP handshake checks.
fn handshake_request(parts: &http::request::Parts) -> crate::Request {
    let mut request = crate::Request::new(parts.method.as_str(), parts.uri.path());
    request.query_string = parts.uri.query().unwrap_or("").to_string();
    request.query = crate::parse_query(&request.query_string);
    request.host = parts
        .headers
        .get(http::header::HOST)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .to_string();
    request.remote_addr = parts
        .extensions
        .get::<crate::PeerAddress>()
        .map(|info| info.0.clone())
        .or_else(|| {
            parts
                .extensions
                .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
                .map(|info| info.0.to_string())
        })
        .unwrap_or_default();
    request.header = parts.headers.clone();
    request.read_method = true;
    request
}

/// Upgrades a request to the database WebSocket API.
#[allow(clippy::result_large_err)]
pub async fn database_ws_upgrade(
    State(api): State<Arc<Api>>,
    request: axum::extract::Request,
) -> axum::response::Response {
    let (mut parts, _body) = request.into_parts();
    let mut api_request = handshake_request(&parts);

    // Go's mainHandler validates Origin/Host and adds security/CORS headers to
    // every request before the database handler runs. The websocket upgrader's
    // `allowAnyOrigin` only relaxes the upgrade handshake itself, so it must
    // not bypass this check.
    let cors_origin = if let Some(origin) = api_request.header("origin").map(str::to_string) {
        if !crate::origin_allowed(&origin, &api_request.host, api.dev_mode()) {
            let response = api.decorate(
                Response::error(403, "Cross-Origin Request Denied."),
                &api_request,
                None,
            );
            return response.into_axum();
        }
        Some(origin)
    } else {
        None
    };

    // Authenticate before upgrading, like Go's auth wrapper. Return the
    // request as well so its response headers (eg. a session cookie) survive.
    let auth_api = Arc::clone(&api);
    let authorized = tokio::task::spawn_blocking(move || {
        let result = auth_api
            .authorize_required(&mut api_request, PERMIT_ADMIN)
            .and_then(|token| {
                // The DB WebSocket supports writes; require the write
                // permission explicitly, not just admin read.
                if token.write >= PERMIT_ADMIN {
                    Ok(token)
                } else {
                    Err(Response::error(403, "Insufficient permissions."))
                }
            })
            .map(|_| ())
            .map_err(Box::new);
        (result, api_request)
    })
    .await;
    let (authorized, api_request) = match authorized {
        Ok(result) => result,
        Err(_) => (
            Err(Box::new(Response::error(500, "Internal server error."))),
            handshake_request(&parts),
        ),
    };
    if let Err(response) = authorized {
        let response = api.decorate(*response, &api_request, cors_origin.as_deref());
        return response.into_axum();
    }

    let databases = match api.databases() {
        Some(databases) => databases,
        None => {
            let response = api.decorate(
                Response::error(503, "database API is not available"),
                &api_request,
                cors_origin.as_deref(),
            );
            return response.into_axum();
        }
    };

    let websocket = match WebSocketUpgrade::from_request_parts(&mut parts, &()).await {
        Ok(websocket) => websocket,
        Err(_) => {
            // Mirror Go's "could not upgrade" path while keeping the security
            // and CORS headers set by the main handler.
            let response = api.decorate(
                Response::error(400, "could not upgrade websocket"),
                &api_request,
                cors_origin.as_deref(),
            );
            return response.into_axum();
        }
    };

    let ws_guard = api
        .ws_write_guard
        .read()
        .unwrap_or_else(|error| error.into_inner())
        .clone();
    let ws_admin_token = api_request
        .header("x-portmaster-admin-token")
        .or_else(|| api_request.query_param("admin_token"))
        .map(str::to_string);
    let ws_peer = if api_request.remote_addr.is_empty() {
        None
    } else {
        Some(api_request.remote_addr.clone())
    };

    websocket
        .read_buffer_size(1024)
        .write_buffer_size(65536)
        .on_upgrade(move |socket| {
            database_ws_session(socket, databases, ws_guard, ws_admin_token, ws_peer)
        })
}

async fn database_ws_session(
    socket: WebSocket,
    databases: Arc<Databases>,
    ws_guard: Option<WsWriteGuard>,
    ws_admin_token: Option<String>,
    ws_peer: Option<String>,
) {
    let mut socket = socket;
    let (api, mut frames) =
        DatabaseApi::with_guards(databases, ws_guard, ws_admin_token, ws_peer);

    loop {
        tokio::select! {
            frame = frames.recv() => {
                let Some(frame) = frame else {
                    break;
                };
                if socket.send(Message::Binary(frame.into())).await.is_err() {
                    break;
                }
            }
            message = socket.recv() => {
                match message {
                    Some(Ok(Message::Binary(data))) => api.handle(&data),
                    Some(Ok(Message::Text(text))) => api.handle(text.as_bytes()),
                    Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                    Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break,
                }
            }
        }
    }

    api.shutdown();
}
