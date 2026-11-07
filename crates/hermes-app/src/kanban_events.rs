//! The kanban events-socket client (E2.4) — desktop port of mobile
//! `data/ws/KanbanEventsClient.kt`: a plain tungstenite WebSocket at
//! `api/plugins/kanban/events`, board pinned at the handshake (`board`
//! query param) with an optional `since` cursor, one-way server→client
//! frames of `{events: [...], cursor: N}` (parsed by E2.1's tolerant
//! reader in `hermes_proto::ws::kanban_events`).
//!
//! Deliberately NOT the JSON-RPC `WsClient` channel (card lock): there is
//! no RPC framing here — the engine never sends anything; the protocol is
//! one text frame per batch. Credential handling mirrors the T5 discipline
//! per CONNECT ATTEMPT (mobile mints `mintWsTicket()` inside `openSocket`):
//! acquire → build → dial; `AuthExpired`/`Rejected` acquire failures stop
//! (mobile mint failure → AUTH_FAILED), transient failures and socket
//! closes reconnect with 1 s doubling to 30 s backoff, and ONLY a close
//! code 1008 (policy violation — board archived/deleted elsewhere) stops
//! without a reconnect (mobile `BOARD_UNAVAILABLE`; the owner reconciles
//! board availability over REST instead).
//!
//! Cursor: parsed envelopes advance the CLIENT cursor with
//! `max(current, envelope.cursor)` — mobile's synchronized block
//! (`KanbanEventsClient.kt:331-333`) — so every reconnect resumes exactly
//! where the stream left off, and empty batches advance the cursor while
//! dispatching nothing to the consumer.
//!
//! Secrets discipline: connection errors surface CLASS-ONLY (never a URL,
//! never a credential — the sessions/ws-module rule).

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use tokio::sync::mpsc as tio_mpsc;
use tokio_tungstenite::tungstenite::Error as WsError;
use tokio_tungstenite::tungstenite::protocol::Message;

use hermes_proto::ws::{
    CredentialError, CredentialSource, KanbanEventsEnvelope, build_ws_url_with_params,
    parse_kanban_events_frame,
};

/// The events path appended to the base URL (mobile `KANBAN_EVENTS_PATH`).
pub const KANBAN_EVENTS_PATH: &str = "api/plugins/kanban/events";
/// Reconnect backoff floor (mobile `INITIAL_BACKOFF_MS`).
pub const INITIAL_BACKOFF_MS: u64 = 1_000;
/// Reconnect backoff ceiling (mobile `MAX_BACKOFF_MS`).
pub const MAX_BACKOFF_MS: u64 = 30_000;
/// Close code that means "this board is archived/deleted" (mobile
/// `WS_1008_POLICY_VIOLATION`) — report and STOP, never reconnect.
pub const CLOSE_POLICY_VIOLATION: u16 = 1008;
/// Re-subscribe cadence while Connected (desktop delta — mobile re-tails on
/// lifecycle resumes and never sits open this long). Probed live against an
/// isolated dashboard: the gateway routes board-close notifications (code
/// 1008) only to freshly-dialled tail sockets — an events-idle socket of a
/// few tens of seconds keeps receiving EVENTS but never sees the 1008 when
/// its board is deleted or archived elsewhere, so a long-lived tail is a
/// zombie `Live` (no update, no reconcile; the backstop poll is gated off
/// while Live). Re-dialling re-registers the tail; the dial replays missed
/// events as one batched `{cursor, events}` envelope from `since` (probed:
/// 3 missing events arrive in a single frame), so the refresh is lossless,
/// and a dial of a DELETED board answers 101 → immediate close 1008, driving
/// the BoardUnavailable → reconcile path deterministically.
pub const TAIL_REFRESH_SECS: u64 = 30;

/// Connection state of the events stream (mobile `KanbanLiveStatus`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TailStatus {
    /// Stream open and receiving events.
    Connected,
    /// Stream closed; reconnecting with backoff (or waiting for a switch).
    Disconnected,
    /// Credential acquisition failed (terminal): not retrying.
    AuthFailed,
    /// The backend closed with 1008: the board is archived or deleted.
    /// Nothing to say about credentials; not retrying.
    BoardUnavailable,
}

