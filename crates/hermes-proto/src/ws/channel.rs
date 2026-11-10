//! Pending-call correlation — desktop port of mobile `RpcChannel`:
//! per-client monotonic string request ids, in-flight call map with
//! client-side timeouts, `suppressErrorEvent` bookkeeping, and
//! reject-all-on-disconnect. Plus the profile-scope allowlist used by the
//! WS layer to inject `params.profile` (mobile `WsProfileParams`).

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use tokio::sync::oneshot;
use tokio::task::JoinHandle;

use serde_json::Value;

use crate::jsonrpc2::RpcId;
use crate::ws::incoming::RpcCallError;

/// Methods whose gateway handler resolves `params.profile` when present
/// (mobile `WsMethods.PROFILE_SCOPED_METHODS`) — the WS layer injects the
/// active profile for exactly this set. Typed param structs deliberately have
/// no `profile` field (card T3 decision), the drift test enforces that.
pub const PROFILE_SCOPED_METHODS: &[&str] = &[
    // manual params.get("profile") / _profile_db handlers
    "session.create",
    "session.list",
    "session.resume",
    "session.delete",
    "session.status",
    // mobile WsMethods.PROFILE_SCOPED_METHODS (#1656 chat export)
    "session.export",
    "model.options",
    "commands.catalog",
    "connectors.catalog",
    "connectors.accounts",
    "connectors.accounts.remove",
    "connectors.tools",
    "connectors.policy.get",
    "connectors.policy.set",
    // @_profile_scoped / _registry.profile_scoped handlers
    "config.get",
    "config.set",
    "verification.status",
    "projects.list",
    "projects.create",
    "projects.update",
    "projects.delete",
    "projects.archive",
    "projects.add_folder",
    "projects.remove_folder",
    "projects.set_primary",
    "projects.discover_repos",
    "plugins.manage",
    // MCP runtime rows (mobile WsMethods.kt allowlist, #419)
    "mcp.servers.status",
    // per-profile config readers (completeness, mobile parity)
    "pet.info",
    "pet.info.meta",
    "pet.cells",
    "pet.gallery",
    "pet.select",
    "pet.remove",
    "pet.export",
    "pet.rename",
    "pet.thumb",
    "pet.disable",
    "pet.scale",
];

/// Inject the active profile into profile-scoped method params (mobile
/// `WsProfileParams.decorate`). A `profile` the caller set explicitly is
/// never overwritten.
pub fn decorate_profile(method: &str, params: &mut Value, profile: &str) {
    if !PROFILE_SCOPED_METHODS.contains(&method) {
        return;
    }
    if let Some(object) = params.as_object_mut() {
        object
            .entry("profile".to_owned())
            .or_insert_with(|| serde_json::Value::String(profile.to_owned()));
    }
}

struct PendingCall {
    method: String,
    tx: oneshot::Sender<Result<Value, RpcCallError>>,
    suppress_error_event: bool,
    timer: Option<JoinHandle<()>>,
}

#[derive(Default)]
pub struct PendingMap {
    calls: Mutex<HashMap<RpcId, PendingCall>>,
    counter: AtomicU64,
}

impl PendingMap {
    /// Monotonic decimal string id (mobile `RpcChannel.nextId`: increment
    /// then render — the first id is `"1"`).
    pub fn next_id(&self) -> RpcId {
        let id = self.counter.fetch_add(1, Ordering::Relaxed) + 1;
        RpcId::new(id.to_string())
    }

    /// Register a pending call; returns the receiver for its result. The
    /// response cannot arrive before the caller sends the frame, so arming
    /// the timeout right after registration (before sending) keeps the
    /// arm/teardown transactional — mobile #1564.
    pub fn register(
        &self,
        id: RpcId,
        method: impl Into<String>,
        suppress_error_event: bool,
    ) -> oneshot::Receiver<Result<Value, RpcCallError>> {
        let (tx, rx) = oneshot::channel();
        self.calls.lock().unwrap_or_else(|e| e.into_inner()).insert(
            id,
            PendingCall {
                method: method.into(),
                tx,
                suppress_error_event,
                timer: None,
            },
        );
        rx
    }

    /// Arm the per-request timeout (mobile `pendingCalls[id]?.timeoutJob`).
    /// `map` must be the shared handle so the timer task can complete the
    /// call when it fires.
    pub fn arm_timeout(map: &std::sync::Arc<PendingMap>, id: &RpcId, timeout: Duration) {
        let shared = map.clone();
        let timer_id = id.clone();
        let timer = tokio::spawn(async move {
            tokio::time::sleep(timeout).await;
            shared.fire_timeout(&timer_id);
        });
        map.set_timer(id, Some(timer));
    }

    fn set_timer(&self, id: &RpcId, timer: Option<JoinHandle<()>>) {
        let mut calls = self.calls.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(call) = calls.get_mut(id) {
            call.timer = timer;
        }
    }

    fn fire_timeout(self: std::sync::Arc<Self>, id: &RpcId) {
        let entry = {
            let mut calls = self.calls.lock().unwrap_or_else(|e| e.into_inner());
            calls.remove(id)
        };
        if let Some(call) = entry {
            let _ = call
                .tx
                .send(Err(RpcCallError::Rpc(crate::jsonrpc2::RpcError {
                    code: -1,
                    message: format!("Request timed out: {}", call.method),
                    data: None,
                })));
        }
    }

    pub fn is_suppressed(&self, id: &RpcId) -> bool {
        self.calls
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(id)
            .is_some_and(|call| call.suppress_error_event)
    }

