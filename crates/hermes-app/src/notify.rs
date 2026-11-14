//! Desktop notifications for background events (card Q8).
//!
//! Three things fire a freedesktop notification while the window is NOT
//! active: a chat turn completes, a chat turn fails, and a kanban task on the
//! selected board transitions to `blocked` with `needs_input`.
//!
//! The decision logic is pure ([`decide`], [`RateLimiter`], [`plain_excerpt`])
//! and takes its clock and window state explicitly, so it is unit-tested with
//! no D-Bus. [`notify`] is the only effectful entry point: it consults the
//! process-wide [`gate`] (window activity + the persisted setting), and hands
//! the message to a detached thread so the GUI thread never waits on the bus.
//! With no session bus (the container, headless CI) the send fails and is
//! logged at debug level only.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use pulldown_cmark::{Event, Parser, TagEnd};

/// Max characters of the reply shown in the notification body.
pub const EXCERPT_CHARS: usize = 120;

/// At most one notification per key within this window.
pub const RATE_WINDOW: Duration = Duration::from_secs(5);

/// Notification app name and icon (the freedesktop app id).
const APP_NAME: &str = "Hermarchy";
const APP_ICON: &str = "click.mmb2.hermarchy";

/// A background event that may warrant a notification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Notice {
    /// A chat turn completed; `text` is the reply (markdown).
    TurnDone {
        session_key: String,
        title: String,
        text: String,
    },
    /// A chat turn failed; `message` is the gateway error text.
    TurnError {
        session_key: String,
        title: String,
        message: String,
    },
    /// A kanban task on the selected board needs input. `task_id` is the
    /// card a click opens (Q8c); empty when the event carried none.
    KanbanBlocked {
        board: String,
        title: String,
        task_id: String,
    },
    /// Card #1598: a kanban task on the selected board finished. Gated by the
    /// Kanban alerts switch (#1657), not by the chat/approval switch.
    KanbanCompleted {
        board: String,
        title: String,
        task_id: String,
    },
    /// Q10: a dangerous command waits for an approval (the window is not
    /// active). `command` is the redacted command, empty when omitted.
    ApprovalNeeded {
        session_key: String,
        command: String,
    },
    /// Card Q10b: a batch clarify (`count` questions) waits for answers.
    ClarifyNeeded { session_key: String, count: usize },
}

impl Notice {
    /// Card Q8c: where a click on this notice leads.
    pub fn target(&self) -> Target {
        match self {
            Notice::TurnDone { session_key, .. }
            | Notice::TurnError { session_key, .. }
            | Notice::ApprovalNeeded { session_key, .. }
            | Notice::ClarifyNeeded { session_key, .. } => chat_target(session_key),
            Notice::KanbanBlocked { board, task_id, .. }
            | Notice::KanbanCompleted { board, task_id, .. } => {
                if task_id.is_empty() {
                    Target::Window
                } else {
                    Target::Kanban {
                        board: board.clone(),
                        task_id: task_id.clone(),
                    }
                }
            }
        }
    }

    /// The rate-limit key: one notification per session (chat) or board
    /// (kanban) per [`RATE_WINDOW`].
    pub fn rate_key(&self) -> String {
        match self {
            Notice::TurnDone { session_key, .. } | Notice::TurnError { session_key, .. } => {
                format!("chat:{session_key}")
            }
            Notice::KanbanBlocked { board, .. } => format!("kanban:{board}"),
            Notice::KanbanCompleted { board, task_id, .. } => {
                format!("kanban-done:{board}:{task_id}")
            }
            Notice::ApprovalNeeded { session_key, .. } => format!("approval:{session_key}"),
            Notice::ClarifyNeeded { session_key, .. } => format!("clarify:{session_key}"),
        }
    }
}

/// What the desktop shows: a summary line and a plain-text body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    pub summary: String,
    pub body: String,
}

/// Card Q8c: where a click on a notification goes. The shell raises the
/// window for every target; the target decides what else opens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// No routable id (for example a chat that has no stored session yet):
    /// the click only raises the window.
    Window,
    /// Open this stored chat session.
    Chat { session_key: String },
    /// Select this kanban board and open this task's detail.
    Kanban { board: String, task_id: String },
}