impl TailStatus {
    /// Class-only copy for error surfaces (no URL, no credential).
    pub fn label(self) -> &'static str {
        match self {
            Self::Connected => "connected",
            Self::Disconnected => "disconnected",
            Self::AuthFailed => "authentication failed",
            Self::BoardUnavailable => "board unavailable",
        }
    }
}

/// What one connect attempt reports back to the client task (generation-
/// tagged; the client task itself filters stale generations before
/// anything reaches the engine).
pub enum TailMessage {
    /// The socket opened — attempt `generation` is now live.
    Opened { generation: u64 },
    /// A parsed envelope. The client task advances ITS cursor on this
    /// before forwarding the (non-empty only) batch.
    Events {
        generation: u64,
        envelope: KanbanEventsEnvelope,
    },
    /// The server closed the socket; `code` rides for the 1008 rule.
    Closed { generation: u64, code: Option<u16> },
    /// The attempt failed transiently (transport / credential transient /
    /// unreadable handshake): the client schedules a reconnect.
    Failed { generation: u64 },
    /// The attempt failed terminally on credentials (acquire
    /// AuthExpired/Rejected or handshake 401/403): surfaced as
    /// AuthFailed, NO reconnect.
    AuthFailed { generation: u64 },
}

/// Commands from the engine to the client task (mobile `connect`/
/// `disconnect`; a connect tears any previous attempt down first).
pub enum TailCommand {
    Connect { board: String, since: Option<i64> },
    Disconnect,
}

/// The client task's introspection state — engine-owned reads for the
/// fixture smoke's tail assertions (never anything secret; class-only).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TailDebug {
    /// The board the tail is (last) pinned to.
    pub board: String,
    /// Board slug + `since` of the LAST handshake built (the wire shape
    /// the smoke asserts).
    pub last_handshake: Option<(String, Option<i64>)>,
    /// Current tail generation (bumped per connect/disconnect).
    pub generation: u64,
    /// Connect attempts made within the current generation (a "no
    /// reconnect" assertion observes this NOT growing).
    pub attempts: u64,
    /// Last status the client task surfaced (class copy).
    pub status: String,
    /// True once a Disconnect was issued.
    pub closed: bool,
}

pub struct EventsClient {
    cmd_tx: tio_mpsc::UnboundedSender<TailCommand>,
    /// Status of the current generation (deduped watch — one subscriber
    /// forwarder per engine converts into the engine inbox).
    status_tx: tokio::sync::watch::Sender<TailStatus>,
    /// Non-empty envelopes (mobile `onEvents`); consumers re-fetch REST.
    events_tx: tokio::sync::broadcast::Sender<KanbanEventsEnvelope>,
}

impl EventsClient {
    /// Spawn the client task ON THE CURRENT RUNTIME with an ENGINE-SHARED
    /// introspection state (`tokio::spawn` needs a runtime context — the
    /// cron engine rule). The engine keeps the Arc for the snapshot's
    /// `tail_state` facts; nothing secret rides it (class-only).
    pub fn spawn_with_debug(
        base_url: String,
        credential: Arc<dyn CredentialSource>,
        debug: Arc<Mutex<TailDebug>>,
    ) -> Self {
        let (cmd_tx, cmd_rx) = tio_mpsc::unbounded_channel();
        let (status_tx, _) = tokio::sync::watch::channel(TailStatus::Disconnected);
        let (events_tx, _) = tokio::sync::broadcast::channel(64);
        let task = client_task(
            cmd_rx,
            status_tx.clone(),
            events_tx.clone(),
            debug.clone(),
            base_url,
            credential,
        );
        tokio::spawn(task);
        Self {
            cmd_tx,
            status_tx,
            events_tx,
        }
    }

