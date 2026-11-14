//! WS client engine — tokio + tungstenite port of the mobile
//! `WsTransport`/`HermesWsClient` core (card T5): connect with ticket or
//! token, JSON-RPC call/send replay, event listener sink, generation-based
//! reconnect with backoff and terminal-auth stop.
//!
//! Layout: one engine task owns the connection state machine (status,
//! generation, installed stream, outbound queue, reconnect scheduling).
//! Shared bookkeeping (pending calls, dedupe gate, capability ids) lives in
//! `Arc<Inner>` so per-call timer tasks resolve without poking the engine
//! loop. The engine runs until process end (mobile singleton parity);
//! `disconnect()` is the control knob.
//!
//! Mobile deltas (documented in docs/protocol-notes.md): no NO_NETWORK
//! status, no foreground/lease lifecycle, ConnectionHealth liveness probing
//! and the `session.events.since` backfill orchestration stay with T8.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::net::TcpStream;
use tokio::sync::{broadcast, mpsc, watch};
use tokio_tungstenite::tungstenite::protocol::CloseFrame;
use tokio_tungstenite::tungstenite::{Error as WsError, Message as WsMessage};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

use crate::hosted_rooms::{self, GroupsCapabilitiesParams, HostedRoomsCapabilities};
use crate::jsonrpc2::{EVENT_NOTIFICATION_METHOD, Incoming, Request, RpcId};
use crate::methods::{CLIENT_CAPABILITIES, GATEWAY_PING, GROUPS_CAPABILITIES};
use crate::params::ClientCapabilitiesParams;
use crate::ws::channel::{PendingMap, decorate_profile};
use crate::ws::config::{ConnectionStatus, WsConfig};
use crate::ws::credentials::{CredentialError, CredentialSource};
use crate::ws::incoming::{CONNECTION_LOST_MESSAGE, RpcCallError, WsIncoming};
use crate::ws::reconnect::ReconnectPolicy;
use crate::ws::replay::DedupeGate;
use crate::ws::url::build_ws_url;

/// Live WebSocket stream type shared by the client and the loopback test
/// gateway.
pub type ClientStream = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// Event-sink buffer (mobile: `MutableSharedFlow(extraBufferCapacity = 2048,
/// DROP_OLDEST)`). Documented delta: slow subscribers receive
/// `broadcast::error::Lagged` and resync instead of silent drops.
pub const EVENT_LISTENER_BUFFER: usize = 2048;

const GATEWAY_READY_EVENT: &str = "gateway.ready";
/// JSON-RPC "method not found": the gateway does not implement the method.
const METHOD_NOT_FOUND: i64 = -32601;
const INTERNAL_SHAPE: &str = "classification guaranteed this member exists";

/// An outbound frame queued while disconnected; replayed in order on the
/// next successful open (mobile messageQueue drain semantics — ids are
/// unique per call, so no id-keyed dedupe is needed).
struct QueuedFrame {
    json: String,
}

struct Inner {
    cfg: WsConfig,
    credentials: Box<dyn CredentialSource>,
    commands: mpsc::UnboundedSender<Command>,
    status: Mutex<watch::Sender<ConnectionStatus>>,
    events: broadcast::Sender<WsIncoming>,
    pending: Arc<PendingMap>,
    /// `client.capabilities` request ids awaiting their reply (mobile
    /// `capabilityRequestIds`): resolved normally, folded into
    /// `declines_not_shown`, and NOT re-broadcast.
    capability_ids: Mutex<HashSet<RpcId>>,
    declines_not_shown: AtomicBool,
    /// `canonical_clarify_batch` from the capability reply (mobile
    /// `rpcChannel.canonicalClarifyBatch`): gates `clarify.lock` batches.
    canonical_clarify_batch: AtomicBool,
    /// `session_authority` from `gateway.ready` (mobile
    /// `rpcChannel.sessionAuthority`): gates `prompt.submit.clarify_batch`.
    session_authority: AtomicBool,
    /// Hosted-room gate from this connection's `groups.capabilities` probe
    /// (mobile `HermesHostedRoomsSource.capabilities`). Starts closed, reset on
    /// disconnect, replaced by each probe made on the live connection.
    hosted_rooms: Mutex<HostedRoomsCapabilities>,
    gate: Mutex<DedupeGate>,
    queue: Mutex<VecDeque<QueuedFrame>>,
    profile: Mutex<Option<String>>,
    generation: AtomicU64,
    accept_queued_messages: AtomicBool,
    intentional_close: AtomicBool,
    policy: Mutex<ReconnectPolicy>,
    attempt: Mutex<Option<tokio::task::JoinHandle<()>>>,
}