fn chat_target(session_key: &str) -> Target {
    if session_key.is_empty() {
        Target::Window
    } else {
        Target::Chat {
            session_key: session_key.to_owned(),
        }
    }
}

/// The freedesktop action a click on the notification body reports.
pub const DEFAULT_ACTION: &str = "default";

/// Pure routing: the target a notification action leads to. Only the
/// default (body) action routes; any other action id routes nowhere.
pub fn action_target(action: &str, target: &Target) -> Option<Target> {
    (action == DEFAULT_ACTION).then(|| target.clone())
}

/// One mpsc pair from the notifier threads to the GUI-thread pump. Same
/// shape as `window_alert::Channel`.
#[derive(Debug)]
pub struct Activations {
    tx: Mutex<Sender<Target>>,
    rx: Mutex<Receiver<Target>>,
}

impl Activations {
    pub fn new() -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            tx: Mutex::new(tx),
            rx: Mutex::new(rx),
        }
    }

    pub fn request(&self, target: Target) {
        if let Ok(tx) = self.tx.lock() {
            // Only fails after shutdown, when the receiver is gone.
            let _ = tx.send(target);
        }
    }

    /// Queued targets in arrival order; they are consumed.
    pub fn take(&self) -> Vec<Target> {
        let Ok(rx) = self.rx.lock() else {
            return Vec::new();
        };
        rx.try_iter().collect()
    }
}

impl Default for Activations {
    fn default() -> Self {
        Self::new()
    }
}

fn activations() -> &'static Activations {
    static ACTIVATIONS: OnceLock<Activations> = OnceLock::new();
    ACTIVATIONS.get_or_init(Activations::new)
}

/// GUI thread only: the activated targets since the last call (the shell
/// pump routes them).
pub fn take_activations() -> Vec<Target> {
    activations().take()
}

/// Fixed-window per-key rate limiter. Suppressed notices are dropped, not
/// queued: a later notice for the same key is the one that counts.
#[derive(Debug, Default)]
pub struct RateLimiter {
    last: HashMap<String, Instant>,
}

impl RateLimiter {
    /// `true` (and records `now`) when `key` has not notified within the window.
    pub fn allow(&mut self, key: &str, now: Instant) -> bool {
        if let Some(prev) = self.last.get(key)
            && now.saturating_duration_since(*prev) < RATE_WINDOW
        {
            return false;
        }
        self.last.insert(key.to_owned(), now);
        true
    }
}

/// Strip markdown to plain text and cut it to [`EXCERPT_CHARS`] characters
/// (an ellipsis marks a cut). Code spans and blocks keep their text; HTML,
/// images' alt text is kept as text, links keep their label. Whitespace runs
/// collapse to single spaces.
pub fn plain_excerpt(markdown: &str) -> String {
    plain_excerpt_with(markdown, EXCERPT_CHARS)
}

fn plain_excerpt_with(markdown: &str, limit: usize) -> String {
    let mut plain = String::new();
    for event in Parser::new(markdown) {
        match event {
            Event::Text(text) | Event::Code(text) => plain.push_str(&text),
            Event::SoftBreak | Event::HardBreak => plain.push(' '),
            // A block boundary separates words that would otherwise fuse.
            Event::End(
                TagEnd::Paragraph
                | TagEnd::Heading(_)
                | TagEnd::Item
                | TagEnd::CodeBlock
                | TagEnd::BlockQuote(_)
                | TagEnd::TableCell,
            ) => plain.push(' '),
            _ => {}
        }
    }
    let collapsed = plain.split_whitespace().collect::<Vec<_>>().join(" ");
    truncate_chars(&collapsed, limit)
}

