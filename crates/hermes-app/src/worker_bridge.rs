//! Read-only worker view bridge (card t_d9c20e3c): the `WorkerView` QObject.
//!
//! Engine work runs on a small tokio runtime owned here: one watch task per
//! open, polling `session.events.since` about once a second and sending a
//! cumulative snapshot to the GUI thread. The GUI drains snapshots from a
//! timer (`pumpWorker`), as the chat bridge does. Closing aborts the task and
//! drops its socket. The viewer calls only [`crate::worker_view::WATCH_METHODS`].

use core::pin::Pin;
use cxx_qt::CxxQtType;
use cxx_qt_lib::{QString, QStringList};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use hermes_proto::params::SessionEventsSinceResult;
use hermes_proto::ws::{ConnectionStatus, WsClient};
use serde_json::json;
use tokio::runtime::Runtime;

use crate::chat::RowView;
use crate::worker_view::{self, POLL_INTERVAL_MS, WATCH_METHODS, WorkerWatch};

/// Per-call RPC timeout for the watch reads.
const CALL_TIMEOUT: Duration = Duration::from_secs(10);
/// How long a fresh socket may take to reach Connected.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);

/// One cumulative view of the watched worker, sent to the GUI thread.
#[derive(Debug, Clone)]
pub struct WorkerSnapshot {
    pub generation: u64,
    pub rows: Vec<RowView>,
    pub turning: bool,
    pub status: String,
}

/// Drops the socket when the watch task ends, aborted or finished.
struct SocketGuard(WsClient);

impl Drop for SocketGuard {
    fn drop(&mut self) {
        self.0.disconnect(true);
    }
}

#[cxx_qt::bridge]
pub mod qobject {
    unsafe extern "C++" {
        include!("cxx-qt-lib/qstring.h");
        /// A Qt Core UTF-16 string.
        type QString = cxx_qt_lib::QString;
        include!("cxx-qt-lib/qstringlist.h");
        /// A Qt Core list of strings (the parallel row vectors).
        type QStringList = cxx_qt_lib::QStringList;
    }

    extern "RustQt" {
        /// Read-only watch of one kanban worker session. Same parallel row
        /// vectors as the chat bridge, so ChatTranscript renders it unchanged.
        #[qobject]
        #[qml_element]
        #[qproperty(bool, watching, READ, NOTIFY = worker_changed)]
        #[qproperty(QString, session_id, cxx_name = "sessionId", READ, NOTIFY = worker_changed)]
        #[qproperty(QString, status, READ, NOTIFY = worker_changed)]
        #[qproperty(bool, turning, READ, NOTIFY = worker_changed)]
        #[qproperty(QStringList, row_ids, cxx_name = "rowIds", READ, NOTIFY = worker_changed)]
        #[qproperty(QStringList, row_kinds, cxx_name = "rowKinds", READ, NOTIFY = worker_changed)]
        #[qproperty(QStringList, row_texts, cxx_name = "rowTexts", READ, NOTIFY = worker_changed)]
        #[qproperty(
            QStringList,
            row_code_blocks,
            cxx_name = "rowCodeBlocks",
            READ,
            NOTIFY = worker_changed
        )]
        #[qproperty(QStringList, row_raws, cxx_name = "rowRaws", READ, NOTIFY = worker_changed)]
        #[qproperty(QStringList, row_times, cxx_name = "rowTimes", READ, NOTIFY = worker_changed)]
        #[qproperty(
            QStringList,
            row_reasonings,
            cxx_name = "rowReasonings",
            READ,
            NOTIFY = worker_changed
        )]
        #[qproperty(
            QStringList,
            row_image_paths,
            cxx_name = "rowImagePaths",
            READ,
            NOTIFY = worker_changed
        )]
        #[qproperty(QStringList, row_details, cxx_name = "rowDetails", READ, NOTIFY = worker_changed)]
        #[qproperty(
            QStringList,
            row_terminals,
            cxx_name = "rowTerminals",
            READ,
            NOTIFY = worker_changed
        )]
        #[qproperty(QStringList, row_media, cxx_name = "rowMedia", READ, NOTIFY = worker_changed)]
        #[qproperty(
            QStringList,
            row_statuses,
            cxx_name = "rowStatuses",
            READ,
            NOTIFY = worker_changed
        )]
        type WorkerView = super::WorkerRust;

        /// Shared property-change notification for every property above.
        #[qsignal]
        #[cxx_name = "workerChanged"]
        fn worker_changed(self: Pin<&mut Self>);

        /// Start watching `sessionId` (the run's owner_admitted session).
        /// Replaces any watch already open.
        #[qinvokable]
        fn open(self: Pin<&mut Self>, session_id: &QString);

        /// Stop watching: aborts the poll task and drops its socket.
        #[qinvokable]
        fn close(self: Pin<&mut Self>);

        /// Snapshot pump: applies the newest snapshot of the open watch.
        #[qinvokable]
        #[cxx_name = "pumpWorker"]
        fn pump_worker(self: Pin<&mut Self>);

    }
}