enum Command {
    Connect,
    Disconnect {
        clear_pending_messages: bool,
    },
    Frame {
        id: RpcId,
        json: String,
        queue_if_disconnected: bool,
    },
    /// A same-id answer to a gateway server request. Never queued: the ack
    /// resolves once the frame is written to the socket, or fails.
    RespondFrame {
        json: String,
        ack: tokio::sync::oneshot::Sender<Result<(), String>>,
    },
    Connected {
        generation: u64,
        stream: Box<ClientStream>,
    },
    AttemptFailed {
        generation: u64,
        outcome: AttemptFailure,
    },
    ReconnectDue {
        generation: u64,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AttemptFailure {
    AuthExpired,
    Transient,
    /// Transient, and the ticket endpoint answered 5xx (booting gateway):
    /// same status as `Transient`, short reconnect ceiling (mobile 6ef0b15b).
    ServerNotReady,
    Rejected,
}

/// Cloneable handle around the running engine — mobile's `HermesWsClient`
/// singleton, instance-shaped. Clone freely across threads.
#[derive(Clone)]
pub struct WsClient(Arc<Inner>);

impl WsClient {
    /// Spawn the engine on the current tokio runtime (panics outside one —
    /// call from inside the sidecar thread that owns the runtime).
    pub fn spawn(config: WsConfig, credentials: impl CredentialSource) -> Self {
        Self::spawn_boxed(config, Box::new(credentials))
    }

    pub fn spawn_boxed(config: WsConfig, credentials: Box<dyn CredentialSource>) -> Self {
        let (inner, rx) = build_inner(config, credentials);
        tokio::spawn(engine_loop(inner.clone(), rx));
        WsClient(inner)
    }

    /// Subscribe to connection status changes (mobile `connectionStatus`).
    pub fn subscribe_status(&self) -> watch::Receiver<ConnectionStatus> {
        self.0
            .status
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .subscribe()
    }

    pub fn status(&self) -> ConnectionStatus {
        *self
            .0
            .status
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .borrow()
    }

    pub fn is_connected(&self) -> bool {
        self.status() == ConnectionStatus::Connected
    }

    /// Subscribe to the event sink (mobile `events` SharedFlow).
    pub fn subscribe_events(&self) -> broadcast::Receiver<WsIncoming> {
        self.0.events.subscribe()
    }

    /// Explicit connect (mobile `connect()`): no-op while already
    /// Connected/Connecting/Reconnecting; from `AuthExpired` it tears down,
    /// bumps the generation and re-opens — the only way back in, after the
    /// app re-authenticated.
    pub fn connect(&self) {
        let _ = self.0.commands.send(Command::Connect);
    }

    /// Intentional disconnect (mobile `disconnect(clearPendingMessages)`):
    /// closes the socket, rejects pending calls, stops every retry loop.
    /// With `clear_pending_messages` the outbound queue and replay
    /// watermarks are wiped and queued sends are dropped until the next
    /// explicit `connect()`.
    pub fn disconnect(&self, clear_pending_messages: bool) {
        let _ = self.0.commands.send(Command::Disconnect {
            clear_pending_messages,
        });
    }

    /// Set/clear the active profile injected into profile-scoped method
    /// params (mobile `WsProfileParams.decorate`; card T7 wires the value).
    pub fn set_profile(&self, profile: Option<String>) {
        *self.0.profile.lock().unwrap_or_else(|e| e.into_inner()) = profile;
    }

    pub fn active_profile(&self) -> Option<String> {
        self.0
            .profile
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Send a fire-and-forget request; queued for replay on the next
    /// connection when currently disconnected (mobile `send(...)`).
    pub fn send(&self, method: &str, params: Value) -> RpcId {
        self.send_impl(method, params, true)
    }

    /// Variant with `queueIfDisconnected = false` (mobile
    /// `send(..., queueIfDisconnected = false)`, e.g. `client.capabilities`):
    /// silently dropped while disconnected.
    pub fn send_now(&self, method: &str, params: Value) -> RpcId {
        self.send_impl(method, params, false)
    }

    fn send_impl(&self, method: &str, mut params: Value, queue_if_disconnected: bool) -> RpcId {
        let id = self.0.pending.next_id();
        if let Value::Object(_) = params {
            if let Some(profile) = self.active_profile() {
                decorate_profile(method, &mut params, &profile);
            }
        } else {
            // Contract: params is always an object (an empty object is legal).
            params = Value::Object(serde_json::Map::new());
        }
        let json = Request::new(id.clone(), method, &params)
            .to_json_string()
            .expect("request frame serialization cannot fail for Value params");
        let _ = self.0.commands.send(Command::Frame {
            id: id.clone(),
            json,
            queue_if_disconnected,
        });
        id
    }

    /// Typed send via a T3 method descriptor (mobile `send(method, params)`).
    pub fn send_typed<P, R>(&self, method: &crate::methods::RpcMethod<P, R>, params: P) -> RpcId
    where
        P: Serialize,
        R: DeserializeOwned,
    {
        let encoded = method
            .encode_params(&params)
            .expect("typed params serialization cannot fail");
        self.send(method.name, encoded)
    }

    /// Typed call: send + await + decode the result (mobile `rpcChannel.call`).
    pub async fn call_typed<P, R>(
        &self,
        method: &crate::methods::RpcMethod<P, R>,
        params: P,
    ) -> Result<R, RpcCallError>
    where
        P: Serialize,
        R: DeserializeOwned,
    {
        let encoded = method.encode_params(&params).map_err(RpcCallError::Codec)?;
        let raw = self
            .call_with_options(method.name, encoded, self.0.cfg.request_timeout, false)
            .await?;
        method.decode_result(raw).map_err(RpcCallError::Codec)
    }

    /// Untyped call with the default 120 s timeout (mobile `request().await()`).
    pub async fn call(&self, method: &str, params: Value) -> Result<Value, RpcCallError> {
        let timeout = self.0.cfg.request_timeout;
        self.call_with_options(method, params, timeout, false).await
    }

    pub async fn call_with_timeout(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, RpcCallError> {
        self.call_with_options(method, params, timeout, false).await
    }

    /// Liveness probe against the inline `gateway.ping` transport method
    /// (mobile `ConnectionHealth.ping`). Returns the raw pong result.
    pub async fn ping(&self, timeout: Duration) -> Result<Value, RpcCallError> {
        self.call_with_timeout(GATEWAY_PING, serde_json::json!({}), timeout)
            .await
    }

    /// Full-request knobs: timeout + `suppressErrorEvent` (mobile #1089
    /// opt-in: an error response fails only the awaiting call and is NOT
    /// re-broadcast to the shared event sink).
    pub async fn call_with_options(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
        suppress_error_event: bool,
    ) -> Result<Value, RpcCallError> {
        let id = self.0.pending.next_id();
        // Order matters: register + arm BEFORE the frame is enqueued — a
        // response cannot arrive before this Frame command is processed.
        let rx = self
            .0
            .pending
            .register(id.clone(), method, suppress_error_event);
        PendingMap::arm_timeout(&self.0.pending, &id, timeout);
        let frame = Request::new(id.clone(), method, &params)
            .to_json_string()
            .expect("request frame serialization cannot fail");
        let _ = self.0.commands.send(Command::Frame {
            id,
            json: frame,
            queue_if_disconnected: true,
        });
        rx.await.unwrap_or_else(|_| {
            Err(RpcCallError::Disconnected(
                CONNECTION_LOST_MESSAGE.to_owned(),
            ))
        })
    }

    /// Answer a gateway-originated request with a same-id result frame
    /// (mobile `respondToServerRequest`). Returns whether the client was
    /// connected when the frame was handed to the transport.
    pub fn respond_to_server_request(&self, id: impl Into<RpcId>, result: Value) -> bool {
        let id = id.into();
        let json = Incoming::respond_result(id.clone(), result).to_string();
        self.respond_with_frame(id, json)
    }

    /// Same-id result for a gateway-originated request, with an ack: `Ok` once
    /// the frame has been written to the socket, `Err` (not queued) when it
    /// could not be. The gateway sends no reply to a result frame, so the
    /// write is the strongest acknowledgement the protocol offers; the
    /// desktop records an answer only after this returns `Ok`.
    pub async fn respond_to_server_request_acked(
        &self,
        id: impl Into<RpcId>,
        result: Value,
    ) -> Result<(), String> {
        let json = Incoming::respond_result(id.into(), result).to_string();
        let (ack, rx) = tokio::sync::oneshot::channel();
        if self
            .0
            .commands
            .send(Command::RespondFrame { json, ack })
            .is_err()
        {
            return Err(CONNECTION_LOST_MESSAGE.to_owned());
        }
        rx.await
            .unwrap_or_else(|_| Err(CONNECTION_LOST_MESSAGE.to_owned()))
    }

    /// Standard JSON-RPC error reply for a gateway-originated request.
    pub fn respond_to_server_request_error(
        &self,
        id: impl Into<RpcId>,
        code: i64,
        message: &str,
    ) -> bool {
        let id = id.into();
        let json = Incoming::respond_error(id.clone(), code, message).to_string();
        self.respond_with_frame(id, json)
    }

    fn respond_with_frame(&self, id: RpcId, json: String) -> bool {
        let connected = self.is_connected();
        let _ = self.0.commands.send(Command::Frame {
            id,
            json,
            queue_if_disconnected: false,
        });
        connected
    }

    /// True once this connection's `client.capabilities` reply advertised
    /// `declines_not_shown` (mobile `rpcChannel.declinesNotShown`).
    pub fn declines_not_shown(&self) -> bool {
        self.0.declines_not_shown.load(Ordering::SeqCst)
    }

    /// True once this connection's capability reply advertised
    /// `canonical_clarify_batch` (mobile `rpcChannel.canonicalClarifyBatch`).
    pub fn canonical_clarify_batch(&self) -> bool {
        self.0.canonical_clarify_batch.load(Ordering::SeqCst)
    }

    /// True once `gateway.ready` reported `session_authority` (mobile
    /// `rpcChannel.sessionAuthority`).
    pub fn session_authority(&self) -> bool {
        self.0.session_authority.load(Ordering::SeqCst)
    }

    /// Hosted-room gate as last decided on this connection. Closed until a
    /// [`probe_hosted_rooms`](Self::probe_hosted_rooms) succeeds; closed again
    /// on disconnect. Every flag is `false` while the gate is closed.
    pub fn hosted_rooms(&self) -> HostedRoomsCapabilities {
        *self
            .0
            .hosted_rooms
            .lock()
            .unwrap_or_else(|e| e.into_inner())
    }

    /// Runtime probe: `groups.capabilities` on the live connection, decided by
    /// [`hosted_rooms::gate`]. Returns the new gate and stores it.
    ///
    /// - A reply that decodes is gated as-is.
    /// - JSON-RPC `-32601` (method not found) and a reply that does not decode
    ///   both mean "no hosted rooms": the gate closes.
    /// - Any other failure (timeout, disconnect, other RPC error) keeps the
    ///   previous gate, so a transient error never opens or hides anything.
    /// - A probe whose connection generation changed while in flight (the
    ///   socket dropped or reconnected) is not stored.
    pub async fn probe_hosted_rooms(&self) -> HostedRoomsCapabilities {
        let generation = self.0.generation.load(Ordering::SeqCst);
        let params = GroupsCapabilitiesParams {
            profile: self.active_profile(),
        };
        let decided = match self.call_typed(&GROUPS_CAPABILITIES, params).await {
            Ok(wire) => hosted_rooms::gate(&wire),
            Err(RpcCallError::Rpc(error)) if error.code == METHOD_NOT_FOUND => {
                HostedRoomsCapabilities::UNSUPPORTED
            }
            Err(RpcCallError::Codec(_)) => HostedRoomsCapabilities::UNSUPPORTED,
            Err(_) => return self.hosted_rooms(),
        };
        if generation == self.0.generation.load(Ordering::SeqCst) {
            *self
                .0
                .hosted_rooms
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = decided;
        }
        decided
    }

    /// Per-session event watermarks (observability; the live dedupe gate).
    pub fn seq_watermarks(&self) -> HashMap<String, i64> {
        self.0
            .gate
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .watermarks()
    }
}

fn build_inner(
    config: WsConfig,
    credentials: Box<dyn CredentialSource>,
) -> (Arc<Inner>, mpsc::UnboundedReceiver<Command>) {
    let (commands, rx) = mpsc::unbounded_channel();
    let (status_tx, _) = watch::channel(ConnectionStatus::Disconnected);
    let (events, _) = broadcast::channel(EVENT_LISTENER_BUFFER);
    let inner = Arc::new(Inner {
        policy: Mutex::new(ReconnectPolicy::new(config.reconnect.clone())),
        cfg: config,
        credentials,
        commands,
        status: Mutex::new(status_tx),
        events,
        pending: Arc::new(PendingMap::default()),
        capability_ids: Mutex::new(HashSet::new()),
        declines_not_shown: AtomicBool::new(false),
        canonical_clarify_batch: AtomicBool::new(false),
        session_authority: AtomicBool::new(false),
        hosted_rooms: Mutex::new(HostedRoomsCapabilities::UNSUPPORTED),
        gate: Mutex::new(DedupeGate::default()),
        queue: Mutex::new(VecDeque::new()),
        profile: Mutex::new(None),
        generation: AtomicU64::new(0),
        accept_queued_messages: AtomicBool::new(true),
        intentional_close: AtomicBool::new(false),
        attempt: Mutex::new(None),
    });
    (inner, rx)
}

fn set_status(inner: &Inner, status: ConnectionStatus) {
    inner
        .status
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .send_replace(status);
}

fn current_status(inner: &Inner) -> ConnectionStatus {
    *inner
        .status
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .borrow()
}

async fn engine_loop(inner: Arc<Inner>, mut rx: mpsc::UnboundedReceiver<Command>) {
    let mut conn: Option<(u64, ClientStream)> = None;
    loop {
        tokio::select! {
            command = rx.recv() => {
                match command {
                    None => return,
                    Some(command) => handle_command(&inner, &mut conn, command).await,
                }
            }
            incoming = read_next(&mut conn) => {
                let generation = conn.as_ref().map(|(g, _)| *g).unwrap_or_default();
                match incoming {
                    Some(Ok(WsMessage::Text(text))) => dispatch_frame(&inner, text.as_str()),
                    Some(Ok(WsMessage::Close(frame))) => {
                        on_connection_lost(
                            &inner,
                            &mut conn,
                            generation,
                            is_terminal_auth_close(frame.as_ref()),
                        );
                    }
                    // tungstenite answers pings on the read side; binary
                    // frames are ignored (mobile onMessage(text) parity).
                    Some(Ok(_)) => {}
                    Some(Err(_)) => on_connection_lost(&inner, &mut conn, generation, false),
                    None => on_connection_lost(&inner, &mut conn, generation, false),
                }
            }
        }
    }
}

async fn read_next(conn: &mut Option<(u64, ClientStream)>) -> Option<Result<WsMessage, WsError>> {
    match conn.as_mut() {
        Some((_, stream)) => stream.next().await,
        None => std::future::pending::<Option<Result<WsMessage, WsError>>>().await,
    }
}

async fn handle_command(
    inner: &Arc<Inner>,
    conn: &mut Option<(u64, ClientStream)>,
    command: Command,
) {
    match command {
        Command::Connect => on_connect(inner, conn),
        Command::Disconnect {
            clear_pending_messages,
        } => on_disconnect(inner, conn, clear_pending_messages).await,
        Command::Frame {
            id,
            json,
            queue_if_disconnected,
        } => on_frame(inner, conn, id, json, queue_if_disconnected).await,
        Command::RespondFrame { json, ack } => on_respond_frame(inner, conn, json, ack).await,
        Command::Connected { generation, stream } => {
            on_connected(inner, conn, generation, stream).await
        }
        Command::AttemptFailed {
            generation,
            outcome,
        } => on_attempt_failed(inner, generation, outcome),
        Command::ReconnectDue { generation } => on_reconnect_due(inner, conn, generation),
    }
}

fn on_connect(inner: &Arc<Inner>, conn: &mut Option<(u64, ClientStream)>) {
    match current_status(inner) {
        ConnectionStatus::Connected
        | ConnectionStatus::Connecting
        | ConnectionStatus::Reconnecting => {}
        ConnectionStatus::AuthExpired => {
            // Explicit connect may leave the terminal auth state (mobile
            // connect() AUTH_EXPIRED branch): tear down, fresh generation.
            inner.intentional_close.store(false, Ordering::SeqCst);
            inner.generation.fetch_add(1, Ordering::SeqCst);
            inner
                .pending
                .reject_all_disconnected(CONNECTION_LOST_MESSAGE);
            abort_attempt(inner);
            set_status(inner, ConnectionStatus::Connecting);
            inner
                .policy
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .reset();
            open_attempt(inner);
        }
        ConnectionStatus::Disconnected => {
            inner.intentional_close.store(false, Ordering::SeqCst);
            inner.generation.fetch_add(1, Ordering::SeqCst);
            set_status(inner, ConnectionStatus::Connecting);
            inner
                .policy
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .reset();
            open_attempt(inner);
        }
    }
    let _ = conn;
}

async fn on_disconnect(
    inner: &Arc<Inner>,
    conn: &mut Option<(u64, ClientStream)>,
    clear_pending_messages: bool,
) {
    inner.intentional_close.store(true, Ordering::SeqCst);
    inner.generation.fetch_add(1, Ordering::SeqCst);
    abort_attempt(inner);
    inner
        .capability_ids
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clear();
    inner.declines_not_shown.store(false, Ordering::SeqCst);
    inner.canonical_clarify_batch.store(false, Ordering::SeqCst);
    inner.session_authority.store(false, Ordering::SeqCst);
    *inner.hosted_rooms.lock().unwrap_or_else(|e| e.into_inner()) =
        HostedRoomsCapabilities::UNSUPPORTED;
    if clear_pending_messages {
        inner
            .queue
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        inner.accept_queued_messages.store(false, Ordering::SeqCst);
        inner.gate.lock().unwrap_or_else(|e| e.into_inner()).clear();
    }
    inner
        .pending
        .reject_all_disconnected(CONNECTION_LOST_MESSAGE);
    set_status(inner, ConnectionStatus::Disconnected);
    if let Some((_, mut stream)) = conn.take() {
        // Best-effort close frame; dropping the stream finishes the teardown.
        let _ = stream.send(WsMessage::Close(None)).await;
    }
}

/// Write a server-request answer now, or report why it could not go out.
/// Nothing is queued: a reply to a request the socket no longer carries is
/// meaningless, so the caller keeps its prompt open and retries.
async fn on_respond_frame(
    inner: &Arc<Inner>,
    conn: &mut Option<(u64, ClientStream)>,
    json: String,
    ack: tokio::sync::oneshot::Sender<Result<(), String>>,
) {
    let Some((generation, stream)) = conn.as_mut() else {
        let _ = ack.send(Err("not connected to the gateway".to_owned()));
        return;
    };
    let generation = *generation;
    if stream.send(WsMessage::Text(json.into())).await.is_ok() {
        let _ = ack.send(Ok(()));
        return;
    }
    on_connection_lost(inner, conn, generation, false);
    let _ = ack.send(Err(CONNECTION_LOST_MESSAGE.to_owned()));
}

async fn on_frame(
    inner: &Arc<Inner>,
    conn: &mut Option<(u64, ClientStream)>,
    _id: RpcId,
    json: String,
    queue_if_disconnected: bool,
) {
    if let Some((generation, stream)) = conn.as_mut() {
        let generation = *generation;
        if stream.send(WsMessage::Text(json.into())).await.is_err() {
            on_connection_lost(inner, conn, generation, false);
        }
        return;
    }
    if !queue_if_disconnected || !inner.accept_queued_messages.load(Ordering::SeqCst) {
        return;
    }
    if json.len() > inner.cfg.max_outbound_message_bytes {
        return; // oversized: never queued for replay (mobile no-retry rule)
    }
    inner
        .queue
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push_back(QueuedFrame { json });
    // Queuing while nothing is in flight triggers a connect (mobile
    // `if (reconnect) connect()`); the status guards in on_connect keep
    // concurrent triggers single-flight.
    if !inner.intentional_close.load(Ordering::SeqCst)
        && inner
            .attempt
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_none()
        && conn.is_none()
        && current_status(inner) != ConnectionStatus::AuthExpired
    {
        on_connect(inner, conn);
    }
}

async fn on_connected(
    inner: &Arc<Inner>,
    conn: &mut Option<(u64, ClientStream)>,
    generation: u64,
    boxed: Box<ClientStream>,
) {
    let mut stream = *boxed;
    *inner.attempt.lock().unwrap_or_else(|e| e.into_inner()) = None;
    if generation != inner.generation.load(Ordering::SeqCst)
        || inner.intentional_close.load(Ordering::SeqCst)
        || conn.is_some()
    {
        // Superseded generation (mobile: `close(1000, "Superseded")`).
        let _ = stream.close(None).await;
        return;
    }
    set_status(inner, ConnectionStatus::Connected);
    inner
        .policy
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .reset();
    *conn = Some((generation, stream));
    // Drain the outbound queue in order (mobile onOpen drain loop).
    loop {
        let next = inner
            .queue
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pop_front();
        let Some(frame) = next else { break };
        let Some((_, stream)) = conn.as_mut() else {
            break;
        };
        if stream
            .send(WsMessage::Text(frame.json.into()))
            .await
            .is_err()
        {
            let generation = conn.as_ref().map(|(g, _)| *g).unwrap_or_default();
            conn.take();
            on_connection_lost(inner, conn, generation, false);
            return;
        }
    }
}

fn on_attempt_failed(inner: &Arc<Inner>, generation: u64, outcome: AttemptFailure) {
    *inner.attempt.lock().unwrap_or_else(|e| e.into_inner()) = None;
    if generation != inner.generation.load(Ordering::SeqCst)
        || inner.intentional_close.load(Ordering::SeqCst)
    {
        return;
    }
    inner
        .pending
        .reject_all_disconnected(CONNECTION_LOST_MESSAGE);
    match outcome {
        AttemptFailure::AuthExpired => {
            // Terminal: no auto-retry loop ever (mobile AUTH_EXPIRED).
            set_status(inner, ConnectionStatus::AuthExpired);
        }
        AttemptFailure::Transient => {
            set_status(inner, ConnectionStatus::Reconnecting);
            schedule_reconnect(inner, false);
        }
        AttemptFailure::ServerNotReady => {
            set_status(inner, ConnectionStatus::Reconnecting);
            schedule_reconnect(inner, true);
        }
        AttemptFailure::Rejected => {
            // Mobile: DISCONNECTED, nothing scheduled — explicit connect only.
            set_status(inner, ConnectionStatus::Disconnected);
        }
    }
}

fn on_connection_lost(
    inner: &Arc<Inner>,
    conn: &mut Option<(u64, ClientStream)>,
    generation: u64,
    terminal_auth: bool,
) {
    if conn.as_ref().map(|(current, _)| *current) != Some(generation) {
        return; // stale event from a superseded connection
    }
    conn.take();
    *inner.attempt.lock().unwrap_or_else(|e| e.into_inner()) = None;
    inner.generation.fetch_add(1, Ordering::SeqCst);
    inner
        .capability_ids
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clear();
    inner.declines_not_shown.store(false, Ordering::SeqCst);
    inner
        .pending
        .reject_all_disconnected(CONNECTION_LOST_MESSAGE);
    if terminal_auth {
        set_status(inner, ConnectionStatus::AuthExpired);
        return; // STOP — never an auth retry loop
    }
    set_status(inner, ConnectionStatus::Reconnecting);
    schedule_reconnect(inner, false);
}

fn on_reconnect_due(inner: &Arc<Inner>, conn: &mut Option<(u64, ClientStream)>, generation: u64) {
    if generation != inner.generation.load(Ordering::SeqCst)
        || conn.is_some()
        || inner.intentional_close.load(Ordering::SeqCst)
        || inner
            .attempt
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some()
        || current_status(inner) == ConnectionStatus::AuthExpired
    {
        return;
    }
    // Mobile parity: the backoff timer fires openSocket() directly — an
    // auto-reconnect is NOT an explicit connect(), so `on_connect`'s
    // Reconnecting no-op must not swallow it.
    set_status(inner, ConnectionStatus::Connecting);
    open_attempt(inner);
    let _ = conn;
}

fn abort_attempt(inner: &Inner) {
    if let Some(attempt) = inner
        .attempt
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take()
    {
        attempt.abort();
    }
}

fn open_attempt(inner: &Arc<Inner>) {
    let generation = inner.generation.fetch_add(1, Ordering::SeqCst) + 1;
    let task = tokio::spawn(open_attempt_task(inner.clone(), generation));
    *inner.attempt.lock().unwrap_or_else(|e| e.into_inner()) = Some(task);
}

async fn open_attempt_task(inner: Arc<Inner>, generation: u64) {
    let failure: Option<(AttemptFailure, String)> =
        match inner.credentials.acquire(generation).await {
            Err(CredentialError::AuthExpired(message)) => {
                Some((AttemptFailure::AuthExpired, message))
            }
            Err(CredentialError::Transient(message)) => Some((AttemptFailure::Transient, message)),
            Err(CredentialError::ServerNotReady(message)) => {
                Some((AttemptFailure::ServerNotReady, message))
            }
            Err(CredentialError::Rejected(message)) => Some((AttemptFailure::Rejected, message)),
            Ok(credential) => match build_ws_url(
                &inner.cfg.base_url,
                &inner.cfg.ws_path,
                credential.param,
                &credential.value,
            ) {
                Err(error) => Some((AttemptFailure::Rejected, format!("{error}"))),
                Ok(url) => match tokio_tungstenite::connect_async(url.as_str()).await {
                    Ok((stream, _response)) => {
                        let _ = inner.commands.send(Command::Connected {
                            generation,
                            stream: Box::new(stream),
                        });
                        None
                    }
                    Err(WsError::Http(response)) => {
                        let status = response.status().as_u16();
                        if status == 401 || status == 403 {
                            // Mobile onFailure: handshake 401(3) → AUTH_EXPIRED.
                            Some((
                                AttemptFailure::AuthExpired,
                                format!("ws handshake HTTP {status}"),
                            ))
                        } else {
                            Some((
                                AttemptFailure::Transient,
                                describe_ws_error(&WsError::Http(response)),
                            ))
                        }
                    }
                    Err(error) => Some((AttemptFailure::Transient, describe_ws_error(&error))),
                },
            },
        };
    if let Some((outcome, _detail)) = failure {
        // The detail intentionally stays local (it may embed host/context);
        // the engine only needs the classification.
        let _ = inner.commands.send(Command::AttemptFailed {
            generation,
            outcome,
        });
    }
}

/// Class-only error description (mobile logs exception classes only; the
/// display of a tungstenite error embeds the URL, which must never be logged).
fn describe_ws_error(error: &WsError) -> String {
    match error {
        WsError::Http(response) => format!("ws handshake HTTP {}", response.status().as_u16()),
        WsError::Io(_) => "ws handshake io error".to_owned(),
        WsError::Url(_) => "ws handshake url error".to_owned(),
        WsError::Protocol(_) => "ws handshake protocol error".to_owned(),
        _ => "ws handshake failed".to_owned(),
    }
}

fn schedule_reconnect(inner: &Arc<Inner>, server_not_ready: bool) {
    if inner.intentional_close.load(Ordering::SeqCst)
        || current_status(inner) == ConnectionStatus::AuthExpired
    {
        return;
    }
    let generation = inner.generation.load(Ordering::SeqCst);
    let delay = {
        let mut policy = inner.policy.lock().unwrap_or_else(|e| e.into_inner());
        let delay = policy.next_delay();
        if server_not_ready {
            policy.advance_server_not_ready();
        } else {
            policy.advance();
        }
        delay
    };
    let commands = inner.commands.clone();
    tokio::spawn(async move {
        tokio::time::sleep(delay).await;
        let _ = commands.send(Command::ReconnectDue { generation });
    });
}

/// Mobile `isTerminalAuthClose`: close codes 4401/4403, or the reason
/// contains `unauthorized` / starts with `auth:` (case-insensitive).
fn is_terminal_auth_close(frame: Option<&CloseFrame>) -> bool {
    let Some(frame) = frame else { return false };
    let code = u16::from(frame.code);
    if code == 4401 || code == 4403 {
        return true;
    }
    let reason = frame.reason.as_str().to_ascii_lowercase();
    reason.contains("unauthorized") || reason.starts_with("auth:")
}

// ── Incoming frame dispatch (mobile RpcChannel.handleIncomingFrame) ─────────

fn dispatch_frame(inner: &Arc<Inner>, text: &str) {
    match Incoming::parse(text) {
        Ok(parsed) => dispatch_parsed(inner, parsed, text),
        Err(_) => emit(
            inner,
            WsIncoming::Unknown {
                raw: text.to_owned(),
            },
        ),
    }
}

fn dispatch_parsed(inner: &Arc<Inner>, incoming: Incoming, raw: &str) {
    if incoming.is_response() {
        dispatch_response(inner, incoming);
        return;
    }
    if incoming.is_server_request() {
        emit(
            inner,
            WsIncoming::ServerRequest {
                id: incoming.id.expect(INTERNAL_SHAPE),
                method: incoming.method.expect(INTERNAL_SHAPE),
                params: incoming.params.unwrap_or_else(|| serde_json::json!({})),
                replayed: false,
            },
        );
        return;
    }
    if incoming.is_notification() && incoming.method.as_deref() == Some(EVENT_NOTIFICATION_METHOD) {
        dispatch_event(inner, incoming, raw);
        return;
    }
    emit(
        inner,
        WsIncoming::Unknown {
            raw: raw.to_owned(),
        },
    );
}

fn dispatch_response(inner: &Arc<Inner>, incoming: Incoming) {
    let id = incoming.id.expect(INTERNAL_SHAPE);
    let is_capability = inner
        .capability_ids
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(&id);
    // Resolve the pending call BEFORE event emission (mobile resolves the raw
    // result first, then classifies the event copy); the suppress flag must be
    // read while the entry is still registered (same order as mobile's
    // RpcError branch).
    let suppressed = inner.pending.is_suppressed(&id);
    match (&incoming.error, &incoming.result) {
        (Some(error), _) => {
            inner
                .pending
                .resolve(&id, Err(RpcCallError::Rpc(error.clone())));
            if is_capability {
                return; // consumed, never broadcast
            }
            if suppressed {
                return; // per-request opt-in: no shared error event (#1089)
            }
            emit(
                inner,
                WsIncoming::RpcError {
                    id,
                    error: error.clone(),
                },
            );
        }
        (None, Some(result)) => {
            inner.pending.resolve(&id, Ok(result.clone()));
            if is_capability {
                if result.get("declines_not_shown") == Some(&Value::Bool(true)) {
                    inner.declines_not_shown.store(true, Ordering::SeqCst);
                }
                // Mobile `consumeCapabilityResponse`: the flag is replaced by
                // each capability reply, not OR-ed.
                inner.canonical_clarify_batch.store(
                    result.get("canonical_clarify_batch") == Some(&Value::Bool(true)),
                    Ordering::SeqCst,
                );
                return; // consumed, never broadcast
            }
            emit(
                inner,
                WsIncoming::RpcResult {
                    id,
                    result: result.clone(),
                },
            );
        }
        (None, None) => {
            // `"result": null` replies are neither response nor event (T3 note).
            emit(inner, WsIncoming::Unknown { raw: String::new() });
        }
    }
    // Resume/replay replies carry still-open server requests next to the
    // result ring; re-deliver them through the same dispatch path with
    // replayed = true (mobile RpcChannel.kt:300-313).
    if let Some(open_requests) = incoming
        .result
        .as_ref()
        .and_then(|result| result.get("open_requests"))
        .and_then(Value::as_array)
    {
        for entry in open_requests {
            let (Some(id), Some(method)) = (
                entry.get("id").and_then(Value::as_str),
                entry.get("method").and_then(Value::as_str),
            ) else {
                continue;
            };
            emit(
                inner,
                WsIncoming::ServerRequest {
                    id: RpcId::new(id),
                    method: method.to_owned(),
                    params: entry
                        .get("params")
                        .cloned()
                        .unwrap_or_else(|| serde_json::json!({})),
                    replayed: true,
                },
            );
        }
    }
}

fn dispatch_event(inner: &Arc<Inner>, incoming: Incoming, raw: &str) {
    let Some(event) = incoming.event() else {
        emit(
            inner,
            WsIncoming::Unknown {
                raw: raw.to_owned(),
            },
        );
        return;
    };
    let envelope = event.envelope().clone();
    let raw_params = incoming.params.expect(INTERNAL_SHAPE);
    // Live dedupe gate (mobile acceptLiveEvent): only events with a NON-BLANK
    // session_id and a seq are gated (mobile sid.isNullOrBlank() || seq == null
    // skips the watermark path entirely); drop seq <= watermark.
    let session_is_dedupable = envelope
        .session_id
        .as_deref()
        .is_some_and(|session_id| !session_id.is_empty());
    if let (true, Some(seq)) = (session_is_dedupable, envelope.seq) {
        let session_id = envelope.session_id.as_deref().expect("checked above");
        if !inner
            .gate
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .accept(session_id, seq)
        {
            return;
        }
    }
    if envelope.event_type.as_deref() == Some(GATEWAY_READY_EVENT) {
        let authority = envelope
            .payload
            .as_ref()
            .and_then(|payload| payload.get("session_authority"))
            == Some(&Value::Bool(true));
        inner.session_authority.store(authority, Ordering::SeqCst);
        let epoch = envelope
            .payload
            .as_ref()
            .and_then(|payload| payload.get("replay_epoch"))
            .and_then(Value::as_str);
        inner
            .gate
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .update_epoch(epoch);
        if inner.cfg.send_client_capabilities {
            send_client_capabilities(inner);
        }
    }
    emit(
        inner,
        WsIncoming::Event {
            envelope,
            raw_params,
        },
    );
}

fn send_client_capabilities(inner: &Arc<Inner>) {
    let id = inner.pending.next_id();
    let encoded = CLIENT_CAPABILITIES
        .encode_params(&ClientCapabilitiesParams {
            server_requests: true,
        })
        .expect("capabilities params serialization cannot fail");
    let json = Request::new(id.clone(), CLIENT_CAPABILITIES.name, &encoded)
        .to_json_string()
        .expect("request frame serialization cannot fail");
    inner
        .capability_ids
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(id.clone());
    let _ = inner.commands.send(Command::Frame {
        id,
        json,
        queue_if_disconnected: false,
    });
}

fn emit(inner: &Arc<Inner>, event: WsIncoming) {
    // No subscribers (or an already-lagged one): intentionally lost.
    let _ = inner.events.send(event);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::params::SessionCorrectionResult;
    use crate::ws::config::{MAX_OUTBOUND_MESSAGE_BYTES, REQUEST_TIMEOUT_MS, ReconnectConfig};
    use crate::ws::credentials::StaticTokenSource;
    use crate::ws::url::DEFAULT_WS_PATH;
    use serde_json::json;
    use tokio::net::TcpListener;
    use tokio_tungstenite::accept_async;
    use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;

    fn fast_cfg(base_url: &str) -> WsConfig {
        WsConfig {
            base_url: base_url.to_owned(),
            ws_path: DEFAULT_WS_PATH.to_owned(),
            request_timeout: Duration::from_millis(REQUEST_TIMEOUT_MS),
            max_outbound_message_bytes: MAX_OUTBOUND_MESSAGE_BYTES,
            reconnect: ReconnectConfig {
                initial_ms: 20,
                base_ms: 5,
                max_ms: 60,
                multiplier: 2.0,
            },
            send_client_capabilities: true,
        }
    }

    fn spawn_client(base: &str) -> WsClient {
        WsClient::spawn(fast_cfg(base), StaticTokenSource::new("tok-1"))
    }

    async fn bind_gateway() -> (TcpListener, String) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        (listener, base)
    }

    async fn accept_ws(listener: &TcpListener) -> WebSocketStream<tokio::net::TcpStream> {
        let (tcp, _) = listener
            .accept()
            .await
            .expect("gateway accepted a client connection");
        accept_async(tcp).await.expect("ws upgrade succeeded")
    }

    async fn wait_status(client: &WsClient, want: ConnectionStatus) {
        let mut rx = client.subscribe_status();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        loop {
            if *rx.borrow() == want {
                return;
            }
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            tokio::time::timeout(remaining, rx.changed())
                .await
                .expect("status transition arrived in time")
                .expect("status watch stays alive");
        }
    }

    async fn recv_event(rx: &mut broadcast::Receiver<WsIncoming>) -> WsIncoming {
        rx.recv().await.expect("event stream stays alive")
    }

    async fn recv_no_event(rx: &mut broadcast::Receiver<WsIncoming>) {
        assert!(
            tokio::time::timeout(Duration::from_millis(250), rx.recv())
                .await
                .is_err(),
            "no event should have been dispatched here"
        );
    }

    async fn next_text<S>(stream: &mut S) -> String
    where
        S: futures_util::Stream<Item = Result<WsMessage, WsError>> + Unpin,
    {
        loop {
            match stream.next().await.expect("gateway socket stays alive") {
                Ok(WsMessage::Text(text)) => return text.to_string(),
                Ok(_) => continue,
                Err(error) => panic!("gateway read failed: {error}"),
            }
        }
    }

    fn event_frame(event_type: &str, session: &str, seq: i64, payload: Value) -> WsMessage {
        WsMessage::Text(
            json!({
                "jsonrpc": "2.0",
                "method": "event",
                "params": {
                    "type": event_type,
                    "session_id": session,
                    "seq": seq,
                    "payload": payload,
                },
            })
            .to_string()
            .into(),
        )
    }

    #[tokio::test]
    async fn connect_call_and_event_roundtrip() {
        let (listener, base) = bind_gateway().await;
        let client = spawn_client(&base);
        let server = tokio::spawn(async move {
            let mut stream = accept_ws(&listener).await;
            let frame = next_text(&mut stream).await;
            let incoming = Incoming::parse(&frame).unwrap();
            assert!(incoming.is_server_request());
            assert_eq!(incoming.method.as_deref(), Some("test.echo"));
            assert_eq!(incoming.id.as_ref().unwrap().as_str(), "1");
            stream
                .send(event_frame("message.token", "s1", 1, json!({"text": "hi"})))
                .await
                .unwrap();
            stream
                .send(WsMessage::Text(
                    json!({"jsonrpc":"2.0","id": incoming.id.unwrap(), "result": {"ok": true}})
                        .to_string()
                        .into(),
                ))
                .await
                .unwrap();
            tokio::time::sleep(Duration::from_millis(250)).await;
        });

        client.connect();
        wait_status(&client, ConnectionStatus::Connected).await;

        // Subscribe BEFORE the call: broadcast does not replay history.
        let mut events = client.subscribe_events();

        let result = client.call("test.echo", json!({})).await.unwrap();
        assert_eq!(result, json!({"ok": true}));

        match recv_event(&mut events).await {
            WsIncoming::Event {
                envelope,
                raw_params,
            } => {
                assert_eq!(envelope.event_type.as_deref(), Some("message.token"));
                assert_eq!(envelope.session_id.as_deref(), Some("s1"));
                assert_eq!(envelope.seq, Some(1));
                assert_eq!(raw_params["payload"]["text"], json!("hi"));
            }
            other => panic!("expected event, got {other:?}"),
        }
        assert_eq!(client.seq_watermarks()["s1"], 1);

        client.disconnect(false);
        wait_status(&client, ConnectionStatus::Disconnected).await;
        server.await.unwrap();
    }

    #[tokio::test]
    async fn queues_while_disconnected_and_drains_on_connect() {
        let (listener, base) = bind_gateway().await;
        let client = spawn_client(&base);
        let server = tokio::spawn(async move {
            let mut stream = accept_ws(&listener).await;
            let a = next_text(&mut stream).await;
            let b = next_text(&mut stream).await;
            (a, b)
        });

        // No connect yet: both sends must be queued without opening anything.
        let first = client.send("test.a", json!({"x": 1}));
        let second = client.send("test.b", json!({"y": 2}));
        assert_eq!(first.as_str(), "1");
        assert_eq!(second.as_str(), "2");

        client.connect();
        wait_status(&client, ConnectionStatus::Connected).await;

        let (a, b) = server.await.unwrap();
        assert!(
            a.contains(r#""id":"1""#) && a.contains(r#""method":"test.a""#),
            "first queued frame must replay first: {a}"
        );
        assert!(
            b.contains(r#""id":"2""#) && b.contains(r#""method":"test.b""#),
            "second queued frame must replay second: {b}"
        );
        client.disconnect(true);
    }

    #[tokio::test]
    async fn pending_calls_fail_on_loss_then_reconnect_happens() {
        let (listener, base) = bind_gateway().await;
        let client = spawn_client(&base);
        let listener = Arc::new(listener);
        // Server holds the socket open and never answers.
        let holder_listener = listener.clone();
        let holder = tokio::spawn(async move {
            let mut stream = accept_ws(&holder_listener).await;
            let _ = next_text(&mut stream).await; // the call we are about to make
            tokio::time::sleep(Duration::from_millis(600)).await;
        });

        client.connect();
        wait_status(&client, ConnectionStatus::Connected).await;

        let pending = client.call("test.silent", json!({}));
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(client.is_connected());

        // Kill the connection from the server side.
        holder.abort();
        match pending.await {
            Err(RpcCallError::Disconnected(message)) => {
                assert_eq!(message, CONNECTION_LOST_MESSAGE);
            }
            other => panic!("pending call must fail on disconnect, got {other:?}"),
        }

        // Auto reconnect kicks in (fast backoff) → a second upgrade lands.
        // The holder was aborted, so a fresh accepter must be waiting for
        // the reconnecting client.
        let holder2_listener = listener.clone();
        let second_accepter = tokio::spawn(async move {
            let stream = accept_ws(&holder2_listener).await;
            tokio::time::sleep(Duration::from_millis(400)).await;
            drop(stream);
        });
        wait_status(&client, ConnectionStatus::Reconnecting).await;
        wait_status(&client, ConnectionStatus::Connected).await;
        client.disconnect(true);
        wait_status(&client, ConnectionStatus::Disconnected).await;
        second_accepter.await.unwrap();
    }

    #[tokio::test]
    async fn auth_close_is_terminal_without_retry_loop() {
        let (listener, base) = bind_gateway().await;
        let client = spawn_client(&base);
        let listener = Arc::new(listener);
        let closer_listener = listener.clone();
        let closer = tokio::spawn(async move {
            let mut stream = accept_ws(&closer_listener).await;
            stream
                .send(WsMessage::Close(Some(CloseFrame {
                    code: CloseCode::Reserved(4401),
                    reason: "unauthorized: stale token".into(),
                })))
                .await
                .unwrap();
        });

        client.connect();

        wait_status(&client, ConnectionStatus::AuthExpired).await;
        closer.await.unwrap();

        // Terminal: no further connection attempts for far longer than the
        // (fast) backoff would need (mobile: never an auth retry loop).
        let no_retry = tokio::time::timeout(Duration::from_millis(400), listener.accept());
        assert!(
            no_retry.await.is_err(),
            "client must not retry after AUTH_EXPIRED"
        );

        // The documented way back in: explicit connect() starts a new attempt.
        client.connect();
        wait_status(&client, ConnectionStatus::Connecting).await;
        client.disconnect(true);
    }

    #[tokio::test]
    async fn failed_handshake_with_404_enters_reconnecting() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let client = spawn_client(&base);

        let refuser = tokio::spawn(async move {
            // Raw TCP: answer every upgrade request with a plain 404.
            loop {
                let Ok((tcp, _)) = listener.accept().await else {
                    return;
                };
                let _ =
                    tokio::time::timeout(Duration::from_millis(200), send_404_and_close(tcp)).await;
            }
        });

        client.connect();
        wait_status(&client, ConnectionStatus::Reconnecting).await;
        client.disconnect(true);
        wait_status(&client, ConnectionStatus::Disconnected).await;
        refuser.abort();
    }

    async fn send_404_and_close(mut tcp: tokio::net::TcpStream) -> std::io::Result<()> {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut request = [0u8; 2048];
        // Drain (bounded) the request headers, then answer with non-101.
        let _ = tokio::time::timeout(Duration::from_millis(500), tcp.read(&mut request)).await;
        tcp.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n")
            .await?;
        tcp.shutdown().await
    }

    #[tokio::test]
    async fn timeout_fails_locally_with_synthetic_error() {
        let (listener, base) = bind_gateway().await;
        let client = spawn_client(&base);
        let server = tokio::spawn(async move {
            let mut stream = accept_ws(&listener).await;
            let _ = next_text(&mut stream).await;
            tokio::time::sleep(Duration::from_millis(400)).await;
        });

        client.connect();
        wait_status(&client, ConnectionStatus::Connected).await;

        let error = client
            .call_with_timeout("test.silent", json!({}), Duration::from_millis(80))
            .await
            .unwrap_err();
        match error {
            RpcCallError::Rpc(rpc) => {
                assert_eq!(rpc.code, -1);
                assert_eq!(rpc.message, "Request timed out: test.silent");
            }
            other => panic!("expected synthetic timeout, got {other:?}"),
        }

        client.disconnect(true);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn suppress_error_event_keeps_errors_off_the_sink() {
        let (listener, base) = bind_gateway().await;
        let client = spawn_client(&base);
        let server = tokio::spawn(async move {
            let mut stream = accept_ws(&listener).await;
            for _ in 0..2 {
                let frame = next_text(&mut stream).await;
                let incoming = Incoming::parse(&frame).unwrap();
                stream
                    .send(WsMessage::Text(
                        json!({
                            "jsonrpc": "2.0",
                            "id": incoming.id.unwrap(),
                            "error": {"code": 4004, "message": "nope"},
                        })
                        .to_string()
                        .into(),
                    ))
                    .await
                    .unwrap();
            }
        });

        client.connect();
        wait_status(&client, ConnectionStatus::Connected).await;

        // Suppressed call: the error resolves ONLY the awaiting call.
        let result = client
            .call_with_options("optional.probe", json!({}), Duration::from_secs(2), true)
            .await;
        match result {
            Err(RpcCallError::Rpc(rpc)) => assert_eq!(rpc.code, 4004),
            other => panic!("expected rpc error, got {other:?}"),
        }
        let mut events = client.subscribe_events();
        recv_no_event(&mut events).await;

        // Default behaviour: the same error ALSO lands on the shared sink.
        client
            .call_with_options("optional.probe", json!({}), Duration::from_secs(2), false)
            .await
            .unwrap_err();
        match recv_event(&mut events).await {
            WsIncoming::RpcError { error, .. } => assert_eq!(error.code, 4004),
            other => panic!("expected RpcError on the sink, got {other:?}"),
        }

        client.disconnect(true);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn server_request_is_answered_with_same_id_frame() {
        let (listener, base) = bind_gateway().await;
        let client = spawn_client(&base);
        let server = tokio::spawn(async move {
            let mut stream = accept_ws(&listener).await;
            // Push only AFTER the test subscribed (broadcast never replays).
            tokio::time::sleep(Duration::from_millis(100)).await;
            stream
                .send(WsMessage::Text(
                    json!({
                        "jsonrpc": "2.0",
                        "id": "srq-7",
                        "method": "clarify",
                        "params": {"question": "go on?"},
                    })
                    .to_string()
                    .into(),
                ))
                .await
                .unwrap();
            next_text(&mut stream).await
        });

        client.connect();
        wait_status(&client, ConnectionStatus::Connected).await;

        let mut events = client.subscribe_events();
        let id = match recv_event(&mut events).await {
            WsIncoming::ServerRequest {
                id,
                method,
                replayed,
                ..
            } => {
                assert_eq!(method, "clarify");
                assert!(!replayed);
                id
            }
            other => panic!("expected ServerRequest, got {other:?}"),
        };
        assert!(client.respond_to_server_request(id, json!({"answer": "yes"})));

        let incoming = Incoming::parse(&server.await.unwrap()).unwrap();
        assert!(incoming.is_response());
        assert_eq!(incoming.reply_id().unwrap().as_str(), "srq-7");
        assert_eq!(incoming.result, Some(json!({"answer": "yes"})));

        client.disconnect(true);
    }

    #[tokio::test]
    async fn server_request_answer_acks_only_when_written() {
        let (listener, base) = bind_gateway().await;
        let client = spawn_client(&base);
        let server = tokio::spawn(async move {
            let mut stream = accept_ws(&listener).await;
            tokio::time::sleep(Duration::from_millis(100)).await;
            stream
                .send(WsMessage::Text(
                    json!({
                        "jsonrpc": "2.0",
                        "id": "srq-8",
                        "method": "clarify",
                        "params": {"question": "which?"},
                    })
                    .to_string()
                    .into(),
                ))
                .await
                .unwrap();
            next_text(&mut stream).await
        });

        // Not connected: the answer is refused, never queued or reported as sent.
        let refused = client
            .respond_to_server_request_acked("srq-8", json!({"answer": "dev"}))
            .await;
        assert!(refused.is_err(), "no socket, no ack");

        client.connect();
        wait_status(&client, ConnectionStatus::Connected).await;
        let mut events = client.subscribe_events();
        let id = match recv_event(&mut events).await {
            WsIncoming::ServerRequest { id, .. } => id,
            other => panic!("expected ServerRequest, got {other:?}"),
        };
        client
            .respond_to_server_request_acked(id, json!({"answer": "dev"}))
            .await
            .expect("written to the socket");

        let incoming = Incoming::parse(&server.await.unwrap()).unwrap();
        assert!(incoming.is_response());
        assert_eq!(incoming.reply_id().unwrap().as_str(), "srq-8");
        assert_eq!(incoming.result, Some(json!({"answer": "dev"})));

        client.disconnect(true);
    }

    #[tokio::test]
    async fn open_requests_in_results_replay_as_server_requests() {
        let (listener, base) = bind_gateway().await;
        let client = spawn_client(&base);
        let server = tokio::spawn(async move {
            let mut stream = accept_ws(&listener).await;
            let frame = next_text(&mut stream).await;
            let incoming = Incoming::parse(&frame).unwrap();
            stream
                .send(WsMessage::Text(
                    json!({
                        "jsonrpc": "2.0",
                        "id": incoming.id.unwrap(),
                        "result": {
                            "open_requests": [
                                {"id": "srq-9", "method": "approval", "params": {"tool": "bash"}}
                            ]
                        },
                    })
                    .to_string()
                    .into(),
                ))
                .await
                .unwrap();
        });

        client.connect();
        wait_status(&client, ConnectionStatus::Connected).await;

        // Subscribe BEFORE the ping: the open_requests events are broadcast
        // while the response dispatches; broadcast does not replay history.
        let mut events = client.subscribe_events();

        client.ping(Duration::from_secs(2)).await.unwrap();
        // Mobile parity: the reply itself ALSO lands on the sink as RpcResult
        // (emitted before the open_requests re-delivery) — skip it.
        loop {
            match recv_event(&mut events).await {
                WsIncoming::RpcResult { .. } => continue,
                WsIncoming::ServerRequest {
                    id,
                    method,
                    params,
                    replayed,
                } => {
                    assert_eq!(id.as_str(), "srq-9");
                    assert_eq!(method, "approval");
                    assert_eq!(params, json!({"tool": "bash"}));
                    assert!(replayed);
                    break;
                }
                other => panic!("expected replayed ServerRequest, got {other:?}"),
            }
        }
        client.disconnect(true);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn gateway_ready_sends_capabilities_and_tracks_declines() {
        let (listener, base) = bind_gateway().await;
        let client = spawn_client(&base);
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let server = tokio::spawn(async move {
            let mut stream = accept_ws(&listener).await;
            // no-id notification: the gateway.ready push
            stream
                .send(WsMessage::Text(
                    json!({
                        "jsonrpc": "2.0",
                        "method": "event",
                        "params": {
                            "type": "gateway.ready",
                            "payload": {
                                "replay_epoch": "e1",
                                "change_events": true,
                                "session_authority": true,
                            },
                        },
                    })
                    .to_string()
                    .into(),
                ))
                .await
                .unwrap();
            let frame = next_text(&mut stream).await;
            let incoming = Incoming::parse(&frame).unwrap();
            assert_eq!(incoming.method.as_deref(), Some("client.capabilities"));
            assert_eq!(incoming.params, Some(json!({"server_requests": true})));
            let id = incoming.id.unwrap();
            tx.send(id.clone()).unwrap();
            stream
                .send(WsMessage::Text(
                    json!({"jsonrpc":"2.0","id": id, "result": {
                        "declines_not_shown": true,
                        "canonical_clarify_batch": true,
                    }})
                    .to_string()
                    .into(),
                ))
                .await
                .unwrap();

            tokio::time::sleep(Duration::from_millis(300)).await;
        });

        client.connect();
        wait_status(&client, ConnectionStatus::Connected).await;

        // The capability reply is folded into the flags and NOT broadcast.
        tokio::time::sleep(Duration::from_millis(150)).await;
        assert!(client.declines_not_shown());
        assert!(
            client.canonical_clarify_batch(),
            "clarify.lock batches are gated on this"
        );
        assert!(
            client.session_authority(),
            "prompt.submit.clarify_batch is gated on this"
        );
        assert!(
            rx.try_recv().is_ok(),
            "server observed the capabilities frame"
        );
        let mut events = client.subscribe_events();
        recv_no_event(&mut events).await;

        client.disconnect(true);
        server.await.unwrap();
    }

    fn advertised_groups() -> Value {
        json!({
            "protocol_version": 2,
            "driver": true,
            "features": ["idempotent_send", "monotonic_log", "room_identity"],
            "methods": [
                "groups.capabilities", "groups.list", "groups.state", "groups.send",
                "groups.log", "groups.stop", "groups.retry", "groups.approve",
                "groups.context"
            ],
            "max_log_limit": 200
        })
    }

    /// Gateway that answers each `groups.capabilities` probe with the next
    /// reply in `replies` (a result or an error object). Returns once all
    /// replies are sent.
    async fn serve_probes(
        listener: TcpListener,
        replies: Vec<Result<Value, Value>>,
    ) -> tokio::task::JoinHandle<()> {
        tokio::spawn(async move {
            let mut stream = accept_ws(&listener).await;
            for reply in replies {
                loop {
                    let frame = next_text(&mut stream).await;
                    let incoming = Incoming::parse(&frame).unwrap();
                    if incoming.method.as_deref() != Some("groups.capabilities") {
                        continue; // client.capabilities etc.
                    }
                    let id = incoming.id.unwrap();
                    let body = match reply.clone() {
                        Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
                        Err(error) => json!({"jsonrpc": "2.0", "id": id, "error": error}),
                    };
                    stream
                        .send(WsMessage::Text(body.to_string().into()))
                        .await
                        .unwrap();
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(300)).await;
        })
    }

    #[tokio::test]
    async fn hosted_rooms_probe_opens_the_gate_only_when_advertised() {
        let (listener, base) = bind_gateway().await;
        let server = serve_probes(
            listener,
            vec![
                Ok(advertised_groups()),
                Err(json!({"code": -32601, "message": "Method not found"})),
            ],
        )
        .await;
        let client = spawn_client(&base);
        client.connect();
        wait_status(&client, ConnectionStatus::Connected).await;

        assert_eq!(client.hosted_rooms(), HostedRoomsCapabilities::UNSUPPORTED);

        let open = client.probe_hosted_rooms().await;
        assert!(open.supported && open.driver && open.context);
        assert!(!open.discard, "discard is not advertised");
        assert_eq!(open.max_log_limit, 200);
        assert_eq!(client.hosted_rooms(), open);

        // -32601 on a later probe closes the gate again.
        let closed = client.probe_hosted_rooms().await;
        assert_eq!(closed, HostedRoomsCapabilities::UNSUPPORTED);
        assert_eq!(client.hosted_rooms(), HostedRoomsCapabilities::UNSUPPORTED);

        client.disconnect(true);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn hosted_rooms_gate_resets_on_disconnect_and_closed_gateway_stays_hidden() {
        let (listener, base) = bind_gateway().await;
        let server = serve_probes(listener, vec![Ok(advertised_groups())]).await;
        let client = spawn_client(&base);
        client.connect();
        wait_status(&client, ConnectionStatus::Connected).await;
        assert!(client.probe_hosted_rooms().await.supported);

        client.disconnect(true);
        wait_status(&client, ConnectionStatus::Disconnected).await;
        assert_eq!(client.hosted_rooms(), HostedRoomsCapabilities::UNSUPPORTED);
        // Disconnected probe is a transport error: the closed gate is kept.
        assert_eq!(
            client.probe_hosted_rooms().await,
            HostedRoomsCapabilities::UNSUPPORTED
        );
        server.await.unwrap();
    }

    #[tokio::test]
    async fn seq_watermarks_dedupe_and_epoch_resets() {
        let (listener, base) = bind_gateway().await;
        let client = spawn_client(&base);
        let server = tokio::spawn(async move {
            let mut stream = accept_ws(&listener).await;
            // Push only AFTER the test subscribed (broadcast never replays
            // history; a cooperative delay is the barrier on a single-thread
            // runtime).
            tokio::time::sleep(Duration::from_millis(100)).await;
            for seq in [1i64, 2, 2, 3] {
                stream
                    .send(event_frame("message.token", "s1", seq, json!({"n": seq})))
                    .await
                    .unwrap();
            }
            // Epoch changes must clear the watermarks (gateway restart parity).
            stream
                .send(event_frame(
                    "gateway.ready",
                    "",
                    0,
                    json!({"replay_epoch": "e1"}),
                ))
                .await
                .unwrap();
            stream
                .send(event_frame(
                    "gateway.ready",
                    "",
                    0,
                    json!({"replay_epoch": "e2"}),
                ))
                .await
                .unwrap();
            // After the reset an old seq must be delivered again.
            stream
                .send(event_frame("message.token", "s1", 2, json!({"n": 2})))
                .await
                .unwrap();
            tokio::time::sleep(Duration::from_millis(150)).await;
        });

        client.connect();
        wait_status(&client, ConnectionStatus::Connected).await;

        let mut events = client.subscribe_events();
        let mut seen: Vec<(Option<i64>, Option<String>)> = Vec::new();
        for _ in 0..3 {
            let WsIncoming::Event { envelope, .. } = recv_event(&mut events).await else {
                panic!("expected event");
            };
            seen.push((envelope.seq, envelope.event_type.clone()));
        }
        assert_eq!(
            seen,
            vec![
                (Some(1), Some("message.token".to_owned())),
                (Some(2), Some("message.token".to_owned())),
                (Some(3), Some("message.token".to_owned())),
            ],
            "duplicate seq 2 must be dropped"
        );
        // NOTE: no watermark assert here: the ready/epoch events may already
        // have reset the gate by the time the test runs (they were sent right
        // behind the token events); the final watermark below is authoritative.

        // The two gateway.ready pushes pass through the sink.
        for _ in 0..2 {
            let WsIncoming::Event { envelope, .. } = recv_event(&mut events).await else {
                panic!("expected gateway.ready event");
            };
            assert_eq!(envelope.event_type.as_deref(), Some("gateway.ready"));
        }

        let WsIncoming::Event { envelope, .. } = recv_event(&mut events).await else {
            panic!("expected re-delivered event after reset");
        };
        assert_eq!(envelope.seq, Some(2), "epoch reset re-delivers old seqs");
        assert_eq!(client.seq_watermarks()["s1"], 2);

        client.disconnect(true);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn unknown_frames_surface_on_the_sink() {
        let (listener, base) = bind_gateway().await;
        let client = spawn_client(&base);
        let server = tokio::spawn(async move {
            let mut stream = accept_ws(&listener).await;
            // Push only AFTER the test subscribed (see seq test note).
            tokio::time::sleep(Duration::from_millis(100)).await;
            stream
                .send(WsMessage::Text("not json at all".into()))
                .await
                .unwrap();
            stream
                .send(WsMessage::Text(
                    json!({"jsonrpc":"2.0","method":"some.other.push","params":{}})
                        .to_string()
                        .into(),
                ))
                .await
                .unwrap();
            tokio::time::sleep(Duration::from_millis(150)).await;
        });

        client.connect();
        wait_status(&client, ConnectionStatus::Connected).await;

        // Subscribe BEFORE the frames arrive: broadcast does not replay history.
        let mut events = client.subscribe_events();

        match recv_event(&mut events).await {
            WsIncoming::Unknown { raw } => assert_eq!(raw, "not json at all"),
            other => panic!("expected Unknown, got {other:?}"),
        }
        match recv_event(&mut events).await {
            WsIncoming::Unknown { raw } => assert!(raw.contains("some.other.push")),
            other => panic!("expected Unknown for non-event notification, got {other:?}"),
        }

        client.disconnect(true);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn profile_injection_scopes_only_allowlisted_methods() {
        let (listener, base) = bind_gateway().await;
        let client = spawn_client(&base);
        client.set_profile(Some("work".to_owned()));
        let server = tokio::spawn(async move {
            let mut stream = accept_ws(&listener).await;
            let create = next_text(&mut stream).await; // session.create (scoped)
            let prompt = next_text(&mut stream).await; // prompt.submit (NOT scoped)
            (create, prompt)
        });

        client.connect();
        wait_status(&client, ConnectionStatus::Connected).await;

        client.send("session.create", json!({"source": "desktop"}));
        client.send("prompt.submit", json!({"session_id": "s1", "text": "hi"}));
        tokio::time::sleep(Duration::from_millis(150)).await;
        client.disconnect(false);

        let (create, prompt) = server.await.unwrap();
        let create = Incoming::parse(&create).unwrap();
        let create_params = create.params.unwrap();
        assert_eq!(
            create_params["profile"],
            json!("work"),
            "scoped method gets profile injected: {create_params}"
        );
        let prompt = Incoming::parse(&prompt).unwrap();
        let prompt_params = prompt.params.unwrap();
        assert!(
            prompt_params.get("profile").is_none(),
            "unscoped method must NOT carry profile: {prompt_params}"
        );
    }

    #[tokio::test]
    async fn typed_call_roundtrip_via_t3_descriptor() {
        use crate::methods::SESSION_STEER;
        use crate::params::SessionCorrectionParams;

        let (listener, base) = bind_gateway().await;
        let client = spawn_client(&base);
        let server = tokio::spawn(async move {
            let mut stream = accept_ws(&listener).await;
            let frame = next_text(&mut stream).await;
            let incoming = Incoming::parse(&frame).unwrap();
            assert_eq!(incoming.method.as_deref(), Some("session.steer"));
            // No active profile → params stay exactly the typed ones.
            assert_eq!(
                incoming.params,
                Some(json!({"session_id": "s1", "text": "focus"}))
            );
            stream
                .send(WsMessage::Text(
                    json!({
                        "jsonrpc": "2.0",
                        "id": incoming.id.unwrap(),
                        "result": {"status": "steered"},
                    })
                    .to_string()
                    .into(),
                ))
                .await
                .unwrap();
            tokio::time::sleep(Duration::from_millis(100)).await;
        });

        client.connect();
        wait_status(&client, ConnectionStatus::Connected).await;

        let result: SessionCorrectionResult = client
            .call_typed(
                &SESSION_STEER,
                SessionCorrectionParams {
                    session_id: "s1".into(),
                    text: "focus".into(),
                },
            )
            .await
            .unwrap();
        assert_eq!(result.status.as_deref(), Some("steered"));

        client.disconnect(true);
        server.await.unwrap();
    }
}