    /// Open/re-open the stream for `board`, resuming past `since` (a
    /// previous connection is torn down first — safe on board switch).
    pub fn connect(&self, board: &str, since: Option<i64>) {
        let _ = self.cmd_tx.send(TailCommand::Connect {
            board: board.to_owned(),
            since,
        });
    }

    /// Close the stream and cancel any pending reconnect.
    pub fn disconnect(&self) {
        let _ = self.cmd_tx.send(TailCommand::Disconnect);
    }

    /// Status watch (deduped: each transition observed exactly once).
    pub fn subscribe_status(&self) -> tokio::sync::watch::Receiver<TailStatus> {
        self.status_tx.subscribe()
    }

    /// Non-empty envelope stream (mobile `onEvents`; lagged/lost batches
    /// are the backstop poll's problem, not the engine's).
    pub fn subscribe_events(&self) -> tokio::sync::broadcast::Receiver<KanbanEventsEnvelope> {
        self.events_tx.subscribe()
    }
}

struct ClientTask {
    cmd_rx: tio_mpsc::UnboundedReceiver<TailCommand>,
    status_tx: tokio::sync::watch::Sender<TailStatus>,
    events_tx: tokio::sync::broadcast::Sender<KanbanEventsEnvelope>,
    debug: Arc<Mutex<TailDebug>>,
    base_url: String,
    credential: Arc<dyn CredentialSource>,
    /// The live attempt (aborted on any teardown/supersede).
    attempt: Option<tokio::task::JoinHandle<()>>,
    /// Client-owned cursor (mobile's lock-guarded `cursor`): advanced on
    /// every parsed envelope, reused at reconnect.
    cursor: Option<i64>,
    board: Option<String>,
    generation: u64,
    attempts: u64,
    backoff_ms: u64,
    /// No stream wanted anymore (mobile `closed`): connect attempts +
    /// reconnect timers all stop.
    closed: bool,
    /// Armed by every non-1008 close/failure; fires the next attempt.
    reconnect_at: Option<Instant>,
    /// Tail refresh deadline: the re-subscribe while Connected (see
    /// `TAIL_REFRESH_SECS`; armed on Opened, cleared whenever the attempt
    /// leaves Connected).
    refresh_at: Option<Instant>,
    /// Message pipe to THIS task (constructed last; clones go to attempts).
    msgs_tx: tio_mpsc::UnboundedSender<TailMessage>,
    msgs_rx: tio_mpsc::UnboundedReceiver<TailMessage>,
}

async fn client_task(
    cmd_rx: tio_mpsc::UnboundedReceiver<TailCommand>,
    status_tx: tokio::sync::watch::Sender<TailStatus>,
    events_tx: tokio::sync::broadcast::Sender<KanbanEventsEnvelope>,
    debug: Arc<Mutex<TailDebug>>,
    base_url: String,
    credential: Arc<dyn CredentialSource>,
) {
    let (msgs_tx, msgs_rx) = tio_mpsc::unbounded_channel();
    ClientTask {
        cmd_rx,
        status_tx,
        events_tx,
        debug,
        base_url,
        credential,
        attempt: None,
        cursor: None,
        board: None,
        generation: 0,
        attempts: 0,
        backoff_ms: INITIAL_BACKOFF_MS,
        closed: true,
        reconnect_at: None,
        refresh_at: None,
        msgs_tx,
        msgs_rx,
    }
    .run()
    .await;
}

impl ClientTask {
    /// The single-owner loop: commands and attempt messages race with the
    /// armed reconnect timer inside one `select!`.
    async fn run(mut self) {
        loop {
            tokio::select! {
                biased;
                cmd = self.cmd_rx.recv() => {
                    let Some(cmd) = cmd else { break };  // the handle dropped
                    self.handle_command(cmd);
                }
                msg = self.msgs_rx.recv() => {
                    let Some(msg) = msg else { break };
                    self.handle_message(msg);
                }
                () = sleep_to(self.reconnect_at), if self.reconnect_at.is_some() => {
                    self.reconnect_at = None;
                    self.connect_attempt();
                }
                () = sleep_to(self.refresh_at), if self.refresh_at.is_some() => {
                    self.refresh_registration();
                }
            }
        }
        if let Some(attempt) = self.attempt.take() {
            attempt.abort();
        }
    }