    /// Complete a pending call (mobile `resolvePending`); cancels its timer.
    /// Returns false when the id no longer has a pending entry.
    pub fn resolve(&self, id: &RpcId, result: Result<Value, RpcCallError>) -> bool {
        let entry = self
            .calls
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(id);
        match entry {
            Some(call) => {
                if let Some(timer) = call.timer {
                    timer.abort();
                }
                let _ = call.tx.send(result);
                true
            }
            None => false,
        }
    }

    /// Fail and clear every in-flight call (mobile `rejectAllPending`).
    pub fn reject_all_disconnected(&self, message: &'static str) {
        let mut calls = self.calls.lock().unwrap_or_else(|e| e.into_inner());
        if calls.is_empty() {
            return;
        }
        let snapshot: Vec<(RpcId, PendingCall)> = calls.drain().collect();
        for (_, call) in snapshot {
            if let Some(timer) = call.timer {
                timer.abort();
            }
            let _ = call
                .tx
                .send(Err(RpcCallError::Disconnected(message.to_owned())));
        }
    }

    pub fn has_pending(&self) -> bool {
        !self
            .calls
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    use crate::ws::incoming::CONNECTION_LOST_MESSAGE;

    fn rpc_err(code: i64, message: &str) -> RpcCallError {
        RpcCallError::Rpc(crate::jsonrpc2::RpcError {
            code,
            message: message.to_owned(),
            data: None,
        })
    }

    #[tokio::test]
    async fn ids_are_monotonic_decimal_strings() {
        let map = PendingMap::default();
        let first = map.next_id();
        let second = map.next_id();
        assert_eq!(first.as_str(), "1");
        assert_eq!(second.as_str(), "2");
    }

    #[tokio::test]
    async fn register_resolve_roundtrip() {
        let map = std::sync::Arc::new(PendingMap::default());
        let id = map.next_id();
        let mut rx = map.register(id.clone(), "test.echo", false);
        assert!(map.resolve(&id, Ok(json!({"ok": true}))));
        assert!(
            !map.resolve(&id, Ok(json!({"ok": false}))),
            "second resolve is a no-op"
        );
        let got = rx.try_recv().unwrap();
        assert_eq!(got.unwrap(), json!({"ok": true}));
    }

    #[tokio::test]
    async fn timeout_fires_synthetic_error() {
        let map = std::sync::Arc::new(PendingMap::default());
        let id = map.next_id();
        let rx = map.register(id.clone(), "test.slow", false);
        PendingMap::arm_timeout(&map, &id, Duration::from_millis(30));
        let got = rx.await.expect("timer completes the call");
        match got {
            Err(RpcCallError::Rpc(error)) => {
                assert_eq!(error.code, -1);
                assert_eq!(error.message, "Request timed out: test.slow");
            }
            other => panic!("expected timeout error, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn resolve_after_arm_wins_over_timer() {
        let map = std::sync::Arc::new(PendingMap::default());
        let id = map.next_id();
        let rx = map.register(id.clone(), "test.race", false);
        PendingMap::arm_timeout(&map, &id, Duration::from_secs(60));
        assert!(map.resolve(&id, Ok(json!("done"))));
        let got = rx.await.expect("resolved value");
        assert_eq!(got.unwrap(), json!("done"));
    }

    #[tokio::test]
    async fn reject_all_fails_every_pending_call() {
        let map = PendingMap::default();
        let rx = map.register(map.next_id(), "a", false);
        let rx2 = map.register(map.next_id(), "b", true);
        assert!(map.has_pending());
        map.reject_all_disconnected(CONNECTION_LOST_MESSAGE);
        let err = rx.await.unwrap().unwrap_err();
        assert!(matches!(err, RpcCallError::Disconnected(m) if m == CONNECTION_LOST_MESSAGE));
        let err2 = rx2.await.unwrap().unwrap_err();
        assert!(matches!(err2, RpcCallError::Disconnected(_)));
        assert!(!map.has_pending());
        assert!(matches!(rpc_err(1, "x"), RpcCallError::Rpc(_)));
    }

    #[test]
    fn suppression_flag_is_visible_before_resolution() {
        let map = PendingMap::default();
        let id = map.next_id();
        let _rx = map.register(id.clone(), "optional.probe", true);
        assert!(map.is_suppressed(&id));
        let other = map.next_id();
        assert!(!map.is_suppressed(&other));
    }

    #[test]
    fn profile_injection_follows_mobile_allowlist() {
        let mut params = json!({"session_id": "s1"});
        decorate_profile("prompt.submit", &mut params, "work");
        assert_eq!(params, json!({"session_id": "s1"}), "unscoped: untouched");

        let mut scoped = json!({"cwd": "/tmp"});
        decorate_profile("session.create", &mut scoped, "work");
        assert_eq!(scoped, json!({"cwd": "/tmp", "profile": "work"}));

        let mut explicit = json!({"profile": "mine"});
        decorate_profile("config.get", &mut explicit, "work");
        assert_eq!(
            explicit,
            json!({"profile": "mine"}),
            "caller-set profile wins"
        );
    }

    #[test]
    fn allowlist_covers_mvp_chat_methods() {
        for method in [
            "session.create",
            "session.resume",
            "config.get",
            "config.set",
        ] {
            assert!(PROFILE_SCOPED_METHODS.contains(&method), "{method}");
        }
        for method in [
            "prompt.submit",
            "session.interrupt",
            "session.steer",
            "session.redirect",
        ] {
            assert!(
                !PROFILE_SCOPED_METHODS.contains(&method),
                "{method} not profile-scoped"
            );
        }
    }
}