/// Rust state behind the `WorkerView` QObject.
pub struct WorkerRust {
    watching: bool,
    session_id: QString,
    status: QString,
    turning: bool,
    row_ids: QStringList,
    row_kinds: QStringList,
    row_texts: QStringList,
    row_code_blocks: QStringList,
    row_raws: QStringList,
    row_times: QStringList,
    row_reasonings: QStringList,
    row_image_paths: QStringList,
    row_details: QStringList,
    row_terminals: QStringList,
    row_media: QStringList,
    row_statuses: QStringList,
    engine: WatchEngine,
}

impl Default for WorkerRust {
    fn default() -> Self {
        Self {
            watching: false,
            session_id: QString::default(),
            status: QString::default(),
            turning: false,
            row_ids: QStringList::default(),
            row_kinds: QStringList::default(),
            row_texts: QStringList::default(),
            row_code_blocks: QStringList::default(),
            row_raws: QStringList::default(),
            row_times: QStringList::default(),
            row_reasonings: QStringList::default(),
            row_image_paths: QStringList::default(),
            row_details: QStringList::default(),
            row_terminals: QStringList::default(),
            row_media: QStringList::default(),
            row_statuses: QStringList::default(),
            engine: WatchEngine::new(),
        }
    }
}

/// Owns the runtime, the snapshot channel and the open watch task.
pub struct WatchEngine {
    runtime: Option<Runtime>,
    tx: mpsc::Sender<WorkerSnapshot>,
    rx: Arc<Mutex<mpsc::Receiver<WorkerSnapshot>>>,
    generation: u64,
    task: Option<tokio::task::JoinHandle<()>>,
    fixture: bool,
}

impl WatchEngine {
    fn new() -> Self {
        let (tx, rx) = mpsc::channel();
        WatchEngine {
            runtime: None,
            tx,
            rx: Arc::new(Mutex::new(rx)),
            generation: 0,
            task: None,
            // `open` of an `fx-` session replays the canned worker run instead of
            // dialing a gateway (the smoke and screenshot harness only).
            fixture: std::env::args().any(|arg| {
                matches!(
                    arg.as_str(),
                    "--kanbansmoke" | "--screenshot" | "--chatsmoke"
                )
            }),
        }
    }

    fn open(&mut self, session_id: &str) -> u64 {
        self.close();
        self.generation += 1;
        let generation = self.generation;
        let runtime = self
            .runtime
            .get_or_insert_with(|| Runtime::new().expect("tokio runtime for the worker view"));
        let tx = self.tx.clone();
        let sid = session_id.to_owned();
        let fixture = self.fixture && sid.starts_with("fx-");
        self.task = Some(runtime.spawn(async move {
            if fixture {
                run_fixture(generation, sid, tx).await;
            } else {
                run_watch(generation, sid, tx).await;
            }
        }));
        generation
    }