    /// A status transition pairs the TailDebug snapshot with the watch
    /// send: the snapshot lands FIRST (mutex release happens-before the
    /// send), so a subscriber that wakes on the change (the engine's
    /// forwarder, tests' wait_status-then-snapshot) always reads the new
    /// status already in place — the send-first order let a snapshot read
    /// land in the unwritten window (full-suite parallel smoke flake).
    fn set_status(&mut self, status: TailStatus) {
        {
            let mut dbg = self.debug.lock().unwrap_or_else(|e| e.into_inner());
            dbg.status = status.label().to_owned();
        }
        let _ = self.status_tx.send(status);
    }

    fn handle_command(&mut self, cmd: TailCommand) {
        match cmd {
            TailCommand::Connect { board, since } => {
                // Mobile connect(): bump the generation, cancel reconnects
                // + the old attempt, reset backoff/cursor/counters, then
                // open.
                self.supersede();
                self.closed = false;
                self.board = Some(board.clone());
                self.cursor = since;
                self.backoff_ms = INITIAL_BACKOFF_MS;
                self.refresh_at = None;
                // socketAttempt resets per connect (mobile parity: the
                // "no reconnect" probes read attempts within a gen).
                self.attempts = 0;
                {
                    let mut dbg = self.debug.lock().unwrap_or_else(|e| e.into_inner());
                    dbg.closed = false;
                    dbg.board = board.clone();
                    dbg.generation = self.generation;
                    dbg.attempts = 0;
                }
                self.connect_attempt();
            }
            TailCommand::Disconnect => {
                self.supersede();
                self.closed = true;
                self.board = None;
                self.cursor = None;
                self.refresh_at = None;
                {
                    let mut dbg = self.debug.lock().unwrap_or_else(|e| e.into_inner());
                    dbg.closed = true;
                    dbg.board.clear();
                    dbg.status = TailStatus::Disconnected.label().to_owned();
                }
            }
        }
    }

    /// Bump the generation + abort the live attempt (mobile:
    /// `oldJob?.cancel(); oldSocket?.cancel()`).
    fn supersede(&mut self) {
        self.generation += 1;
        self.reconnect_at = None;
        if let Some(attempt) = self.attempt.take() {
            attempt.abort();
        }
        let mut dbg = self.debug.lock().unwrap_or_else(|e| e.into_inner());
        dbg.generation = self.generation;
    }

    fn connect_attempt(&mut self) {
        if self.closed {
            return;
        }
        let Some(board) = self.board.clone() else {
            return;
        };
        self.attempts += 1;
        {
            let mut dbg = self.debug.lock().unwrap_or_else(|e| e.into_inner());
            dbg.attempts = self.attempts;
        }
        let attempt = tokio::spawn(attempt_task(
            self.generation,
            board,
            self.cursor,
            self.base_url.clone(),
            self.credential.clone(),
            self.msgs_tx.clone(),
            self.debug.clone(),
        ));
        self.attempt = Some(attempt);
    }

    fn handle_message(&mut self, msg: TailMessage) {
        match msg {
            TailMessage::Opened { generation } => {
                if generation != self.generation {
                    return;
                }
                self.backoff_ms = INITIAL_BACKOFF_MS;
                self.set_status(TailStatus::Connected);
                self.refresh_at = Some(Instant::now() + Duration::from_secs(TAIL_REFRESH_SECS));
            }
            TailMessage::Events {
                generation,
                envelope,
            } => {
                if generation != self.generation {
                    return;
                }
                // Advance the client cursor FIRST (mobile parity: the
                // dispatch decision runs after the cursor update).
                self.cursor = advance_tail_cursor(self.cursor, envelope.cursor);
                if !envelope.events.is_empty() {
                    let _ = self.events_tx.send(envelope);
                }
            }
            TailMessage::Closed { generation, code } => {
                if generation != self.generation {
                    return;
                }
                self.attempt = None;
                if code == Some(CLOSE_POLICY_VIOLATION) {
                    // Mobile BOARD_UNAVAILABLE: nothing about credentials,
                    // never reconnect into the same close — and no tail
                    // refresh either (the board is gone; only the engine's
                    // reconcile may select a new one).
                    self.refresh_at = None;
                    self.set_status(TailStatus::BoardUnavailable);
                    return;
                }
                self.reconnect_with_backoff();
            }
            TailMessage::Failed { generation } => {
                if generation != self.generation {
                    return;
                }
                self.attempt = None;
                self.reconnect_with_backoff();
            }
            TailMessage::AuthFailed { generation } => {
                if generation != self.generation {
                    return;
                }
                self.attempt = None;
                self.refresh_at = None;
                self.set_status(TailStatus::AuthFailed);
            }
        }
    }