/// Keep the first `limit` characters; append `…` when anything was cut.
fn truncate_chars(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(limit.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// Pure decision: `Some(message)` when the notice should be shown now.
///
/// * the window must be inactive (`window_active == false`);
/// * the user setting must be on;
/// * the rate limiter must allow the notice's key (this records the send).
pub fn decide(
    notice: &Notice,
    window_active: bool,
    enabled: bool,
    limiter: &mut RateLimiter,
    now: Instant,
) -> Option<Message> {
    if window_active || !enabled {
        return None;
    }
    let message = match notice {
        Notice::TurnDone { title, text, .. } => Message {
            summary: summary_for(title),
            body: plain_excerpt(text),
        },
        Notice::TurnError { title, message, .. } => Message {
            summary: summary_for(title),
            body: truncate_chars(&format!("Error: {}", plain_excerpt(message)), EXCERPT_CHARS),
        },
        Notice::KanbanBlocked { title, .. } => Message {
            summary: format!("Kanban: {title} needs input"),
            body: String::new(),
        },
        Notice::KanbanCompleted { title, .. } => Message {
            summary: format!("Kanban: {title} done"),
            body: String::new(),
        },
        // Q10: the summary is the fixed copy the owner asked for; the body
        // is the command itself (not markdown: whitespace collapsed, cut).
        Notice::ClarifyNeeded { count, .. } => Message {
            summary: format!("Hermes has {count} questions"),
            body: "Answer them in the chat.".to_owned(),
        },
        Notice::ApprovalNeeded { command, .. } => Message {
            summary: "Hermes needs approval".to_owned(),
            body: truncate_chars(
                &command.split_whitespace().collect::<Vec<_>>().join(" "),
                EXCERPT_CHARS,
            ),
        },
    };
    limiter.allow(&notice.rate_key(), now).then_some(message)
}

fn summary_for(title: &str) -> String {
    let title = title.trim();
    if title.is_empty() {
        "Hermes — Chat".to_owned()
    } else {
        format!("Hermes — {title}")
    }
}

/// Process-wide inputs the effectful path reads: whether the window is
/// active, the persisted setting, and the rate limiter state.
#[derive(Debug)]
pub struct Gate {
    window_active: AtomicBool,
    enabled: AtomicBool,
    kanban_enabled: AtomicBool,
    limiter: Mutex<RateLimiter>,
}

impl Gate {
    /// Starts with the window treated as active (nothing fires before the
    /// shell has reported its real focus state) and notifications on.
    pub fn new() -> Self {
        Self {
            window_active: AtomicBool::new(true),
            enabled: AtomicBool::new(true),
            kanban_enabled: AtomicBool::new(true),
            limiter: Mutex::new(RateLimiter::default()),
        }
    }

    pub fn set_window_active(&self, active: bool) {
        self.window_active.store(active, Ordering::SeqCst);
    }

    pub fn set_enabled(&self, enabled: bool) {
        self.enabled.store(enabled, Ordering::SeqCst);
    }

    pub fn enabled(&self) -> bool {
        self.enabled.load(Ordering::SeqCst)
    }

    /// Card #1657: the Kanban alerts switch. Off silences the kanban notices
    /// (blocked and completed) only; chat and approval notices keep firing.
    pub fn set_kanban_enabled(&self, enabled: bool) {
        self.kanban_enabled.store(enabled, Ordering::SeqCst);
    }

    pub fn kanban_enabled(&self) -> bool {
        self.kanban_enabled.load(Ordering::SeqCst)
    }

    /// Decide and, when it passes, return the message. Pure apart from the
    /// atomics and the limiter lock.
    pub fn check(&self, notice: &Notice, now: Instant) -> Option<Message> {
        if is_kanban(notice) && !self.kanban_enabled() {
            return None;
        }
        let mut limiter = self.limiter.lock().ok()?;
        decide(
            notice,
            self.window_active.load(Ordering::SeqCst),
            self.enabled(),
            &mut limiter,
            now,
        )
    }
}

/// True for the kanban notices (governed by the Kanban alerts switch).
pub fn is_kanban(notice: &Notice) -> bool {
    matches!(
        notice,
        Notice::KanbanBlocked { .. } | Notice::KanbanCompleted { .. }
    )
}

impl Default for Gate {
    fn default() -> Self {
        Self::new()
    }
}

/// The process-wide gate shared by the chat and kanban engines and the shell.
pub fn gate() -> &'static Gate {
    static GATE: OnceLock<Gate> = OnceLock::new();
    GATE.get_or_init(Gate::new)
}

/// Decide for `notice` against the process gate and, when it passes, show it
/// on a detached thread. Never blocks the caller.
///
/// Card Q8c: the detached thread also waits for the notification's default
/// action (a click). A click queues the notice's [`Target`] for the shell
/// pump; the wait never touches the GUI thread.
pub fn notify(notice: &Notice) {
    if let Some(message) = gate().check(notice, Instant::now()) {
        // Card Q8b: the notice fired while the window is inactive, so flag
        // the window too (drained on the GUI thread by the shell pump).
        crate::window_alert::request();
        let target = notice.target();
        std::thread::spawn(move || match show(&message) {
            Ok(handle) => handle.wait_for_action(|action| {
                if let Some(target) = action_target(action, &target) {
                    activations().request(target);
                }
            }),
            Err(err) => {
                // No session bus (container, headless) is expected: debug only.
                if std::env::var_os("HERMES_DESKTOP_DEBUG").is_some() {
                    eprintln!("desktop notification not shown: {err}");
                }
            }
        });
    }
}

/// Show one notification over the session bus with its default action
/// (blocking; call off the GUI thread). The handle lets the caller wait for
/// a click. Errors are returned, never panicked on.
pub fn show(message: &Message) -> Result<notify_rust::NotificationHandle, String> {
    notify_rust::Notification::new()
        .appname(APP_NAME)
        .icon(APP_ICON)
        .summary(&message.summary)
        .body(&message.body)
        .action(DEFAULT_ACTION, "Open")
        .show()
        .map_err(|err| err.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn done(title: &str, text: &str) -> Notice {
        Notice::TurnDone {
            session_key: "s1".into(),
            title: title.into(),
            text: text.into(),
        }
    }

    #[test]
    fn excerpt_strips_markdown_to_plain_text() {
        let md = "# Heading\n\nSome **bold** and *em* with `code` and a [link](http://x).\n\n- item one\n- item two";
        assert_eq!(
            plain_excerpt(md),
            "Heading Some bold and em with code and a link. item one item two"
        );
    }

    #[test]
    fn excerpt_drops_code_fence_markers_but_keeps_code_text() {
        let md = "Run this:\n\n```rust\nfn main() {}\n```\nthen stop";
        let plain = plain_excerpt(md);
        assert!(plain.contains("fn main() {}"), "{plain}");
        assert!(!plain.contains("```"), "{plain}");
        assert!(plain.ends_with("then stop"), "{plain}");
    }

    #[test]
    fn excerpt_truncates_with_an_ellipsis_at_the_limit() {
        let long = "word ".repeat(100);
        let plain = plain_excerpt(&long);
        assert_eq!(plain.chars().count(), EXCERPT_CHARS);
        assert!(plain.ends_with('…'));
        let short = plain_excerpt("short reply");
        assert_eq!(short, "short reply", "no ellipsis when nothing was cut");
    }

    #[test]
    fn excerpt_counts_characters_not_bytes() {
        let text = "ä".repeat(EXCERPT_CHARS + 10);
        let plain = plain_excerpt(&text);
        assert_eq!(plain.chars().count(), EXCERPT_CHARS);
    }

    #[test]
    fn active_window_or_disabled_setting_suppresses() {
        let mut limiter = RateLimiter::default();
        let now = Instant::now();
        let n = done("Chat", "hi");
        assert!(
            decide(&n, true, true, &mut limiter, now).is_none(),
            "active"
        );
        assert!(decide(&n, false, false, &mut limiter, now).is_none(), "off");
        assert!(decide(&n, false, true, &mut limiter, now).is_some());
    }

    #[test]
    fn turn_done_uses_title_and_excerpt() {
        let mut limiter = RateLimiter::default();
        let msg = decide(
            &done("Deploy plan", "**Done**: all green"),
            false,
            true,
            &mut limiter,
            Instant::now(),
        )
        .expect("notify");
        assert_eq!(msg.summary, "Hermes — Deploy plan");
        assert_eq!(msg.body, "Done: all green");
    }

    #[test]
    fn empty_title_falls_back_to_chat() {
        let mut limiter = RateLimiter::default();
        let msg = decide(&done("  ", "x"), false, true, &mut limiter, Instant::now()).unwrap();
        assert_eq!(msg.summary, "Hermes — Chat");
    }

    #[test]
    fn turn_error_carries_the_error_text() {
        let mut limiter = RateLimiter::default();
        let n = Notice::TurnError {
            session_key: "s1".into(),
            title: "Chat".into(),
            message: "model overloaded".into(),
        };
        let msg = decide(&n, false, true, &mut limiter, Instant::now()).unwrap();
        assert_eq!(msg.summary, "Hermes — Chat");
        assert_eq!(msg.body, "Error: model overloaded");
    }

    #[test]
    fn kanban_blocked_names_the_task() {
        let mut limiter = RateLimiter::default();
        let n = Notice::KanbanBlocked {
            board: "rusty-hermes".into(),
            title: "Pick a toggle".into(),
            task_id: "t_1".into(),
        };
        let msg = decide(&n, false, true, &mut limiter, Instant::now()).unwrap();
        assert_eq!(msg.summary, "Kanban: Pick a toggle needs input");
        assert!(msg.body.is_empty());
    }

    #[test]
    fn rate_limit_is_one_per_key_per_window() {
        let mut limiter = RateLimiter::default();
        let t0 = Instant::now();
        let n = done("Chat", "a");
        assert!(decide(&n, false, true, &mut limiter, t0).is_some());
        let soon = t0 + Duration::from_secs(4);
        assert!(decide(&n, false, true, &mut limiter, soon).is_none());
        let later = t0 + RATE_WINDOW;
        assert!(decide(&n, false, true, &mut limiter, later).is_some());
    }

    #[test]
    fn rate_limit_is_per_session_not_global() {
        let mut limiter = RateLimiter::default();
        let t0 = Instant::now();
        let a = done("A", "a");
        let b = Notice::TurnDone {
            session_key: "s2".into(),
            title: "B".into(),
            text: "b".into(),
        };
        assert!(decide(&a, false, true, &mut limiter, t0).is_some());
        assert!(decide(&b, false, true, &mut limiter, t0).is_some());
        assert!(decide(&a, false, true, &mut limiter, t0).is_none());
    }

    #[test]
    fn suppressed_by_window_does_not_consume_the_rate_slot() {
        let mut limiter = RateLimiter::default();
        let t0 = Instant::now();
        let n = done("Chat", "a");
        assert!(decide(&n, true, true, &mut limiter, t0).is_none());
        assert!(
            decide(&n, false, true, &mut limiter, t0).is_some(),
            "a suppressed notice must not start the rate window"
        );
    }

    #[test]
    fn gate_follows_window_and_setting_and_starts_active() {
        let gate = Gate::new();
        let t0 = Instant::now();
        let n = done("Chat", "a");
        assert!(gate.check(&n, t0).is_none(), "starts as active window");
        gate.set_window_active(false);
        assert!(gate.check(&n, t0).is_some());
        gate.set_enabled(false);
        assert!(!gate.enabled());
        assert!(
            gate.check(
                &Notice::KanbanBlocked {
                    board: "b".into(),
                    title: "t".into(),
                    task_id: "t_1".into(),
                },
                t0
            )
            .is_none()
        );
    }

    #[test]
    fn kanban_alerts_switch_silences_only_kanban_notices() {
        let gate = Gate::new();
        let t0 = Instant::now();
        gate.set_window_active(false);
        let kanban_done = Notice::KanbanCompleted {
            board: "b".into(),
            title: "Ship".into(),
            task_id: "t_9".into(),
        };
        assert!(gate.kanban_enabled());
        assert!(gate.check(&kanban_done, t0).is_some());
        gate.set_kanban_enabled(false);
        assert!(!gate.kanban_enabled());
        assert!(gate.check(&kanban_done, t0).is_none(), "kanban silenced");
        let blocked = Notice::KanbanBlocked {
            board: "b".into(),
            title: "Ask".into(),
            task_id: "t_8".into(),
        };
        assert!(gate.check(&blocked, t0).is_none(), "blocked silenced too");
        assert!(
            gate.check(&done("Chat", "a"), t0).is_some(),
            "chat notices keep firing"
        );
    }

    #[test]
    fn completed_notice_names_the_task_and_targets_it() {
        let n = Notice::KanbanCompleted {
            board: "b".into(),
            title: "Ship".into(),
            task_id: "t_9".into(),
        };
        let msg = decide(&n, false, true, &mut RateLimiter::default(), Instant::now())
            .expect("a finished task notifies");
        assert_eq!(msg.summary, "Kanban: Ship done");
        assert_eq!(
            n.target(),
            Target::Kanban {
                board: "b".into(),
                task_id: "t_9".into()
            }
        );
    }

    #[test]
    fn send_without_a_session_bus_returns_an_error_instead_of_panicking() {
        // The container has no session bus; a missing bus must be an Err the
        // caller logs, never a panic. (A bus that IS present would succeed;
        // either outcome is fine, only a panic is a failure.)
        let msg = Message {
            summary: "Hermes — test".into(),
            body: "body".into(),
        };
        let _ = show(&msg);
    }

    /// Card Q8c: each notice routes to its own session or task; a missing
    /// id falls back to raising the window only.
    #[test]
    fn notices_route_to_their_session_or_task() {
        assert_eq!(
            done("Chat", "x").target(),
            Target::Chat {
                session_key: "s1".into()
            }
        );
        let approval = Notice::ApprovalNeeded {
            session_key: "s9".into(),
            command: "ls".into(),
        };
        assert_eq!(
            approval.target(),
            Target::Chat {
                session_key: "s9".into()
            }
        );
        let clarify = Notice::ClarifyNeeded {
            session_key: "s2".into(),
            count: 2,
        };
        assert_eq!(
            clarify.target(),
            Target::Chat {
                session_key: "s2".into()
            }
        );
        let kanban = Notice::KanbanBlocked {
            board: "rusty-hermes".into(),
            title: "Pick a toggle".into(),
            task_id: "t_42".into(),
        };
        assert_eq!(
            kanban.target(),
            Target::Kanban {
                board: "rusty-hermes".into(),
                task_id: "t_42".into(),
            }
        );
    }

    #[test]
    fn missing_ids_fall_back_to_the_window() {
        let no_session = Notice::TurnDone {
            session_key: String::new(),
            title: "New".into(),
            text: "x".into(),
        };
        assert_eq!(no_session.target(), Target::Window);
        let no_task = Notice::KanbanBlocked {
            board: "b".into(),
            title: "t".into(),
            task_id: String::new(),
        };
        assert_eq!(no_task.target(), Target::Window);
    }

    /// Card Q8c: only the freedesktop default (body click) action routes.
    #[test]
    fn only_the_default_action_routes() {
        let target = Target::Chat {
            session_key: "s1".into(),
        };
        assert_eq!(action_target("default", &target), Some(target.clone()));
        assert_eq!(action_target("dismiss", &target), None);
        assert_eq!(action_target("", &target), None);
    }

    /// Card Q8c: clicks queue on the mpsc channel and drain once, in order.
    #[test]
    fn activations_drain_once_in_arrival_order() {
        let queue = Activations::new();
        assert!(queue.take().is_empty(), "starts empty");
        queue.request(Target::Window);
        queue.request(Target::Chat {
            session_key: "s1".into(),
        });
        assert_eq!(
            queue.take(),
            vec![
                Target::Window,
                Target::Chat {
                    session_key: "s1".into()
                }
            ]
        );
        assert!(queue.take().is_empty(), "drained targets are consumed");
    }

    #[test]
    fn activation_from_another_thread_reaches_the_drain() {
        let queue = std::sync::Arc::new(Activations::new());
        let sender = std::sync::Arc::clone(&queue);
        std::thread::spawn(move || sender.request(Target::Window))
            .join()
            .expect("thread");
        assert_eq!(queue.take(), vec![Target::Window]);
    }

    fn blocked_event(payload_kind: &str, created_at: i64) -> hermes_proto::KanbanEvent {
        serde_json::from_value(serde_json::json!({
            "id": 9,
            "task_id": "t_1",
            "kind": "blocked",
            "payload": {"kind": payload_kind},
            "created_at": created_at,
        }))
        .expect("event")
    }

    fn board_columns() -> Vec<hermes_proto::KanbanColumn> {
        serde_json::from_value(serde_json::json!([{
            "name": "blocked",
            "tasks": [{"id": "t_1", "title": "Pick a toggle", "status": "blocked"}],
        }]))
        .expect("columns")
    }

    #[test]
    fn fresh_needs_input_block_names_the_task_from_the_board() {
        let now = 1_000_000;
        let notice = crate::kanban::blocked_notice(
            &blocked_event("needs_input", now - 3),
            "rusty-hermes",
            &board_columns(),
            now,
        );
        assert_eq!(
            notice,
            Some(Notice::KanbanBlocked {
                board: "rusty-hermes".into(),
                title: "Pick a toggle".into(),
                task_id: "t_1".into(),
            })
        );
    }

    #[test]
    fn only_needs_input_blocks_notify() {
        let now = 1_000_000;
        let dependency = crate::kanban::blocked_notice(
            &blocked_event("dependency", now),
            "b",
            &board_columns(),
            now,
        );
        assert!(dependency.is_none(), "a dependency wait is not a human ask");
    }

    #[test]
    fn replayed_history_never_notifies() {
        let now = 1_000_000;
        let stale = crate::kanban::blocked_notice(
            &blocked_event("needs_input", now - 3_600),
            "b",
            &board_columns(),
            now,
        );
        assert!(stale.is_none());
    }

    #[test]
    fn unknown_task_falls_back_to_its_id_and_other_kinds_are_ignored() {
        let now = 1_000_000;
        let unknown =
            crate::kanban::blocked_notice(&blocked_event("needs_input", now), "b", &[], now);
        assert_eq!(
            unknown,
            Some(Notice::KanbanBlocked {
                board: "b".into(),
                title: "t_1".into(),
                task_id: "t_1".into(),
            })
        );
        let other: hermes_proto::KanbanEvent = serde_json::from_value(serde_json::json!({
            "id": 10, "task_id": "t_1", "kind": "task.updated",
            "payload": {"status": "done"}, "created_at": now,
        }))
        .expect("event");
        assert!(crate::kanban::blocked_notice(&other, "b", &[], now).is_none());
    }

    #[test]
    fn approval_needed_is_silent_while_active_and_rate_limited() {
        let mut limiter = RateLimiter::default();
        let now = Instant::now();
        let notice = Notice::ApprovalNeeded {
            session_key: "s1".into(),
            command: "make   install\n  now".into(),
        };
        assert_eq!(decide(&notice, true, true, &mut limiter, now), None);
        let message =
            decide(&notice, false, true, &mut limiter, now).expect("inactive window notifies");
        assert_eq!(message.summary, "Hermes needs approval");
        assert_eq!(message.body, "make install now");
        assert_eq!(decide(&notice, false, true, &mut limiter, now), None);
        assert_eq!(decide(&notice, false, false, &mut limiter, now), None);
    }

    /// Card t_517f88be: the batch clarify notice reads "Hermes has 3
    /// questions" and rides the same gate and rate limit as the others.
    #[test]
    fn batch_clarify_says_how_many_questions() {
        let mut limiter = RateLimiter::default();
        let now = Instant::now();
        let notice = Notice::ClarifyNeeded {
            session_key: "s1".into(),
            count: 3,
        };
        assert_eq!(decide(&notice, true, true, &mut limiter, now), None);
        let message =
            decide(&notice, false, true, &mut limiter, now).expect("inactive window notifies");
        assert_eq!(message.summary, "Hermes has 3 questions");
        assert_eq!(message.body, "Answer them in the chat.");
        assert_eq!(decide(&notice, false, true, &mut limiter, now), None);
    }
}