    fn close(&mut self) {
        // A new generation makes any snapshot still in the channel stale.
        self.generation += 1;
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

fn send(tx: &mpsc::Sender<WorkerSnapshot>, generation: u64, watch: &WorkerWatch, status: &str) {
    let _ = tx.send(WorkerSnapshot {
        generation,
        rows: watch.rows().to_vec(),
        turning: watch.turning(),
        status: status.to_owned(),
    });
}

/// Fixture watch: the canned history, then one event batch per poll.
async fn run_fixture(generation: u64, session_id: String, tx: mpsc::Sender<WorkerSnapshot>) {
    let mut watch = WorkerWatch::new(&session_id);
    watch.load_history(&worker_view::fixture_history(&session_id));
    send(&tx, generation, &watch, "Connecting");
    let mut batches = worker_view::fixture_batches().into_iter();
    let mut ticker = tokio::time::interval(Duration::from_millis(POLL_INTERVAL_MS));
    loop {
        ticker.tick().await;
        match batches.next() {
            Some(batch) => {
                watch.apply_events(&batch);
                send(&tx, generation, &watch, "Live");
            }
            None => send(&tx, generation, &watch, "Live"),
        }
    }
}

/// Real watch: own socket, `session.history` once, then
/// `session.events.since` every [`POLL_INTERVAL_MS`].
async fn run_watch(generation: u64, session_id: String, tx: mpsc::Sender<WorkerSnapshot>) {
    let mut watch = WorkerWatch::new(&session_id);
    send(&tx, generation, &watch, "Connecting");
    let (config, credential) = match crate::chat_engine::selected_watch_wire() {
        Ok(wire) => wire,
        Err(error) => return send(&tx, generation, &watch, &format!("Error: {error}")),
    };
    let ws = SocketGuard(WsClient::spawn_boxed(config, credential));
    ws.0.connect();
    if !wait_connected(&ws.0).await {
        return send(&tx, generation, &watch, "Error: gateway not connected");
    }
    if let Err(error) = load_history(&ws.0, &mut watch, &session_id).await {
        return send(&tx, generation, &watch, &format!("Error: {error}"));
    }
    // The first events call only sets the watermark: the history already
    // holds everything before it, and replaying the buffer would duplicate rows.
    match watch_call(&ws.0, "session.events.since", watch.poll_params()).await {
        Ok(value) => {
            watch.accept_batch(&worker_view::decode_batch(value));
        }
        Err(error) => return send(&tx, generation, &watch, &format!("Error: {error}")),
    }
    send(&tx, generation, &watch, "Live");
    let mut ticker = tokio::time::interval(Duration::from_millis(POLL_INTERVAL_MS));
    loop {
        ticker.tick().await;
        let raw = watch_call(&ws.0, "session.events.since", watch.poll_params()).await;
        match raw {
            Ok(value) => {
                let batch: SessionEventsSinceResult = worker_view::decode_batch(value);
                let events = batch.events.clone().unwrap_or_default();
                if watch.accept_batch(&batch) {
                    if let Err(error) = load_history(&ws.0, &mut watch, &session_id).await {
                        send(&tx, generation, &watch, &format!("Error: {error}"));
                    }
                } else {
                    watch.apply_events(&events);
                }
                send(&tx, generation, &watch, "Live");
            }
            Err(error) => send(&tx, generation, &watch, &format!("Error: {error}")),
        }
    }
}

async fn wait_connected(ws: &WsClient) -> bool {
    let mut status = ws.subscribe_status();
    let deadline = tokio::time::sleep(CONNECT_TIMEOUT);
    tokio::pin!(deadline);
    loop {
        if *status.borrow() == ConnectionStatus::Connected {
            return true;
        }
        tokio::select! {
            changed = status.changed() => {
                if changed.is_err() {
                    return false;
                }
            }
            () = &mut deadline => return false,
        }
    }
}

/// The viewer's only gateway call: refuses any method outside
/// [`WATCH_METHODS`] before it reaches the socket.
async fn watch_call(
    ws: &WsClient,
    method: &str,
    params: serde_json::Value,
) -> Result<serde_json::Value, String> {
    if !WATCH_METHODS.contains(&method) {
        return Err(format!("{method} is not a read-only watch method"));
    }
    ws.call_with_timeout(method, params, CALL_TIMEOUT)
        .await
        .map_err(|e| e.to_string())
}

async fn load_history(
    ws: &WsClient,
    watch: &mut WorkerWatch,
    session_id: &str,
) -> Result<(), String> {
    let value = watch_call(ws, "session.history", json!({"session_id": session_id})).await?;
    let messages = value
        .get("messages")
        .and_then(|m| m.as_array())
        .cloned()
        .unwrap_or_default();
    watch.load_history(&messages);
    Ok(())
}

impl qobject::WorkerView {
    /// Start watching `sessionId`.
    pub fn open(mut self: Pin<&mut Self>, session_id: &QString) {
        let sid = session_id.to_string();
        if sid.trim().is_empty() {
            return;
        }
        self.as_mut().rust_set(|rust| {
            rust.engine.open(&sid);
            rust.watching = true;
            rust.session_id = QString::from(sid.as_str());
            rust.status = QString::from("Connecting");
            rust.turning = false;
            clear_rows(rust);
        });
    }

    /// Stop watching and clear the view.
    pub fn close(mut self: Pin<&mut Self>) {
        self.as_mut().rust_set(|rust| {
            rust.engine.close();
            rust.watching = false;
            rust.status = QString::default();
            rust.turning = false;
            rust.session_id = QString::default();
            clear_rows(rust);
        });
    }

    /// Apply the newest snapshot of the open watch (stale generations drop).
    pub fn pump_worker(mut self: Pin<&mut Self>) {
        let newest = {
            let rx = self.as_ref().rust().engine.rx.clone();
            let guard = rx.lock().expect("worker view receiver mutex poisoned");
            let mut last = None;
            while let Ok(snapshot) = guard.try_recv() {
                last = Some(snapshot);
            }
            last
        };
        let Some(snapshot) = newest else {
            return;
        };
        self.as_mut().rust_set(|rust| {
            if snapshot.generation != rust.engine.generation {
                return;
            }
            rust.status = QString::from(snapshot.status.as_str());
            rust.turning = snapshot.turning;
            set_rows(rust, &snapshot.rows);
        });
    }
}

impl qobject::WorkerView {
    /// Mutate the Rust state through the pinned wrapper in one borrow.
    fn rust_set(mut self: Pin<&mut Self>, f: impl FnOnce(&mut WorkerRust)) {
        f(self.as_mut().rust_mut().get_mut());
        self.worker_changed();
    }
}

fn clear_rows(rust: &mut WorkerRust) {
    set_rows(rust, &[]);
}

/// Parallel row vectors, the same shape as the chat bridge publishes.
fn set_rows(rust: &mut WorkerRust, rows: &[RowView]) {
    rust.row_ids = qsl(rows.iter().map(|r| r.id.clone()));
    rust.row_kinds = qsl(rows.iter().map(|r| r.kind.to_owned()));
    rust.row_texts = qsl(rows.iter().map(|r| r.text.clone()));
    rust.row_code_blocks = qsl(rows
        .iter()
        .map(|r| serde_json::to_string(&r.code_blocks).unwrap_or_else(|_| "[]".to_owned())));
    rust.row_statuses = qsl(rows.iter().map(|r| r.status.to_owned()));
    rust.row_raws = qsl(rows.iter().map(|r| r.raw.clone()));
    rust.row_times = qsl(rows.iter().map(|r| r.timestamp.to_string()));
    rust.row_reasonings = qsl(rows.iter().map(|r| r.reasoning.clone()));
    rust.row_image_paths = qsl(rows.iter().map(|r| r.image_path.clone()));
    rust.row_details = qsl(rows.iter().map(|r| r.detail.clone()));
    rust.row_terminals = qsl(rows
        .iter()
        .map(|r| r.terminal.as_ref().map(|t| t.to_json()).unwrap_or_default()));
    // Worker transcripts show no MEDIA chips: the file URLs need the
    // profile's media auth, which the viewer does not carry.
    rust.row_media = qsl(rows.iter().map(|_| "[]".to_owned()));
}

fn qsl(items: impl IntoIterator<Item = String>) -> QStringList {
    items.into_iter().map(QString::from).collect()
}