    fn reconnect_with_backoff(&mut self) {
        let delay = self.backoff_ms.min(MAX_BACKOFF_MS);
        self.backoff_ms = self.backoff_ms.saturating_mul(2).min(MAX_BACKOFF_MS);
        self.set_status(TailStatus::Disconnected);
        self.refresh_at = None;
        self.reconnect_at = Some(Instant::now() + Duration::from_millis(delay));
    }

    /// The TAIL_REFRESH_SECS re-subscribe while Connected: abort the live
    /// attempt and re-dial the same board with the current cursor. Status
    /// intentionally NEVER leaves Connected across a refresh (the new dial
    /// re-asserts it via Opened; a deleted board answers its 1008 right
    /// after the 101 and flows into BoardUnavailable from there). The dial
    /// replays everything after `since` batched — the sub-millisecond abort
    /// window (frame parsed-but-not-yet-delivered) may replay one batch, an
    /// idempotent extra debounced reload, never a missed event.
    fn refresh_registration(&mut self) {
        self.refresh_at = None;
        if self.closed || self.attempt.is_none() {
            return;
        }
        if std::env::var("LIVE_TAIL_DEBUG").is_ok() {
            let board = self.board.clone().unwrap_or_default();
            eprintln!(
                "[tail] gen {} refresh-re-dial board={board}",
                self.generation
            );
        }
        self.supersede();
        self.connect_attempt();
    }
}

/// Mobile cursor advance (`maxOf(cursor ?: 0L, newCursor)`): a frame
/// without a cursor leaves the tail untouched; otherwise the max wins.
pub(crate) fn advance_tail_cursor(current: Option<i64>, incoming: Option<i64>) -> Option<i64> {
    match (current, incoming) {
        (_, None) => current,
        (None, Some(value)) => Some(value),
        (Some(current), Some(value)) => Some(current.max(value)),
    }
}

/// Idle when no reconnect is armed (the arm's `if` guard keeps the branch
/// from ever completing then); otherwise sleep until the deadline. A
/// `Duration::MAX` sleep is outside tokio's timer wheel, so the idle branch
/// sleeps one hour and simply never completes in that window.
async fn sleep_to(at: Option<Instant>) {
    match at {
        Some(at) => tokio::time::sleep_until(tokio::time::Instant::from_std(at)).await,
        None => tokio::time::sleep(Duration::from_secs(3_600)).await,
    }
}

/// One handshake attempt: acquire the credential, build the signed URL
/// (board + since extra params), dial, then pump frames until close/fail.
/// Everything reports generation-tagged; the client task filters stale.
async fn attempt_task(
    generation: u64,
    board: String,
    cursor: Option<i64>,
    base_url: String,
    credential: Arc<dyn CredentialSource>,
    msgs: tio_mpsc::UnboundedSender<TailMessage>,
    debug: Arc<Mutex<TailDebug>>,
) {
    // Per-attempt credential acquisition (mobile mints inside openSocket;
    // T5 re-acquisition discipline). AuthExpired/Rejected acquire failures
    // stop (mobile mint failure → AUTH_FAILED); transient failures retry
    // with backoff via the Failed path.
    let dbg_on = std::env::var("LIVE_TAIL_DEBUG").is_ok();
    let credential = match credential.acquire(generation).await {
        Ok(credential) => {
            if dbg_on {
                eprintln!(
                    "[tail] gen {generation} acquired ({} chars)",
                    credential.value.len()
                );
            }
            credential
        }
        Err(CredentialError::Transient(err) | CredentialError::ServerNotReady(err)) => {
            if dbg_on {
                eprintln!("[tail] gen {generation} acquire transient: {err}");
            }
            let _ = msgs.send(TailMessage::Failed { generation });
            return;
        }
        Err(err) => {
            if dbg_on {
                eprintln!("[tail] gen {generation} acquire auth-failed: {err}");
            }
            let _ = msgs.send(TailMessage::AuthFailed { generation });
            return;
        }
    };
    // Handshake URL: events path + auth param + board + since (mobile
    // `endpoint.webSocketUrl(path, authParameter, credential, extraParams)`;
    // `since` omitted entirely when the cursor is absent).
    let url = build_ws_url_with_params(
        &base_url,
        KANBAN_EVENTS_PATH,
        credential.param,
        &credential.value,
        &[
            ("board", Some(board.clone())),
            ("since", cursor.map(|c| c.to_string())),
        ],
    );
    if dbg_on {
        let shown = match url.as_ref() {
            Ok(u) => u.as_str().split('?').next().unwrap_or_default().to_owned(),
            Err(_) => "<build error>".to_owned(),
        };
        eprintln!("[tail] gen {generation} url={shown}");
    }
    {
        let mut dbg = debug.lock().unwrap_or_else(|e| e.into_inner());
        dbg.last_handshake = Some((board, cursor));
    }
    let mut stream = match url {
        Ok(url) => match tokio_tungstenite::connect_async(url.as_str()).await {
            Ok((stream, _response)) => {
                if dbg_on {
                    eprintln!("[tail] gen {generation} opened");
                }
                stream
            }
            Err(WsError::Http(response)) => {
                let status = response.status().as_u16();
                if dbg_on {
                    eprintln!("[tail] gen {generation} handshake http {status}");
                }
                if status == 401 || status == 403 {
                    // T5/mobile: handshake 401(3) is terminal auth.
                    let _ = msgs.send(TailMessage::AuthFailed { generation });
                } else {
                    let _ = msgs.send(TailMessage::Failed { generation });
                }
                return;
            }
            Err(err) => {
                if dbg_on {
                    eprintln!("[tail] gen {generation} connect error: {err}");
                }
                let _ = msgs.send(TailMessage::Failed { generation });
                return;
            }
        },
        Err(err) => {
            if dbg_on {
                eprintln!("[tail] gen {generation} url build error: {err}");
            }
            let _ = msgs.send(TailMessage::Failed { generation });
            return;
        }
    };
    let _ = msgs.send(TailMessage::Opened { generation });

    // Frame pump: text frames parse through E2.1's tolerant reader
    // (invalid → ignored); a Close frame is acked then reported with its
    // code so the client task applies the 1008 rule.
    loop {
        match stream.next().await {
            Some(Ok(Message::Text(text))) => {
                if let Some(envelope) = parse_kanban_events_frame(&text) {
                    let _ = msgs.send(TailMessage::Events {
                        generation,
                        envelope,
                    });
                }
            }
            Some(Ok(Message::Close(frame))) => {
                // Ack the close like mobile onClosing → webSocket.close().
                // CloseFrame's code is a CloseCode (0.28) — u16::from.
                let code = frame.as_ref().map(|f| u16::from(f.code));
                if dbg_on {
                    eprintln!("[tail] gen {generation} server close code={code:?}");
                }
                let _ = stream.send(Message::Close(frame)).await;
                let _ = msgs.send(TailMessage::Closed { generation, code });
                return;
            }
            Some(Ok(_)) => {}
            Some(Err(err)) => {
                if dbg_on {
                    eprintln!("[tail] gen {generation} pump error: {err}");
                }
                let _ = msgs.send(TailMessage::Failed { generation });
                return;
            }
            None => {
                if dbg_on {
                    eprintln!("[tail] gen {generation} pump eof");
                }
                let _ = msgs.send(TailMessage::Failed { generation });
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hermes_proto::ws::{CallbackSource, Credential, StaticTokenSource};
    use serde_json::json;
    use tokio::net::TcpListener;
    use tokio_tungstenite::tungstenite::handshake::server::{Request, Response};
    use tokio_tungstenite::tungstenite::protocol::CloseFrame;
    use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;

    type WsServer = tokio_tungstenite::WebSocketStream<tokio::net::TcpStream>;
    type UriHolder = Arc<Mutex<Option<String>>>;

    async fn bind_gateway() -> (TcpListener, String) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        (listener, base)
    }

    // Accept one upgrade AND capture its request URI (the wire shape under
    // test: events path + auth param + board/since pairs).
    // accept_hdr_async's callback returns `Result<Response, ErrorResponse>`
    // whose Err variant is oversized — the allow rides the helper fn (one
    // test-only workaround, no production call site).
    #[allow(
        clippy::result_large_err,
        reason = "accept_hdr_async's ErrorResponse is oversized; test helper only"
    )]
    async fn accept_capture(listener: &TcpListener, uri: UriHolder) -> WsServer {
        let (tcp, _) = listener.accept().await.expect("client connected");
        let holder = uri;
        tokio_tungstenite::accept_hdr_async(tcp, move |request: &Request, response: Response| {
            *holder.lock().unwrap() = Some(request.uri().to_string());
            Ok(response)
        })
        .await
        .expect("ws upgrade succeeded")
    }

    fn uri_of(holder: &UriHolder) -> String {
        holder
            .lock()
            .unwrap()
            .clone()
            .expect("handshake URI captured")
    }

    async fn wait_status(rx: &mut tokio::sync::watch::Receiver<TailStatus>, want: TailStatus) {
        let mut deadline = 50;
        loop {
            if *rx.borrow() == want {
                return;
            }
            rx.changed().await.expect("status watch stays alive");
            deadline -= 1;
            assert!(deadline > 0, "status {want:?} never arrived");
        }
    }

    async fn push(stream: &mut WsServer, value: serde_json::Value) {
        let text = Message::Text(value.to_string().into());
        stream.send(text).await.expect("push");
    }

    #[test]
    fn advance_tail_cursor_takes_the_max() {
        assert_eq!(advance_tail_cursor(None, Some(5)), Some(5));
        assert_eq!(advance_tail_cursor(Some(5), Some(3)), Some(5));
        assert_eq!(advance_tail_cursor(Some(3), Some(5)), Some(5));
        assert_eq!(advance_tail_cursor(Some(9), None), Some(9));
        assert_eq!(advance_tail_cursor(None, None), None);
    }

    #[test]
    fn batch_arrives_and_1008_stops_without_reconnecting() {
        let rt = tokio::runtime::Runtime::new().expect("test runtime");
        rt.block_on(async {
            let (listener, base) = bind_gateway().await;
            let debug = Arc::new(Mutex::new(TailDebug::default()));
            let client = EventsClient::spawn_with_debug(
                base,
                Arc::new(StaticTokenSource::new("tok0")) as Arc<dyn CredentialSource>,
                debug.clone(),
            );
            let mut status_rx = client.subscribe_status();
            let mut events = client.subscribe_events();
            let uri: UriHolder = Arc::new(Mutex::new(None));

            client.connect("b1", Some(3));
            let mut stream = accept_capture(&listener, uri).await;
            push(
                &mut stream,
                json!({"events": [{"id": 7, "kind": "task.updated"}], "cursor": 7}),
            )
            .await;
            stream
                .send(Message::Close(Some(CloseFrame {
                    code: CloseCode::Reserved(CLOSE_POLICY_VIOLATION),
                    reason: "board archived".into(),
                })))
                .await
                .unwrap();

            let envelope = events.recv().await.expect("the batch arrives");
            assert_eq!(envelope.events.len(), 1);
            assert_eq!(envelope.events[0].id, 7);
            wait_status(&mut status_rx, TailStatus::BoardUnavailable).await;
            {
                let dbg = debug.lock().unwrap_or_else(|e| e.into_inner()).clone();
                assert_eq!(dbg.attempts, 1);
                assert_eq!(
                    dbg.last_handshake,
                    Some(("b1".to_owned(), Some(3))),
                    "the handshake carried board + since cursor"
                );
                assert_eq!(dbg.status, "board unavailable");
            }
            // Past the first backoff window the server STILL gets no second
            // client: 1008 never reconnects (an accept timeout is the probe).
            tokio::time::timeout(Duration::from_millis(1_800), listener.accept())
                .await
                .expect_err("no reconnect after the 1008 close");
            // A plain disconnect still works through the stopped state —
            // handled asynchronously, so poll for the flag.
            client.disconnect();
            let mut waited = 0;
            while !debug.lock().unwrap_or_else(|e| e.into_inner()).closed {
                tokio::time::sleep(Duration::from_millis(20)).await;
                waited += 1;
                assert!(waited < 50, "the disconnect flag never landed");
            }
        });
    }

    #[test]
    fn reconnect_resumes_with_the_advanced_cursor() {
        let rt = tokio::runtime::Runtime::new().expect("test runtime");
        rt.block_on(async {
            let (listener, base) = bind_gateway().await;
            let client = EventsClient::spawn_with_debug(
                base,
                Arc::new(StaticTokenSource::new("tok0")) as Arc<dyn CredentialSource>,
                Arc::new(Mutex::new(TailDebug::default())),
            );
            let first_uri = Arc::new(Mutex::new(None));
            let second_uri = Arc::new(Mutex::new(None));

            client.connect("b7", Some(3));
            // Socket 1: replay cursor 9, then drop hard (a non-1008 close →
            // reconnect after the client's 1 s backoff).
            let mut stream = accept_capture(&listener, first_uri.clone()).await;
            push(
                &mut stream,
                json!({"events": [{"id": 9, "kind": "k"}], "cursor": 9}),
            )
            .await;
            drop(stream);
            // Socket 2: the reconnect handshake — the resumed cursor.
            let mut stream2 = accept_capture(&listener, second_uri.clone()).await;
            let _ = &mut stream2;

            let first = uri_of(&first_uri);
            let second = uri_of(&second_uri);
            assert!(
                first.contains("board=b7") && first.contains("since=3"),
                "the first handshake carried board=b7&since=3: {first}"
            );
            assert!(
                second.contains("board=b7"),
                "board pinned on reconnect: {second}"
            );
            assert!(
                second.contains("since=9"),
                "the reconnect resumes with the ADVANCED cursor: {second}"
            );
            client.disconnect();
        });
    }

    #[test]
    fn failed_credentials_surface_authfailed_with_no_reconnect() {
        let rt = tokio::runtime::Runtime::new().expect("test runtime");
        rt.block_on(async {
            let (listener, base) = bind_gateway().await;
            let client = EventsClient::spawn_with_debug(
                base,
                Arc::new(CallbackSource::new(move |_| {
                    Box::pin(async {
                        Err::<Credential, CredentialError>(CredentialError::AuthExpired(
                            "stale".into(),
                        ))
                    })
                })) as Arc<dyn CredentialSource>,
                Arc::new(Mutex::new(TailDebug::default())),
            );
            let mut status_rx = client.subscribe_status();
            client.connect("b1", Some(1));
            wait_status(&mut status_rx, TailStatus::AuthFailed).await;
            // No reconnect loop ever fires; the status stays terminal.
            tokio::time::sleep(Duration::from_millis(1_400)).await;
            assert_eq!(*status_rx.borrow(), TailStatus::AuthFailed);
            assert!(
                tokio::time::timeout(Duration::from_millis(400), listener.accept())
                    .await
                    .is_err(),
                "a failing credential never dials the socket"
            );
            client.disconnect();
        });
    }
}
