//! ChatEngine fixture and wire-harness tests (moved out of chat_engine.rs,
//! card t_b6967cef). The harness and assertions are unchanged.

use super::*;

use hermes_store::Role;

fn rpc_failure(code: i64, data: Option<Value>) -> RpcCallError {
    RpcCallError::Rpc(hermes_proto::jsonrpc2::RpcError {
        code,
        message: "refused".into(),
        data,
    })
}

/// Refusal classification follows mobile: a 4000..=4999 code with a
/// string `reason` decides; everything else keeps the old failure path.
#[test]
fn submit_errors_classify_by_refusal_reason() {
    let not_owned = rpc_failure(4009, Some(json!({"reason": "SESSION_NOT_OWNED"})));
    assert_eq!(classify_submit_error(&not_owned), SubmitOutcome::Refused);

    let unconfirmed = rpc_failure(4010, Some(json!({"reason": "SESSION_OWNER_UNCONFIRMED"})));
    assert_eq!(
        classify_submit_error(&unconfirmed),
        SubmitOutcome::Uncertain
    );

    // Same reason outside the refusal code range is not a refusal.
    let wrong_code = rpc_failure(500, Some(json!({"reason": "SESSION_NOT_OWNED"})));
    assert_eq!(classify_submit_error(&wrong_code), SubmitOutcome::Failed);

    // A non-string reason is not part of the contract.
    let object_reason = rpc_failure(4009, Some(json!({"reason": {"x": 1}})));
    assert_eq!(classify_submit_error(&object_reason), SubmitOutcome::Failed);

    let unknown_reason = rpc_failure(4009, Some(json!({"reason": "SOMETHING_ELSE"})));
    assert_eq!(
        classify_submit_error(&unknown_reason),
        SubmitOutcome::Failed
    );

    // Client-side timeout (synthetic code -1) and transport loss.
    let timeout = rpc_failure(-1, None);
    assert_eq!(classify_submit_error(&timeout), SubmitOutcome::Failed);
    let lost = RpcCallError::Disconnected("socket closed".into());
    assert_eq!(classify_submit_error(&lost), SubmitOutcome::Failed);
}

#[test]
fn submit_error_text_names_the_refusal() {
    let not_owned = rpc_failure(4009, Some(json!({"reason": "SESSION_NOT_OWNED"})));
    assert_eq!(
        submit_error_text(SubmitOutcome::Refused, &not_owned),
        NOT_OWNED_ERROR_TEXT
    );
    let unconfirmed = rpc_failure(4010, Some(json!({"reason": "SESSION_OWNER_UNCONFIRMED"})));
    let text = submit_error_text(SubmitOutcome::Uncertain, &unconfirmed);
    assert!(text.starts_with("Delivery not confirmed"), "{text}");
    assert!(text.contains("may already be queued"), "{text}");
}

/// The handle builds hermetically (no config dirs touched, no work
/// spawned) and the pump finds no snapshot before any op.
#[test]
fn engine_handle_constructs_hermetically() {
    let engine = ChatEngine::with_config(EngineConfig::default());
    let rx = engine.receiver();
    assert!(
        rx.lock().expect("rx mutex").try_recv().is_err(),
        "no snapshot before any op"
    );
}

/// Credential classification mirrors mobile's mapping.
#[test]
fn rest_errors_map_to_credential_classes() {
    let auth_expired = credential_error_from_rest(RestError::AuthExpired {
        message: "401".into(),
    });
    assert!(matches!(auth_expired, CredentialError::AuthExpired(_)));
    let transient = credential_error_from_rest(RestError::Http {
        code: 429,
        message: "rate".into(),
    });
    assert!(matches!(transient, CredentialError::Transient(_)));
    let rejected = credential_error_from_rest(RestError::Http {
        code: 404,
        message: "nf".into(),
    });
    assert!(matches!(rejected, CredentialError::Rejected(_)));
}

// ── engine pipeline helpers (fixture gateway = no sockets) ──────────

/// A unique temp dir (no tempfile dep: time + counter; callers clean
/// up with remove_dir_all in an ensure? guard... simply leak — CI
/// containers wipe /tmp).
fn temp_root(tag: &str) -> std::path::PathBuf {
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "hermes-chat-test-{tag}-{seq}-{}",
        std::process::id()
    ));
    // The store/profile overrides contract mirrors Store::open_default's
    // handled dirs: the override DIRS exist (the default flow creates
    // its XDG dirs with 0700 hardening; overrides arrive pre-made).
    std::fs::create_dir_all(dir.join("store")).expect("store dir created");
    std::fs::create_dir_all(dir.join("profiles")).expect("profiles dir created");
    dir
}

/// Pump until `probe` holds (engine reduces serially; every processed
/// message flushes one snapshot).
fn wait_snapshot(
    rx: &Arc<Mutex<mpsc::Receiver<ChatSnapshot>>>,
    probe: impl Fn(&ChatSnapshot) -> bool,
    limit_ms: u128,
) -> ChatSnapshot {
    let deadline = std::time::Instant::now() + Duration::from_millis(limit_ms as u64);
    let mut last: Option<ChatSnapshot> = None;
    loop {
        let got = {
            let guard = rx.lock().expect("rx mutex");
            let mut drained = None;
            while let Ok(snapshot) = guard.try_recv() {
                drained = Some(snapshot);
            }
            drained
        };
        if let Some(snapshot) = got {
            last = Some(snapshot);
        }
        if let Some(snapshot) = last.clone()
            && probe(&snapshot)
        {
            return snapshot;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "chat snapshot condition not met within {limit_ms}ms\n\
             last snapshot: {last:?}",
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Card t_30973a07: like `wait_snapshot`, but every drained snapshot is
/// probed in order, so a transient state (`connected` right before a 401)
/// is not missed.
fn wait_transition(
    rx: &Arc<Mutex<mpsc::Receiver<ChatSnapshot>>>,
    probe: impl Fn(&ChatSnapshot) -> bool,
    limit_ms: u128,
) -> ChatSnapshot {
    let deadline = std::time::Instant::now() + Duration::from_millis(limit_ms as u64);
    let mut last: Option<ChatSnapshot> = None;
    loop {
        let drained: Vec<ChatSnapshot> = {
            let guard = rx.lock().expect("rx mutex");
            std::iter::from_fn(|| guard.try_recv().ok()).collect()
        };
        for snapshot in drained {
            if probe(&snapshot) {
                return snapshot;
            }
            last = Some(snapshot);
        }
        assert!(
            std::time::Instant::now() < deadline,
            "chat snapshot condition not met within {limit_ms}ms\n\
             last snapshot: {last:?}",
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Wait until an atomic counter reaches `want` (or exceeds it), so a test
/// never races a worker thread on a slow CI box.
fn wait_count(counter: &std::sync::atomic::AtomicUsize, want: usize, limit_ms: u128) -> usize {
    let deadline = std::time::Instant::now() + Duration::from_millis(limit_ms as u64);
    loop {
        let got = counter.load(std::sync::atomic::Ordering::SeqCst);
        if got >= want {
            return got;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "counter did not reach {want} within {limit_ms}ms (last {got})",
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Fixture turn END-to-END: user row → streamed narration → tool →
/// reopened stream → completed final row (#842 strip) with NOTHING
/// persisted (store stays None — chatsmoke parity).
#[test]
fn fixture_turn_streams_and_seals_in_memory() {
    let engine = ChatEngine::with_config(EngineConfig::default());
    let rx = engine.receiver();
    engine.start_fixture();
    let first = wait_snapshot(&rx, |s| s.active && s.can_submit, 5_000);
    assert!(first.active);
    assert!(first.can_submit, "fixture gateway is usable");
    assert_eq!(first.stored_id, "fx-stored");
    assert_eq!(
        first
            .sessions
            .iter()
            .map(|s| s.session_id.as_str())
            .collect::<Vec<_>>(),
        vec!["fx-stored"]
    );

    engine.send("check the system state", false);
    let done = wait_snapshot(
        &rx,
        |s| {
            !s.turning
                && s.rows.iter().any(|r| {
                    r.kind == "agent" && r.text.contains("The answer") && r.status.is_empty()
                })
        },
        10_000,
    );
    assert_eq!(done.rows[0].kind, "user");
    assert!(done.rows.iter().any(|r| r.kind == "tool"), "tool ran");
    assert!(
        done.rows
            .iter()
            .any(|r| r.kind == "agent" && r.text.contains("The answer")),
        "final row completed"
    );
    assert!(
        !done.rows.iter().any(|r| r.status == "streaming"),
        "no stream row survives the completed turn"
    );
}

/// Card t_aaa23a8e: a Queue send during a canned turn shows at once as a
/// pending `queued` row, and is sent (a user row + a second turn) once the
/// running turn has ended.
#[test]
fn fixture_queued_send_waits_for_the_turn_then_dispatches() {
    let engine = ChatEngine::with_config(EngineConfig::default());
    let rx = engine.receiver();
    engine.start_fixture();
    wait_snapshot(&rx, |s| s.active && s.can_submit, 5_000);
    engine.send("check the system state", false);
    wait_snapshot(&rx, |s| s.turning, 5_000);
    engine.queue("second question");
    let pending = wait_snapshot(
        &rx,
        |s| {
            s.rows
                .iter()
                .any(|r| r.status == "queued" && r.raw == "second question")
        },
        5_000,
    );
    assert!(pending.turning, "the queue does not end the running turn");
    assert_eq!(
        pending.rows.iter().filter(|r| r.status == "queued").count(),
        1
    );
    let done = wait_snapshot(
        &rx,
        |s| {
            !s.rows.iter().any(|r| r.status == "queued")
                && s.rows
                    .iter()
                    .any(|r| r.kind == "user" && r.raw == "second question")
                && !s.turning
        },
        15_000,
    );
    assert_eq!(
        done.rows.iter().filter(|r| r.kind == "user").count(),
        2,
        "the queued text was sent exactly once"
    );
}

/// E4.6: the canned turn's end requests `session.usage` (fixture answer)
/// and the meter fills from that read — no transcript change.
#[test]
fn fixture_turn_fills_the_usage_meter() {
    let engine = ChatEngine::with_config(EngineConfig::default());
    let rx = engine.receiver();
    engine.start_fixture();
    let first = wait_snapshot(&rx, |s| s.active && s.can_submit, 5_000);
    assert!(
        first.usage.rows.is_empty(),
        "usage gate: no meter before a read"
    );
    engine.send("check the system state", false);
    let done = wait_snapshot(
        &rx,
        |s| !s.turning && s.usage.rows.iter().any(|(l, _)| l == "In"),
        10_000,
    );
    let value = |label: &str| {
        done.usage
            .rows
            .iter()
            .find(|(l, _)| l == label)
            .map(|(_, v)| v.clone())
            .unwrap_or_default()
    };
    assert_eq!(value("Model"), "fixture-model");
    assert_eq!(done.session_model.as_deref(), Some("fixture-model"));
    assert_eq!(value("In"), "1,200");
    assert_eq!(value("Out"), "340");
    assert_eq!(value("Est. cost"), "$0.0042 (estimated)");
    assert!(!done.usage.unavailable);
}

/// The FULL canned turn with the #842 strip: narration seals as its own
/// row at tool.start, the final completion carries the repeated prefix,
/// the strip removes it, the final row persists under its completion id.
#[test]
fn fixture_full_turn_reduces_and_persists_rows() {
    let root = temp_root("fixture-turn");
    let engine = ChatEngine::with_config(EngineConfig {
        store_dir: Some(root.join("store")),
        profiles_dir: Some(root.join("profiles")),
        fixture_persist: true,
        ..EngineConfig::default()
    });
    let rx = engine.receiver();
    engine.start_fixture();
    engine.send("check the system state", false);
    let done = wait_snapshot(
        &rx,
        |s| {
            !s.turning
                && s.rows.iter().any(|r| {
                    r.status.is_empty() && r.kind == "agent" && r.text.contains("The answer")
                })
        },
        15_000,
    );
    // Transcript shape: user → narration (sealed) → tool → final.
    let kinds: Vec<&str> = done.rows.iter().map(|r| r.kind).collect();
    assert_eq!(kinds[0], "user");
    assert!(kinds.contains(&"tool"));
    let final_row = done
        .rows
        .iter()
        .find(|r| r.kind == "agent" && r.text.contains("The answer"))
        .expect("final row");
    // #842: the sealed narration renders ONCE — the final row keeps only
    // the remainder.
    assert!(
        !final_row.text.contains("I'll check"),
        "sealed prefix must be stripped: {}",
        final_row.text
    );
    let narration = done
        .rows
        .iter()
        .find(|r| r.kind == "agent" && r.text.contains("I'll check"))
        .expect("sealed narration row");
    assert!(narration.status.is_empty(), "orphan row is done");

    // Restart round trip: REOPEN the store (fresh handle, same db file)
    // and verify everything persisted (plain text, no HTML in store).
    let reopened = Store::open(root.join("store").join("chat.db")).expect("reopen chat.db");
    // Writes are queued on spawn_blocking, so the final row can land after
    // the snapshot above: poll the store until it shows up (bounded).
    let mut messages = Vec::new();
    for _ in 0..200 {
        messages = reopened
            .messages_for_session("fx-stored".to_owned())
            .expect("session rows");
        if messages
            .iter()
            .any(|m| m.role == Role::Assistant && m.content.contains("The answer"))
        {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    assert!(
        messages
            .iter()
            .any(|m| m.role == Role::User && m.content == "check the system state"),
        "user row persists (persist-then-send)"
    );
    assert!(
        messages
            .iter()
            .any(|m| m.role == Role::Assistant
                && m.content == "I'll check the system state for you.\n"),
        "the sealed narration persists"
    );
    assert!(
        messages
            .iter()
            .any(|m| m.role == Role::Tool && m.tool_name.as_deref() == Some("bash")),
        "the tool row persists"
    );
    let final_persisted = messages
        .iter()
        .find(|m| m.role == Role::Assistant && m.content.contains("The answer"))
        .expect("final agent row");
    assert!(
        !final_persisted.content.contains("I'll check"),
        "#842 strip is what PERSISTS (no re-render surprises)"
    );
    assert_eq!(
        final_persisted.completion_id.as_deref(),
        Some("fx-completion-1")
    );
    assert_eq!(final_persisted.token_count, Some(42));
    let sessions = reopened.list_sessions().expect("registry");
    assert!(sessions.iter().any(|s| s.session_id == "fx-stored"));
    std::fs::remove_dir_all(root).ok();
}

/// Chat export (fixture): one request yields the canned file exactly once
/// (the snapshot that carries it is the only one that has it).
#[test]
fn export_session_delivers_the_file_once() {
    let engine = ChatEngine::with_config(EngineConfig::default());
    let rx = engine.receiver();
    engine.start_fixture();
    wait_snapshot(&rx, |s| s.active && s.can_submit, 5_000);
    engine.export_session();
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let mut found = Vec::new();
    while std::time::Instant::now() < deadline && found.is_empty() {
        {
            let guard = rx.lock().expect("rx mutex");
            while let Ok(mut snapshot) = guard.try_recv() {
                if let Some(file) = snapshot.export.take() {
                    found.push(file);
                }
            }
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(found, vec![chat_export::fixture_export()]);
}

/// A duplicate submission within the 0.5 s window (mobile 3440-3443)
/// must not append a second user row.
#[test]
fn duplicate_submission_suppressed_within_half_a_second() {
    let engine = ChatEngine::with_config(EngineConfig::default());
    let rx = engine.receiver();
    engine.start_fixture();
    engine.send("same text", false);
    engine.send("same text", false);
    let snapshot = wait_snapshot(&rx, |s| s.rows.iter().any(|r| r.kind == "user"), 5_000);
    let user_rows = snapshot
        .rows
        .iter()
        .filter(|r| r.kind == "user" && r.text == "same text")
        .count();
    assert_eq!(user_rows, 1, "0.5 s window suppresses the duplicate");
}

/// Fixture interrupt: the streamed partial seals (persisted), the
/// canned sentinel closes the turn as a SYSTEM notice.
#[test]
fn fixture_interrupt_seals_and_notifies() {
    let root = temp_root("fixture-interrupt");
    let engine = ChatEngine::with_config(EngineConfig {
        store_dir: Some(root.join("store")),
        profiles_dir: Some(root.join("profiles")),
        fixture_persist: true,
        ..EngineConfig::default()
    });
    let rx = engine.receiver();
    engine.start_fixture();
    engine.send("tell me something long", false);
    wait_snapshot(&rx, |s| s.turning, 5_000);
    engine.interrupt();
    let done = wait_snapshot(
        &rx,
        |s| {
            !s.turning
                && s.rows
                    .iter()
                    .any(|r| r.kind == "system" && r.text == "Operation interrupted.")
        },
        5_000,
    );
    assert!(
        !done.rows.iter().any(|r| r.status == "streaming"),
        "interrupt seals the partial"
    );
    // The partial persisted + the notice persisted.
    let store = Store::open(root.join("store").join("chat.db")).expect("reopen");
    let messages = store
        .messages_for_session("fx-stored".to_owned())
        .expect("rows");
    assert!(
        messages
            .iter()
            .any(|m| m.role == Role::User && m.content == "tell me something long"),
    );
    assert!(
        messages
            .iter()
            .any(|m| m.role == Role::System && m.content == "Operation interrupted."),
    );
    std::fs::remove_dir_all(root).ok();
}

// ── live end-to-end (feature `live-e2e`, env LIVE_GW_URL) ───────────

#[cfg(feature = "live-e2e")]
#[test]
fn live_e2e_turn_streams_steer_interrupt_persists() {
    let base_url = match std::env::var("LIVE_GW_URL") {
        Ok(url) if !url.trim().is_empty() => url,
        _ => {
            eprintln!(
                "SKIPPED: set LIVE_GW_URL (dashboard BASE url, token or no-gate mode) to run \
                 the live chat end-to-end test"
            );
            return;
        }
    };
    let dir = temp_root("live-e2e");
    let profiles = temp_root("live-e2e-profiles");
    let endpoint = ServerEndpoint::parse(&base_url).expect("LIVE_GW_URL parses");

    // The REAL per-generation credential path (SPA re-mint with the
    // stored token as fallback; loopback dashboards regenerate tokens
    // per start).
    let mint_endpoint = endpoint.clone();
    let credential = Box::new(CallbackSource::new(move |_generation| {
        let endpoint = mint_endpoint.clone();
        Box::pin(async move {
            let client = RestClient::builder(endpoint)
                .build()
                .map_err(|e| CredentialError::Rejected(e.to_string()))?;
            let token = client
                .refresh_spa_token()
                .await
                .map_err(credential_error_from_rest)?;
            Ok(Credential {
                param: WsAuthParam::Token,
                value: token,
            })
        })
    }));

    let engine = ChatEngine::with_config(EngineConfig {
        credential: Some(credential),
        ws_config: Some(WsConfig::new(base_url)),
        store_dir: Some(dir.clone().join("store")),
        profiles_dir: Some(profiles),
        ..EngineConfig::default()
    });
    let rx = engine.receiver();
    engine.activate("live-e2e");
    let connected = wait_snapshot(&rx, |s| s.can_submit, 20_000);
    assert_eq!(connected.gateway_label, "connected");

    // A long guaranteed stream: `ok`-style prompts complete before the
    // test can interrupt (fast models — 2026 glm replies in ~2s), and an
    // interrupt on an already-idle session emits no sentinel.
    engine.send(
        "Count from one to eight hundred, one number per line, with no other text",
        false,
    );
    let streamed = wait_snapshot(
        &rx,
        |s| {
            s.turning
                && s.rows.iter().any(|r| {
                    r.kind == "agent"
                        && r.status == "streaming"
                        && r.text.trim_end().chars().count() > 20
                })
        },
        60_000,
    );
    assert!(streamed.active, "the turn bound a session");
    // Steer while streaming (accepted statuses: queued|steered).
    engine.send("also mention the dashboard", true);
    wait_snapshot(
        &rx,
        |s| {
            s.rows
                .iter()
                .any(|r| r.kind == "user" && r.text == "also mention the dashboard")
        },
        30_000,
    );
    // Interrupt mid-stream (the stream is provably up: >20 chars live).
    // Real gateway close shape (T11 wire probe, 2026-10-14): the turn
    // seals via `message.complete {status:"interrupted", text:<partial>}`
    // — the desktop finalizes the partial through the standard close
    // (no SYSTEM notice for a user interrupt; the "Operation
    // interrupted…" sentinel text only appears on retry-abort closes,
    // fixture-pinned). So wait for the turn END, then assert the
    // interrupted close persisted a partial (the last streamed number
    // `800` never renders if the interrupt was accepted).
    engine.interrupt();
    let done = wait_snapshot(
        &rx,
        |s| {
            !s.turning
                && (s.rows.iter().any(|r| {
                    r.kind == "system"
                        && (r.text.starts_with("Operation interrupted")
                            || r.text == crate::chat::REPETITION_LOOP_INTERRUPTED)
                }) || s
                    .rows
                    .iter()
                    .all(|r| !(r.kind == "agent" && r.text.contains("800"))))
        },
        60_000,
    );
    let stored_id = done.stored_id.clone();
    assert!(!stored_id.is_empty());

    // Restart round trip against the REAL store.
    let reopened = Store::open(dir.join("store").join("chat.db")).expect("reopen");
    let messages = reopened
        .messages_for_session(stored_id)
        .expect("persisted rows");
    assert!(
        messages
            .iter()
            .any(|m| m.role == Role::User && m.content.contains("eight hundred")),
        "the prompt persisted"
    );
    assert!(
        messages
            .iter()
            .any(|m| m.role == Role::User && m.content == "also mention the dashboard"),
        "the steered prompt persisted"
    );
    assert!(
        messages.iter().any(|m| m.role == Role::Assistant),
        "streamed agent rows persisted"
    );
}

/// LIVE token meter (E4.6): one real turn drives the meter from
/// `session.usage`, and the meter's numbers equal an INDEPENDENT
/// `session.usage` read for the same session (second WS connection,
/// resumed by the stored id). Same env/credential path as the test above.
#[cfg(feature = "live-e2e")]
#[test]
fn live_e2e_turn_fills_the_usage_meter() {
    let base_url = match std::env::var("LIVE_GW_URL") {
        Ok(url) if !url.trim().is_empty() => url,
        _ => {
            eprintln!("SKIPPED: set LIVE_GW_URL to run the live usage-meter test");
            return;
        }
    };
    let endpoint = ServerEndpoint::parse(&base_url).expect("LIVE_GW_URL parses");
    let token_source = |endpoint: ServerEndpoint| -> Box<dyn CredentialSource> {
        Box::new(CallbackSource::new(move |_generation| {
            let endpoint = endpoint.clone();
            Box::pin(async move {
                let client = RestClient::builder(endpoint)
                    .build()
                    .map_err(|e| CredentialError::Rejected(e.to_string()))?;
                let token = client
                    .refresh_spa_token()
                    .await
                    .map_err(credential_error_from_rest)?;
                Ok(Credential {
                    param: WsAuthParam::Token,
                    value: token,
                })
            })
        }))
    };
    let dir = temp_root("live-usage");
    let engine = ChatEngine::with_config(EngineConfig {
        credential: Some(token_source(endpoint.clone())),
        ws_config: Some(WsConfig::new(base_url.clone())),
        store_dir: Some(dir.clone().join("store")),
        profiles_dir: Some(temp_root("live-usage-profiles")),
        ..EngineConfig::default()
    });
    let rx = engine.receiver();
    engine.activate("live-usage");
    let connected = wait_snapshot(&rx, |s| s.can_submit, 20_000);
    assert_eq!(connected.gateway_label, "connected");

    engine.send("Run the shell command sleep 15 with the terminal tool, then reply with the single word done", false);
    // Turn end: the agent row sealed and the turn closed.
    let done = wait_snapshot(
        &rx,
        |s| {
            !s.turning
                && s.rows
                    .iter()
                    .any(|r| r.kind == "agent" && r.status.is_empty())
        },
        120_000,
    );
    let stored = done.stored_id.clone();

    // Independent read: a second connection resumes the same stored
    // session and asks for `session.usage` by its runtime id.
    let rt = tokio::runtime::Runtime::new().expect("tokio");
    let independent = rt.block_on(async {
        let second = WsClient::spawn_boxed(
            WsConfig::new(base_url.clone()),
            token_source(endpoint.clone()),
        );
        second.connect();
        for _ in 0..200 {
            if second.is_connected() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert!(second.is_connected(), "second connection up");
        let resumed = second
            .call(
                "session.resume",
                json!({"session_id": stored, "source": DESKTOP_SESSION_SOURCE}),
            )
            .await
            .expect("session.resume");
        let runtime = resumed["session_id"]
            .as_str()
            .expect("runtime id")
            .to_owned();
        let raw = second
            .call(SESSION_USAGE.name, json!({"session_id": runtime}))
            .await
            .expect("session.usage");
        serde_json::from_value::<SessionUsageResult>(raw).expect("usage decodes")
    });
    let expected = crate::usage::meter_rows(&crate::usage::UsageSnapshot(independent));
    assert!(
        expected.iter().any(|(l, v)| l == "In" && v != "—"),
        "the independent read carries token counts: {expected:?}"
    );

    // The engine's meter converges on the same numbers (the turn-end
    // read, or a later push, may land a beat after the turn closes).
    let meter = wait_snapshot(&rx, |s| s.usage.rows == expected, 30_000);
    assert!(!meter.usage.unavailable, "the meter read succeeded");
    eprintln!("live usage meter: {:?}", meter.usage.rows);
}

/// LIVE processes-panel leg (E1.5): spawn long-running background
/// commands THROUGH real chat turns — ONE spawn per turn, because a
/// single "do this twice" prompt once returned the same tool call
/// twice and the runner dedupes identical calls (2026-10-14 agent.log)
/// — watch each row ride the panel (list + an uptime that advances),
/// kill one live (exit surfaces in the row), then the /stop
/// semantics: the global `process.stop {}` kills the rest and its
/// outcome notice persists — with NO interrupt sentinel on an idle
/// interrupt (E1.3 live fact).
#[cfg(feature = "live-e2e")]
#[test]
fn live_e2e_processes_spawn_kill_stopall() {
    let base_url = match std::env::var("LIVE_GW_URL") {
        Ok(url) if !url.trim().is_empty() => url,
        _ => {
            eprintln!(
                "SKIPPED: set LIVE_GW_URL (dashboard BASE url) to run the live processes \
                 end-to-end test"
            );
            return;
        }
    };
    let dir = temp_root("live-e2e-procs");
    let profiles = temp_root("live-e2e-procs-profiles");
    let endpoint = ServerEndpoint::parse(&base_url).expect("LIVE_GW_URL parses");

    let mint_endpoint = endpoint.clone();
    let credential = Box::new(CallbackSource::new(move |_generation| {
        let endpoint = mint_endpoint.clone();
        Box::pin(async move {
            let client = RestClient::builder(endpoint)
                .build()
                .map_err(|e| CredentialError::Rejected(e.to_string()))?;
            let token = client
                .refresh_spa_token()
                .await
                .map_err(credential_error_from_rest)?;
            Ok(Credential {
                param: WsAuthParam::Token,
                value: token,
            })
        })
    }));

    let engine = ChatEngine::with_config(EngineConfig {
        credential: Some(credential),
        ws_config: Some(WsConfig::new(base_url)),
        store_dir: Some(dir.clone().join("store")),
        profiles_dir: Some(profiles),
        ..EngineConfig::default()
    });
    let rx = engine.receiver();
    engine.activate("live-e2e-procs");
    wait_snapshot(&rx, |s| s.can_submit, 30_000);

    // The REAL background-process tool is the terminal tool's background
    // mode (the gateway's registry); a plain (foreground) terminal call
    // never registers a row (2026-10-14 probe). While a row merely runs
    // NO event arrives, so the panel surfaces it only through a poll:
    // this leg drives the SAME refresh op the page could.
    let spawn_prompt = "Use the terminal tool once with command `sleep 240` and \
         parameter background=true (background mode starts the command and returns \
         its process id immediately; never run sleep 240 in the foreground). Then \
         reply with exactly: spawned";

    // Spawn turn 1: gate on the FULL client seal — a completed TOOL ROW
    // (a pre-send snapshot ALSO says !turning, so the turn state is no
    // start gate) and then the agent row sealed (empty status). A prompt
    // submitted while the server still counts the previous turn
    // `running` takes the busy path (redirect → fallback hard interrupt
    // + durable queue, 2026-10-14 live) — never race that settle window.
    engine.send(spawn_prompt, false);
    wait_snapshot(
        &rx,
        |s| {
            s.rows
                .iter()
                .any(|r| r.kind == "tool" && r.status == "completed")
        },
        120_000,
    );
    wait_snapshot(
        &rx,
        |s| {
            s.rows
                .iter()
                .any(|r| r.kind == "agent" && r.text.contains("spawned") && r.status.is_empty())
        },
        120_000,
    );
    std::thread::sleep(Duration::from_secs(2));
    let first = poll_running_rows(&rx, &engine, 1, 45_000);
    assert!(
        first
            .processes
            .iter()
            .any(|p| p.status == "running" && p.title.contains("sleep")),
        "the first spawn turn left no running panel row: {:?}",
        first.processes
    );

    // Spawn turn 2: the same settle discipline — TWO completed tool rows
    // (turn 1's already sits in the transcript), the sealed turn-2 agent
    // row, then the margin.
    engine.send(spawn_prompt, false);
    wait_snapshot(
        &rx,
        |s| {
            s.rows
                .iter()
                .filter(|r| r.kind == "tool" && r.status == "completed")
                .count()
                >= 2
        },
        120_000,
    );
    wait_snapshot(
        &rx,
        |s| {
            s.rows
                .iter()
                .filter(|r| r.kind == "agent" && r.text.contains("spawned") && r.status.is_empty())
                .count()
                >= 2
        },
        120_000,
    );
    std::thread::sleep(Duration::from_secs(2));
    let second = poll_running_rows(&rx, &engine, 2, 45_000);
    let sleep_rows: Vec<ProcessView> = second
        .processes
        .iter()
        .filter(|p| p.status == "running" && p.title.contains("sleep"))
        .cloned()
        .collect();
    assert!(
        sleep_rows.len() >= 2,
        "two spawn turns should leave two running panel rows: {:?}",
        second.processes
    );

    // Uptime renders and ADVANCES: detail carries an uptime arm now and
    // a different one after a live second.
    let before_uptime = sleep_rows[0].detail.clone();
    std::thread::sleep(Duration::from_secs(4));
    engine.refresh_processes();
    let advanced = wait_snapshot(
        &rx,
        |s| {
            s.processes.iter().any(|p| {
                p.process_id == sleep_rows[0].process_id
                    && p.status == "running"
                    && p.detail != before_uptime
            })
        },
        10_000,
    );
    let advanced_uptime = advanced
        .processes
        .iter()
        .find(|p| p.process_id == sleep_rows[0].process_id)
        .expect("the row survives the refresh")
        .detail
        .clone();
    assert_ne!(advanced_uptime, before_uptime, "uptime advanced live");

    // Per-row kill: exact wire shape `process.kill {session_id: <active>,
    // process_id: <row>}`; the tail refresh surfaces the exit.
    let victim = &sleep_rows[0];
    engine.kill_process(&victim.process_id);
    let killed = wait_snapshot(
        &rx,
        |s| {
            s.processes
                .iter()
                .any(|p| p.process_id == victim.process_id && p.status == "exited")
        },
        30_000,
    );
    let exited_row = killed
        .processes
        .iter()
        .find(|p| p.process_id == victim.process_id)
        .expect("the killed row stays visible");
    assert!(
        exited_row.detail.contains("exit"),
        "the exit code renders on the exited row: {}",
        exited_row.detail
    );

    // The count post-kill is what /stop should report: exactly the rows
    // stop-all kills. (Exactly one here — the victim already died.)
    let expected_killed = killed
        .processes
        .iter()
        .filter(|p| p.status == "running")
        .count() as i64;
    assert_eq!(
        expected_killed, 1,
        "exactly one spawned row survives the victim kill: {:?}",
        killed.processes
    );

    // Stop-all on an IDLE session (full /stop parity): interrupt emits
    // NOTHING here, the global `process.stop {}` kills the rest, and
    // the persisted notice carries the mobile copy for the kill count.
    engine.stop_all_processes();
    let stopped = wait_snapshot(
        &rx,
        |s| s.proc_running_count == 0 && s.rows.iter().any(|r| r.kind == "system"),
        60_000,
    );
    assert!(
        stopped
            .rows
            .iter()
            .any(|r| r.kind == "system"
                && r.text == crate::chat::stop_notice_text(expected_killed)),
        "the stop-all outcome notice persists for killed={expected_killed}: {:?}",
        stopped
            .rows
            .iter()
            .filter(|r| r.kind == "system")
            .map(|r| r.text.clone())
            .collect::<Vec<_>>()
    );
    assert!(
        !stopped
            .rows
            .iter()
            .any(|r| r.kind == "system" && r.text.starts_with("Operation interrupted")),
        "an idle interrupt sent no sentinel (E1.3 live fact)"
    );
    assert!(
        stopped.processes.iter().all(|p| p.status == "exited"),
        "stop-all exited every running row"
    );
}

/// Drain+probe pump WITHOUT a deadline assert (live legs drive bounded
/// poll loops of their own; None past the limit).
#[cfg(feature = "live-e2e")]
fn try_chat_snapshot(
    rx: &Arc<Mutex<mpsc::Receiver<ChatSnapshot>>>,
    probe: impl Fn(&ChatSnapshot) -> bool,
    limit_ms: u128,
) -> Option<ChatSnapshot> {
    let deadline = std::time::Instant::now() + Duration::from_millis(limit_ms as u64);
    let mut last: Option<ChatSnapshot> = None;
    loop {
        let got = {
            let guard = rx.lock().expect("rx mutex");
            let mut drained = None;
            while let Ok(snapshot) = guard.try_recv() {
                drained = Some(snapshot);
            }
            drained
        };
        if let Some(snapshot) = got {
            last = Some(snapshot);
        }
        if let Some(snapshot) = last.clone()
            && probe(&snapshot)
        {
            return Some(snapshot);
        }
        if std::time::Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// The panel's bounded poll: drive the refresh op and pump until
/// `want` running rows render, retrying window by window.
#[cfg(feature = "live-e2e")]
fn poll_running_rows(
    rx: &Arc<Mutex<mpsc::Receiver<ChatSnapshot>>>,
    engine: &ChatEngine,
    want: usize,
    budget_ms: u128,
) -> ChatSnapshot {
    let deadline = std::time::Instant::now() + Duration::from_millis(budget_ms as u64);
    loop {
        engine.refresh_processes();
        if let Some(shown) = try_chat_snapshot(
            rx,
            |s| s.processes.iter().filter(|p| p.status == "running").count() >= want,
            5_000,
        ) {
            return shown;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "no {want} running panel rows within {budget_ms}ms of polls"
        );
    }
}

// ── processes panel (E1.3) ─────────────────────────────────────────────

/// Serializes the fixture-ops-log tests: FIXTURE_OPS is a process-wide
/// static while tests run on parallel threads.
static FX_LOG_LOCK: Mutex<()> = Mutex::new(());

fn fixture_ops_reset() {
    FIXTURE_OPS
        .lock()
        .expect("fixture ops log poisoned")
        .clear();
}

fn fixture_ops_snapshot() -> Vec<String> {
    FIXTURE_OPS
        .lock()
        .expect("fixture ops log poisoned")
        .clone()
}

fn fixture_ops_contains(line: &str) -> bool {
    fixture_ops_snapshot().iter().any(|op| op == line)
}

fn fixture_ops_position(line: &str) -> Option<usize> {
    fixture_ops_snapshot().iter().position(|op| op == line)
}

fn find_proc<'snap>(snapshot: &'snap ChatSnapshot, process_id: &str) -> Option<&'snap ProcessView> {
    snapshot
        .processes
        .iter()
        .find(|p| p.process_id == process_id)
}

/// Fixture panel: the seeded registry lists 3 rows and the panel-open
/// refresh rides `process.list {"session_id": <active>}` — the exact
/// wire shape, proven through the fixture-op log (no sockets; T8
/// fixture discipline).
#[test]
fn fixture_processes_list_the_registry_with_exact_params() {
    let _guard = FX_LOG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    fixture_ops_reset();
    let engine = ChatEngine::with_config(EngineConfig::default());
    let rx = engine.receiver();
    engine.start_fixture();
    let first = wait_snapshot(&rx, |s| s.processes.len() == 3, 5_000);
    assert_eq!(first.proc_running_count, 2);
    // Title derivation (ProcessInfo.title parity).
    assert_eq!(
        find_proc(&first, "fx-proc-1").expect("row 1").title,
        "watch -n1 date"
    );
    // Detail derivation (ProcessInspectionCard.subtitle parity + deskop exit code).
    let p1 = find_proc(&first, "fx-proc-1").expect("row 1");
    assert_eq!(p1.detail, "pid 101 · 1m 5s · /tmp/demo");
    assert_eq!(p1.status, "running");
    assert!(p1.tail.contains("10:59:00"));
    let p2 = find_proc(&first, "fx-proc-2").expect("row 2");
    assert!(p2.scoped, "session_scoped rows flag the cue");
    assert_eq!(p2.title, "python -u -m hermes.stream");
    let p3 = find_proc(&first, "fx-proc-3").expect("row 3");
    assert_eq!(p3.status, "exited");
    assert_eq!(p3.detail, "pid 103 · 6m 40s · exit 0");
    // The explicit refresh op rides the exact wire params.
    engine.refresh_processes();
    wait_snapshot(
        &rx,
        |_| fixture_ops_contains(r#"process.list {"session_id":"fx-runtime"}"#),
        5_000,
    );
    assert!(fixture_ops_contains(
        r#"process.list {"session_id":"fx-runtime"}"#
    ));
}

/// Card Q9: fixture prompts answer by their own ids and leave the list.
#[test]
fn fixture_prompts_answer_and_remove_through_the_wire_log() {
    let _guard = FX_LOG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    fixture_ops_reset();
    let engine = ChatEngine::with_config(EngineConfig::default());
    let rx = engine.receiver();
    engine.start_fixture();
    wait_snapshot(&rx, |s| s.can_submit, 5_000);
    engine.start_fixture_prompts();
    let open = wait_snapshot(&rx, |s| s.prompts.len() == 3, 5_000);
    assert_eq!(open.prompts[0].id, "fx-approval-1");
    assert_eq!(open.prompts[1].id, "fx-clarify-1");
    assert_eq!(open.prompts[2].id, "fx-batch-1");

    // A choice the approval does not offer is refused; the card stays.
    engine.answer_approval("fx-approval-1", "bogus");
    let refused = wait_snapshot(
        &rx,
        |s| s.rows.iter().any(|r| r.text.contains("is not offered")),
        5_000,
    );
    assert!(refused.prompts.iter().any(|p| p.id == "fx-approval-1"));

    // An offered choice answers the server request by its own id.
    engine.answer_approval("fx-approval-1", "once");
    let after_approval = wait_snapshot(&rx, |s| s.prompts.len() == 2, 5_000);
    assert_eq!(after_approval.prompts[0].id, "fx-clarify-1");
    let approval_body = json!({"id": "fx-approval-1", "result": {"choice": "once", "all": false}});
    assert!(fixture_ops_contains(&format!(
        "server.respond {approval_body}"
    )));

    // Free text answers the clarify with the single-question `answer` body.
    engine.answer_clarify("fx-clarify-1", "  dev  ");
    wait_snapshot(
        &rx,
        |s| s.prompts.len() == 1 && s.prompts[0].id == "fx-batch-1",
        5_000,
    );
    let clarify_body = json!({"id": "fx-clarify-1", "result": {"answer": "dev"}});
    assert!(fixture_ops_contains(&format!(
        "server.respond {clarify_body}"
    )));
}

#[test]
fn fixture_batch_submit_locks_each_open_question_canonically() {
    // Canonical gateway (the fixture default): one clarify.lock per OPEN
    // question with its answer; the locked q0 is not sent again; the
    // legacy `server.respond {answers}` body never goes out.
    let _guard = FX_LOG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    fixture_ops_reset();
    let engine = ChatEngine::with_config(EngineConfig::default());
    let rx = engine.receiver();
    engine.start_fixture();
    wait_snapshot(&rx, |s| s.can_submit, 5_000);
    engine.start_fixture_prompts();
    wait_snapshot(&rx, |s| s.prompts.len() == 3, 5_000);

    engine.toggle_clarify_choice("fx-batch-1", "q1", "lint");
    engine.set_clarify_text("fx-batch-1", "q2", "  fix docs  ");
    engine.submit_clarify("fx-batch-1");
    // A second submit queued behind the first is single-flight: the
    // first lock run has not settled yet, so it sends nothing.
    engine.submit_clarify("fx-batch-1");
    wait_snapshot(
        &rx,
        |s| !s.prompts.iter().any(|p| p.id == "fx-batch-1"),
        5_000,
    );
    let lock_lines = fixture_ops_snapshot()
        .iter()
        .filter(|op| op.starts_with("clarify.lock"))
        .count();
    assert_eq!(lock_lines, 2, "one lock per open question, once");

    // The lock carries the SERVER request id (mobile ChatClarifyDelegate).
    assert!(fixture_ops_contains(&format!(
        "clarify.lock {}",
        json!({"request_id": "fx-batch-1", "question_id": "q1", "answer": "lint"})
    )));
    assert!(fixture_ops_contains(&format!(
        "clarify.lock {}",
        json!({"request_id": "fx-batch-1", "question_id": "q2", "answer": "fix docs"})
    )));
    let ops = fixture_ops_snapshot();
    assert!(
        !ops.iter()
            .any(|op| op.starts_with("clarify.lock") && op.contains("\"q0\"")),
        "the server-locked question is never re-sent: {ops:?}"
    );
    assert!(
        !ops.iter()
            .any(|op| op.starts_with("server.respond") && op.contains("fx-batch-1")),
        "no legacy batch body: {ops:?}"
    );
}

#[test]
fn fixture_batch_submit_legacy_keeps_the_answers_body() {
    let _guard = FX_LOG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    fixture_ops_reset();
    let engine = ChatEngine::with_config(EngineConfig {
        legacy_clarify: true,
        ..EngineConfig::default()
    });
    let rx = engine.receiver();
    engine.start_fixture();
    wait_snapshot(&rx, |s| s.can_submit, 5_000);
    engine.start_fixture_prompts();
    wait_snapshot(&rx, |s| s.prompts.len() == 3, 5_000);

    engine.toggle_clarify_choice("fx-batch-1", "q1", "lint");
    engine.set_clarify_text("fx-batch-1", "q2", "  fix docs  ");
    engine.submit_clarify("fx-batch-1");
    wait_snapshot(
        &rx,
        |s| !s.prompts.iter().any(|p| p.id == "fx-batch-1"),
        5_000,
    );
    let body = json!({
        "id": "fx-batch-1",
        "result": {"answers": {"q0": "main", "q1": "lint", "q2": "fix docs"}}
    });
    assert!(fixture_ops_contains(&format!("server.respond {body}")));
    assert!(
        !fixture_ops_snapshot()
            .iter()
            .any(|op| op.starts_with("clarify.lock")),
        "a legacy gateway never sees clarify.lock"
    );
}

#[test]
fn fixture_canonical_single_answer_echoes_the_generation_fence() {
    // An owner prompt (clarify.request + execution_generation, no server
    // request id) answers through clarify.respond with exactly the four
    // canonical keys (mobile canonicalClarifyRespondParams).
    let _guard = FX_LOG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    fixture_ops_reset();
    let engine = ChatEngine::with_config(EngineConfig::default());
    let rx = engine.receiver();
    engine.start_fixture();
    wait_snapshot(&rx, |s| s.can_submit, 5_000);
    let mut prompt = clarify_prompt(
        None,
        Some("pr-1".to_owned()),
        &[ClarifyQuestion {
            qid: "q0".to_owned(),
            question: "Which branch?".to_owned(),
            choices: Some(vec!["main".to_owned(), "dev".to_owned()]),
            multi_select: false,
        }],
        None,
    )
    .expect("one question");
    if let PromptKind::Clarify(clarify) = &mut prompt.kind {
        clarify.execution_generation = Some(7);
    }
    engine.fixture_event(GatewayEvent::PromptRequested {
        prompt: Box::new(prompt),
    });
    wait_snapshot(&rx, |s| s.prompts.iter().any(|p| p.id == "pr-1"), 5_000);

    engine.answer_clarify("pr-1", " dev ");
    wait_snapshot(&rx, |s| !s.prompts.iter().any(|p| p.id == "pr-1"), 5_000);
    let line = fixture_ops_snapshot()
        .into_iter()
        .find(|op| op.starts_with("clarify.respond "))
        .expect("a clarify.respond went out");
    let params: Value =
        serde_json::from_str(line.trim_start_matches("clarify.respond ")).expect("json body");
    assert_eq!(params["execution_generation"], json!(7));
    assert_eq!(params["prompt_id"], json!("pr-1"));
    assert_eq!(params["answer"], json!("dev"));
    assert!(params["session_id"].is_string());
    for legacy in ["response", "question_id", "clarify_id", "request_id"] {
        assert!(params.get(legacy).is_none(), "no legacy key {legacy}");
    }
}

#[test]
fn fixture_clarify_settled_closes_the_card_for_good() {
    let _guard = FX_LOG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    fixture_ops_reset();
    let engine = ChatEngine::with_config(EngineConfig::default());
    let rx = engine.receiver();
    engine.start_fixture();
    wait_snapshot(&rx, |s| s.can_submit, 5_000);
    engine.start_fixture_prompts();
    wait_snapshot(&rx, |s| s.prompts.len() == 3, 5_000);

    engine.fixture_event(GatewayEvent::ClarifySettled {
        request_id: Some("fx-clarify-req-1".to_owned()),
    });
    wait_snapshot(
        &rx,
        |s| !s.prompts.iter().any(|p| p.id == "fx-clarify-1"),
        5_000,
    );

    // A replay of the settled request is never re-shown (#1779); a fresh
    // sentinel request behind it proves the replay was processed first.
    let replay = clarify_prompt(
        Some("fx-clarify-1".to_owned()),
        Some("fx-clarify-req-1".to_owned()),
        &[ClarifyQuestion {
            qid: "q0".to_owned(),
            question: "Which branch should the fixture use?".to_owned(),
            choices: Some(vec!["main".to_owned(), "dev".to_owned()]),
            multi_select: false,
        }],
        None,
    );
    engine.fixture_event(GatewayEvent::PromptRequested {
        prompt: Box::new(replay.expect("one question")),
    });
    let sentinel = clarify_prompt(
        None,
        Some("fx-sentinel-req".to_owned()),
        &[ClarifyQuestion {
            qid: "q0".to_owned(),
            question: "Sentinel?".to_owned(),
            choices: None,
            multi_select: false,
        }],
        None,
    );
    engine.fixture_event(GatewayEvent::PromptRequested {
        prompt: Box::new(sentinel.expect("one question")),
    });
    let after = wait_snapshot(
        &rx,
        |s| s.prompts.iter().any(|p| p.id == "fx-sentinel-req"),
        5_000,
    );
    assert!(
        !after.prompts.iter().any(|p| p.id == "fx-clarify-1"),
        "a settled clarify stays closed"
    );
}

#[test]
fn fixture_reconnect_reattaches_open_clarify_and_filters_other_sessions() {
    // Card t_67bb7850: a clarify parked on the gateway for the bound session
    // comes back after a drop (session.resume re-delivery), and a clarify
    // for another session is filtered out on the same reconnect.
    let _guard = FX_LOG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    fixture_ops_reset();
    let clarify_params = |session: &str, request: &str, question: &str| {
        json!({
            "session_id": session,
            "request_id": request,
            "questions": [{"qid": "q0", "question": question}],
        })
    };
    *FIXTURE_OPEN_REQUESTS.lock().expect("open requests") = vec![
        (
            "gw-other".to_owned(),
            "clarify".to_owned(),
            clarify_params("rt-other-session", "other-req", "Not this session?"),
        ),
        (
            "gw-clarify".to_owned(),
            "clarify".to_owned(),
            clarify_params(FX_RUNTIME_ID, "clarify-req", "Which branch?"),
        ),
    ];

    let engine = ChatEngine::with_config(EngineConfig::default());
    let rx = engine.receiver();
    engine.start_fixture();
    wait_snapshot(&rx, |s| s.can_submit, 5_000);

    // The drop: the parked requests never reached the client.
    engine.fixture_status(ConnectionStatus::Reconnecting);
    // Reconnect with the bound session: the engine resumes and re-attaches.
    engine.fixture_status(ConnectionStatus::Connected);
    let after = wait_snapshot(
        &rx,
        |s| s.prompts.iter().any(|p| p.id == "gw-clarify"),
        5_000,
    );
    assert!(
        !after.prompts.iter().any(|p| p.id == "gw-other"),
        "a clarify for another session is filtered on reconnect"
    );

    let resume = fixture_ops_snapshot()
        .into_iter()
        .find(|op| op.starts_with("session.resume "))
        .expect("the reconnect issued session.resume");
    let params: Value =
        serde_json::from_str(resume.trim_start_matches("session.resume ")).expect("json body");
    assert_eq!(params["session_id"], json!(FX_STORED_ID));
    assert_eq!(params["omit_messages"], json!(true));

    *FIXTURE_OPEN_REQUESTS.lock().expect("open requests") = Vec::new();
}

#[test]
fn fixture_activate_shows_no_profile_error() {
    // The chat page calls activate("") on load; in fixture mode (--demo)
    // that must not replace the fixture with the "No saved connection
    // profile" error (card t_517f88be bug 4).
    let _guard = FX_LOG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    fixture_ops_reset();
    let engine = ChatEngine::with_config(EngineConfig::default());
    let rx = engine.receiver();
    engine.start_fixture();
    wait_snapshot(&rx, |s| s.can_submit, 5_000);
    engine.activate("");
    engine.start_fixture_prompts();
    let snap = wait_snapshot(&rx, |s| s.prompts.len() == 3, 5_000);
    assert_eq!(snap.error, "");
}

#[test]
fn model_reset_sends_config_set_and_never_a_prompt() {
    let _guard = FX_LOG_LOCK.lock().expect("fx log lock poisoned");
    fixture_ops_reset();
    let engine = ChatEngine::with_config(EngineConfig::default());
    let rx = engine.receiver();
    engine.start_fixture();
    wait_snapshot(&rx, |s| s.can_submit, 5_000);
    engine.send("/model reset", false);
    let done = wait_snapshot(
        &rx,
        |s| {
            s.rows.iter().any(|r| {
                r.kind == "system" && r.text == "Session model reset to the configured default."
            })
        },
        5_000,
    );
    assert_eq!(done.error, "");
    assert!(
        fixture_ops_contains(r#"config.set {"key":"model","value":"reset"}"#),
        "the reset is one config.set on key model"
    );
    assert!(
        !fixture_ops_snapshot()
            .iter()
            .any(|op| op.starts_with("prompt.submit") || op.starts_with("session.create")),
        "a slash line never reaches the model"
    );
}

#[test]
fn fixture_clarify_refuses_an_empty_answer() {
    let _guard = FX_LOG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    fixture_ops_reset();
    let engine = ChatEngine::with_config(EngineConfig::default());
    let rx = engine.receiver();
    engine.start_fixture();
    wait_snapshot(&rx, |s| s.can_submit, 5_000);
    engine.start_fixture_prompts();
    wait_snapshot(&rx, |s| s.prompts.len() == 3, 5_000);
    engine.answer_clarify("fx-clarify-1", "   ");
    let still = wait_snapshot(
        &rx,
        |s| s.rows.iter().any(|r| r.text.contains("Type an answer")),
        5_000,
    );
    assert!(still.prompts.iter().any(|p| p.id == "fx-clarify-1"));
    assert!(
        !fixture_ops_contains("server.respond"),
        "nothing sent for an empty answer"
    );
}

/// Card t_e5756aea: a choice click or a typed answer leaves exactly one
/// same-id answer frame carrying the value. A second answer for the same card
/// while the first is in flight is refused, and the Answered row appears only
/// after the send has settled.
#[test]
fn fixture_clarify_answer_sends_one_frame_and_records_after_settle() {
    let _guard = FX_LOG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    fixture_ops_reset();
    let engine = ChatEngine::with_config(EngineConfig::default());
    let rx = engine.receiver();
    engine.start_fixture();
    wait_snapshot(&rx, |s| s.can_submit, 5_000);
    engine.start_fixture_prompts();
    wait_snapshot(&rx, |s| s.prompts.len() == 3, 5_000);

    engine.answer_clarify("fx-clarify-1", "release/2.0");
    engine.answer_clarify("fx-clarify-1", "main");
    let settled = wait_snapshot(
        &rx,
        |s| {
            !s.prompts.iter().any(|p| p.id == "fx-clarify-1")
                && s.rows.iter().any(|r| r.text.contains("Answered"))
        },
        5_000,
    );

    let frames: Vec<String> = fixture_ops_snapshot()
        .into_iter()
        .filter(|op| op.starts_with("server.respond") && op.contains("fx-clarify-1"))
        .collect();
    assert_eq!(
        frames,
        vec![
            r#"server.respond {"id":"fx-clarify-1","result":{"answer":"release/2.0"}}"#.to_owned()
        ],
        "exactly one answer frame, carrying the chosen value"
    );
    assert!(
        settled
            .rows
            .iter()
            .any(|r| r.text.contains("Answered") && r.text.contains("release/2.0")),
        "the Answered row names the value that was sent"
    );
}

/// Card t_e5756aea: a reply that settles after the gateway closed the card
/// (expired or cancelled) never records an Answered row, and a failed send keeps
/// the card open with a notice instead of recording an answer.
#[test]
fn fixture_clarify_late_or_failed_reply_never_records_answered() {
    let _guard = FX_LOG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    fixture_ops_reset();
    let engine = ChatEngine::with_config(EngineConfig::default());
    let rx = engine.receiver();
    engine.start_fixture();
    wait_snapshot(&rx, |s| s.can_submit, 5_000);
    engine.start_fixture_prompts();
    wait_snapshot(&rx, |s| s.prompts.len() == 3, 5_000);

    // The gateway settles (closes) the card before the reply's ack lands.
    engine.fixture_event(GatewayEvent::ClarifySettled {
        request_id: Some("fx-clarify-req-1".to_owned()),
    });
    wait_snapshot(
        &rx,
        |s| !s.prompts.iter().any(|p| p.id == "fx-clarify-1"),
        5_000,
    );
    let _ = engine.ops.send(Inbox::Op(ChatOp::PromptSettled {
        prompt_id: "fx-clarify-1".to_owned(),
        record: "Answered “late”: too late".to_owned(),
        error: None,
    }));
    // A sentinel request behind the late settle proves it was processed.
    let sentinel = clarify_prompt(
        None,
        Some("fx-late-sentinel".to_owned()),
        &[ClarifyQuestion {
            qid: "q0".to_owned(),
            question: "Sentinel?".to_owned(),
            choices: None,
            multi_select: false,
        }],
        None,
    );
    engine.fixture_event(GatewayEvent::PromptRequested {
        prompt: Box::new(sentinel.expect("one question")),
    });
    let after = wait_snapshot(
        &rx,
        |s| s.prompts.iter().any(|p| p.id == "fx-late-sentinel"),
        5_000,
    );
    assert!(
        !after.rows.iter().any(|r| r.text.contains("too late")),
        "a card closed in flight never shows as answered"
    );
}

/// Card t_e5756aea: a failed send keeps the card open and says why, and no
/// Answered row is written.
#[test]
fn fixture_clarify_failed_send_keeps_the_card_open() {
    let _guard = FX_LOG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    fixture_ops_reset();
    let engine = ChatEngine::with_config(EngineConfig::default());
    let rx = engine.receiver();
    engine.start_fixture();
    wait_snapshot(&rx, |s| s.can_submit, 5_000);
    engine.start_fixture_prompts();
    wait_snapshot(&rx, |s| s.prompts.len() == 3, 5_000);

    let _ = engine.ops.send(Inbox::Op(ChatOp::PromptSettled {
        prompt_id: "fx-clarify-1".to_owned(),
        record: String::new(),
        error: Some("connection closed".to_owned()),
    }));
    let shown = wait_snapshot(
        &rx,
        |s| {
            s.rows
                .iter()
                .any(|r| r.text.contains("Could not send the answer"))
        },
        5_000,
    );
    assert!(shown.prompts.iter().any(|p| p.id == "fx-clarify-1"));
    assert!(!shown.rows.iter().any(|r| r.text.contains("Answered")));
}

/// kill → ack → auto re-sync: `process.kill` carries BOTH the session id
/// (derived from the live binding) and the row's stable process id, and
/// the tail `process.list` re-syncs the row to exited.
#[test]
fn fixture_kill_sends_the_exact_params_and_refreshes() {
    let _guard = FX_LOG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    fixture_ops_reset();
    let engine = ChatEngine::with_config(EngineConfig::default());
    let rx = engine.receiver();
    engine.start_fixture();
    wait_snapshot(&rx, |s| s.processes.len() == 3, 5_000);
    engine.kill_process("fx-proc-2");
    let refreshed = wait_snapshot(
        &rx,
        |s| {
            s.proc_running_count == 1
                && find_proc(s, "fx-proc-2").is_some_and(|p| p.status == "exited")
        },
        5_000,
    );
    // The refreshed row keeps the cwd (the registry reported it; the
    // subtitle joins only the parts the gateway reported) + the kill
    // exit code — the QML smoke asserts the same shape.
    assert_eq!(
        find_proc(&refreshed, "fx-proc-2").expect("row 2").detail,
        "pid 102 · 12s · /work · exit 143"
    );
    // Wire shape + ordering: the kill is followed by the re-sync list.
    let kill_pos = fixture_ops_position(
        r#"process.kill {"process_id":"fx-proc-2","session_id":"fx-runtime"}"#,
    )
    .expect("kill line recorded with session_id + process_id");
    let list_pos = fixture_ops_snapshot()[..=kill_pos]
        .iter()
        .rposition(|op| *op == r#"process.list {"session_id":"fx-runtime"}"#);
    assert!(
        list_pos.is_none(),
        "the re-sync list must come AFTER the kill"
    );
    assert!(
        fixture_ops_snapshot()
            .get(kill_pos + 1)
            .is_some_and(|op| op == r#"process.list {"session_id":"fx-runtime"}"#),
        "the auto re-sync follows the kill"
    );
}

/// An unknown process id kills nothing: not_found result, the list
/// unchanged (mobile kill catch parity).
#[test]
fn fixture_kill_unknown_process_keeps_the_rows() {
    let _guard = FX_LOG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    fixture_ops_reset();
    let engine = ChatEngine::with_config(EngineConfig::default());
    let rx = engine.receiver();
    engine.start_fixture();
    let before = wait_snapshot(&rx, |s| s.processes.len() == 3, 5_000);
    engine.kill_process("fx-nope");
    let after = wait_snapshot(
        &rx,
        |_| {
            fixture_ops_contains(
                r#"process.kill {"process_id":"fx-nope","session_id":"fx-runtime"}"#,
            )
        },
        5_000,
    );
    assert_eq!(after.processes, before.processes, "rows stay untouched");
    assert_eq!(after.proc_running_count, 2);
}

/// `/stop` parity: interrupt (fixture sentinel) + the GLOBAL
/// `process.stop` with the params object `{}` — session_id OMITTED —
/// then every running row exits and the outcome lands as a system
/// notice with the mobile copy.
#[test]
fn fixture_stop_all_sends_the_global_shape_and_notices() {
    let _guard = FX_LOG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    fixture_ops_reset();
    let engine = ChatEngine::with_config(EngineConfig::default());
    let rx = engine.receiver();
    engine.start_fixture();
    wait_snapshot(&rx, |s| s.processes.len() == 3, 5_000);
    engine.stop_all_processes();
    let after = wait_snapshot(
        &rx,
        |s| {
            s.proc_running_count == 0
                && s.rows
                    .iter()
                    .any(|r| r.kind == "system" && r.text == "Stopped 2 background processes.")
        },
        5_000,
    );
    assert!(
        fixture_ops_contains("process.stop {}"),
        "stop-all omits session_id"
    );
    assert!(
        !fixture_ops_snapshot()
            .iter()
            .any(|op| op.contains("process.stop") && op != "process.stop {}"),
        "no session-scoped stop shape is ever sent"
    );
    // Rows keep the exited state (desktop Display spec: no filtering).
    assert_eq!(
        after
            .processes
            .iter()
            .filter(|p| p.status == "exited")
            .count(),
        3
    );
    // /stop on an IDLE session: the REAL gateway emits NOTHING for an
    // idle interrupt (live-e2e fact: an already-idle interrupt sends no
    // sentinel) — only the stop-all outcome notice lands.
    assert!(
        !after
            .rows
            .iter()
            .any(|r| r.kind == "system" && r.text == "Operation interrupted."),
        "an idle /stop must not emit the interrupt sentinel"
    );

    // ── live second leg: /stop DURING a streamed turn ──
    // mobile stopSessionAndProcesses parity: the live turn goes through
    // the SAME composer-Stop path (interrupted-close sentinel becomes
    // the SYSTEM notice), the turn's remaining canned stream events
    // never land (real gateway cancels the model call — no "The answer"
    // final), and the stale registry still answers process.stop.
    engine.send("stop the live leg", false);
    wait_snapshot(&rx, |s| s.turning, 5_000);
    engine.stop_all_processes();
    // ONE final-state wait: interrupt notice + global-stop notice +
    // zero running rows ALL ride the same post-stop snapshot.
    let live: ChatSnapshot = wait_snapshot(
        &rx,
        |s| {
            s.proc_running_count == 0
                && s.rows
                    .iter()
                    .any(|r| r.kind == "system" && r.text == "Operation interrupted.")
                && s.rows
                    .iter()
                    .any(|r| r.kind == "system" && r.text == "No background processes to stop.")
        },
        5_000,
    );
    assert!(
        !live.rows.iter().any(|r| r.text.contains("The answer")),
        "the interrupted turn's canned final never lands (residue drop)"
    );
    assert!(
        !live
            .rows
            .iter()
            .any(|r| r.kind == "agent" && r.status == "streaming"),
        "no stream row survives the /stop interrupt"
    );
    // Each stop-all rode the global shape — exactly once per stop.
    assert_eq!(
        fixture_ops_snapshot()
            .iter()
            .filter(|op| *op == "process.stop {}")
            .count(),
        2,
        "one global process.stop per stop-all"
    );
}

/// Q11: a slash line never reaches the model. Unknown and deferred
/// commands are notices that send nothing; `/help` lists the menu; a
/// gateway command goes to `slash.exec` with the line minus its slash.
#[test]
fn slash_lines_route_locally_or_to_the_gateway_and_never_prompt() {
    let _guard = FX_LOG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    fixture_ops_reset();
    let engine = ChatEngine::with_config(EngineConfig::default());
    let rx = engine.receiver();
    engine.start_fixture();
    wait_snapshot(&rx, |_| true, 5_000);

    engine.send("/bogus thing", false);
    let unknown = wait_snapshot(
        &rx,
        |s| {
            s.rows.iter().any(|r| {
                r.kind == "system" && r.text == "Unknown command /bogus — type / to see commands"
            })
        },
        5_000,
    );
    assert!(
        !unknown
            .rows
            .iter()
            .any(|r| r.kind == "user" && r.text.contains("/bogus")),
        "an unknown command is never sent as a prompt"
    );

    // Q23: `/model <value>` is a session switch (the fixture acknowledges it).
    engine.send("/model gpt-x", false);
    wait_snapshot(
        &rx,
        |s| {
            s.rows
                .iter()
                .any(|r| r.kind == "system" && r.text == "Session model changed.")
        },
        5_000,
    );

    engine.send("/help", false);
    let help = wait_snapshot(
        &rx,
        |s| {
            s.rows
                .iter()
                .any(|r| r.kind == "system" && r.text.starts_with("Slash commands:"))
        },
        5_000,
    );
    let help_text = help
        .rows
        .iter()
        .find(|r| r.kind == "system" && r.text.starts_with("Slash commands:"))
        .map(|r| r.text.clone())
        .unwrap_or_default();
    assert!(
        help_text.contains("/usage — Show token usage"),
        "{help_text}"
    );
    // The desktop's own /model and /reasoning rows are listed; a deferred
    // name (here /fork) stays out of the menu.
    assert!(
        help_text.contains("/model [model|reset] — "),
        "the model row is listed: {help_text}"
    );
    assert!(
        help_text.contains("/reasoning [level] — "),
        "the reasoning row is listed: {help_text}"
    );

    engine.send("/usage 7d", false);
    let ran = wait_snapshot(
        &rx,
        |s| {
            s.rows
                .iter()
                .any(|r| r.kind == "system" && r.text == "fixture: /usage ran")
        },
        5_000,
    );
    assert!(
        fixture_ops_contains("slash.exec {\"command\":\"usage 7d\"}"),
        "a gateway command rides slash.exec without its slash: {:?}",
        fixture_ops_snapshot()
    );
    // Typed slash lines never create a user row: none of them was sent.
    assert!(
        !ran.rows
            .iter()
            .any(|r| r.kind == "user" && r.text.starts_with('/')),
        "no slash line is stored as a user prompt"
    );

    // Suggestions come from the same catalog the route uses.
    let rows = engine.slash_suggest("/us");
    assert_eq!(rows.first().map(|e| e.name.as_str()), Some("/usage"));
}

/// The locked-architecture event trigger: a `background.complete` push
/// re-lists the panel (event-driven only — no cadence).
#[test]
fn background_complete_triggers_the_event_driven_relist() {
    let _guard = FX_LOG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    fixture_ops_reset();
    let engine = ChatEngine::with_config(EngineConfig::default());
    let rx = engine.receiver();
    engine.start_fixture();
    wait_snapshot(&rx, |s| s.processes.len() == 3, 5_000);
    let lists_before = fixture_ops_snapshot()
        .iter()
        .filter(|op| op.starts_with("process.list "))
        .count();
    engine.fixture_event(GatewayEvent::BackgroundComplete);
    wait_snapshot(
        &rx,
        |_| {
            fixture_ops_snapshot()
                .iter()
                .filter(|op| op.starts_with("process.list "))
                .count()
                == lists_before + 1
        },
        5_000,
    );
}

/// The fixture_event seed seam MUST be fixture-gated — a live session
/// (no fixture mode) never sees canned events.
#[test]
fn canned_events_drop_outside_fixture_mode() {
    let engine = ChatEngine::with_config(EngineConfig::default());
    let rx = engine.receiver();
    // The constructor sends nothing (the engine flushes only on
    // PROCESSED messages) — so the canned events go FIRST, and the
    // drain races nothing: outside fixture mode they must not produce
    // a snapshot.
    engine.fixture_event(GatewayEvent::BackgroundComplete);
    engine.fixture_event(GatewayEvent::MessageComplete {
        text: "canned".into(),
        reasoning: None,
        completion_id: None,
        usage: None,
    });
    // The FIRST inbox message flushes the engine's constructor-seeded
    // dirty=true baseline (default state — not canned content). Take it
    // once, drain fully; beyond that point the dropped canned
    // deliveries must produce NO further snapshot (dirty stays false).
    wait_snapshot(&rx, |_| true, 5_000);
    while rx.lock().expect("rx mutex").try_recv().is_ok() {}
    std::thread::sleep(Duration::from_millis(250));
    assert!(
        rx.lock().expect("rx mutex").try_recv().is_err(),
        "no snapshot from a canned event outside fixture mode"
    );
}

/// Tolerant process.list decode (E1.3 rule): absent `processes` →
/// EMPTY list, never an error (fixture ugliness pre-recorded in E1.1).
#[test]
fn process_list_decode_is_tolerant() {
    // Absent key.
    let none = core::process_views(
        &serde_json::from_value::<ProcessListResult>(json!({}))
            .expect("{} decodes")
            .processes
            .unwrap_or_default(),
    );
    assert!(none.is_empty());
    // Wrong-shape result (not an object) still yields empty, no error.
    let garbage: Value = json!("not-an-object");
    let decoded: ProcessListResult = serde_json::from_value(garbage).unwrap_or_default();
    assert!(decoded.processes.is_none());
    // A bare row (only the required session_id) renders the fallbacks.
    let views = core::process_views(&[serde_json::from_value::<ProcessEntry>(json!({
        "session_id": "p1"
    }))
    .expect("bare entry decodes")]);
    assert_eq!(views.len(), 1);
    assert_eq!(views[0].title, "background process");
    assert_eq!(views[0].status, "running");
    assert!(views[0].detail.is_empty());
    assert!(!views[0].scoped);
    // Unknown extra keys stay tolerated (additionalProperties: true).
    let extras: ProcessEntry = serde_json::from_value(json!({
        "session_id": "p2",
        "owner_task_id": "t1",
        "completion_reason": "done"
    }))
    .expect("extras tolerated");
    assert_eq!(extras.session_id.as_deref(), Some("p2"));
}

/// Uptime + notice copy exact shapes (mobile parity, pinned).
#[test]
fn uptime_and_stop_notice_formats() {
    use crate::chat::{format_process_uptime, stop_notice_text};
    assert_eq!(format_process_uptime(0), "0s");
    assert_eq!(format_process_uptime(12), "12s");
    assert_eq!(format_process_uptime(65), "1m 5s");
    assert_eq!(format_process_uptime(400), "6m 40s");
    assert_eq!(format_process_uptime(3600), "1h 0m");
    assert_eq!(stop_notice_text(0), "No background processes to stop.");
    assert_eq!(stop_notice_text(1), "Stopped 1 background process.");
    assert_eq!(stop_notice_text(2), "Stopped 2 background processes.");
}

/// Q23: the picker's choices reach the engine. A model switch sets the
/// session label, and the reasoning rule follows that model's capabilities:
/// a level the rule refuses is dropped, an offered one is written and shown.
/// A typed `/model` asks the screen for the model picker, once per request.
#[test]
fn fixture_model_and_reasoning_pickers_drive_the_rule() {
    let _guard = FX_LOG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    fixture_ops_reset();
    let engine = ChatEngine::with_config(EngineConfig::default());
    let rx = engine.receiver();
    engine.start_fixture();
    wait_snapshot(&rx, |_| true, 5_000);

    // The catalog rows come from the fixture's model.options answer.
    assert_eq!(engine.model_rows("", "").len(), 3);
    assert_eq!(engine.model_rows("plain", "")[0]["model"], "plain-y");

    // A bare /model asks the screen for the picker.
    engine.send("/model", false);
    let asked = wait_snapshot(&rx, |s| s.picker_request.starts_with("model#"), 5_000);
    let request = asked.picker_request.clone();

    // A model without a reasoning parameter: the pill says so, nothing offered.
    engine.set_session_model("nous", "plain-y");
    let plain = wait_snapshot(
        &rx,
        |s| s.session_model.as_deref() == Some("nous/plain-y"),
        5_000,
    );
    assert!(!plain.reasoning.rule.supported);
    assert_eq!(plain.reasoning.pill_label(), "No reasoning");
    assert!(plain.reasoning.rule.levels.is_empty());

    // Reasoning that cannot be turned off: "none" is not offered.
    engine.set_session_model("nous", "glm-x");
    let glm = wait_snapshot(
        &rx,
        |s| s.session_model.as_deref() == Some("nous/glm-x"),
        5_000,
    );
    assert_eq!(glm.reasoning.rule.levels.len(), 7);
    assert!(!glm.reasoning.rule.levels.contains(&"none"));

    // The refused level is dropped; an offered one is written and shown.
    engine.set_reasoning("none");
    engine.set_reasoning("high");
    let set = wait_snapshot(&rx, |s| s.reasoning.level.as_deref() == Some("high"), 5_000);
    assert_eq!(set.reasoning.pill_label(), "High");
    assert!(set.reasoning.pending.is_none());
    assert_eq!(set.picker_request, request, "one request, not repeated");

    let ops = fixture_ops_snapshot();
    assert!(
        ops.iter()
            .any(|op| op.contains("reasoning") && op.contains("high")),
        "the picker's level was written: {ops:?}"
    );
    assert!(
        !ops.iter().any(|op| op.contains("none")),
        "a refused level is never written: {ops:?}"
    );
}

/// Poll the fixture ops log until `done` holds (the engine task writes it
/// asynchronously); false on timeout.
fn wait_fixture_ops(done: impl Fn(&[String]) -> bool) -> bool {
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        if done(&fixture_ops_snapshot()) {
            return true;
        }
        if std::time::Instant::now() > deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// QoL model picker, empty chat: a pick is kept pending and shows in the header
/// at once; nothing is written until the first send, and that write lands
/// (`config.set`) before the prompt is submitted.
#[test]
fn fixture_empty_chat_pick_is_applied_before_the_first_send() {
    let _guard = FX_LOG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    fixture_ops_reset();
    let engine = ChatEngine::with_config(EngineConfig::default());
    let rx = engine.receiver();
    engine.start_fixture();
    wait_snapshot(&rx, |_| true, 5_000);
    engine.new_session();
    wait_snapshot(&rx, |s| !s.active, 5_000);

    engine.set_session_model("nous", "plain-y");
    let picked = wait_snapshot(&rx, |s| s.model_label == "nous/plain-y", 5_000);
    assert!(!picked.model_is_default, "a pick is not the default");
    assert!(
        fixture_ops_snapshot()
            .iter()
            .all(|op| !op.starts_with("config.set")),
        "nothing is written before the first send"
    );

    engine.send("hello", false);
    // Match this test's prompt: other fixture tests submit into the same log.
    let is_hello = |op: &String| op.starts_with("prompt.submit") && op.contains("hello");
    assert!(
        wait_fixture_ops(|ops| ops.iter().any(is_hello)),
        "the prompt was submitted"
    );
    let ops = fixture_ops_snapshot();
    let set_at = ops
        .iter()
        .position(|op| {
            op.starts_with("config.set") && op.contains("plain-y --provider nous --session")
        })
        .expect("the pick was written");
    let submit_at = ops
        .iter()
        .position(is_hello)
        .expect("the prompt was submitted");
    assert!(set_at < submit_at, "the write precedes the submit: {ops:?}");
}

/// QoL model picker, default preselection: an empty chat with no pick shows
/// the configured default (the `model.options` top-level pair), labelled as
/// the default and flagged in the picker rows, never the placeholder.
#[test]
fn fixture_empty_chat_without_a_pick_shows_the_configured_default() {
    let _guard = FX_LOG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    fixture_ops_reset();
    let engine = ChatEngine::with_config(EngineConfig::default());
    let rx = engine.receiver();
    engine.start_fixture();
    wait_snapshot(&rx, |_| true, 5_000);
    engine.new_session();
    let empty = wait_snapshot(&rx, |s| s.model_label == "nous/glm-x", 5_000);
    assert!(
        empty.model_is_default,
        "the header labels it as the default"
    );
    assert!(empty.session_model.is_none(), "no session model is claimed");
    let rows = engine.model_rows("", &empty.model_label);
    assert!(
        rows.iter()
            .any(|row| row["model"] == "glm-x" && row["current"] == true),
        "the picker highlights the default row"
    );
}

/// QoL model picker: a failed pending write shows an error, the prompt is not
/// sent on the default model, and the pick stays pending.
#[test]
fn fixture_failed_pending_write_surfaces_an_error_and_sends_nothing() {
    let _guard = FX_LOG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    fixture_ops_reset();
    let engine = ChatEngine::with_config(EngineConfig::default());
    let rx = engine.receiver();
    engine.start_fixture();
    wait_snapshot(&rx, |_| true, 5_000);
    engine.new_session();
    wait_snapshot(&rx, |s| !s.active, 5_000);
    engine.set_session_model("nous", "plain-y");
    wait_snapshot(&rx, |s| s.model_label == "nous/plain-y", 5_000);

    super::fixtures::FIXTURE_CONFIG_SET_FAIL.store(true, Ordering::SeqCst);
    engine.send("hello", false);
    let failed = wait_snapshot(
        &rx,
        |s| {
            s.rows
                .iter()
                .any(|r| r.text.contains("Could not set the model nous/plain-y"))
        },
        5_000,
    );
    assert!(
        !failed.rows.iter().any(|r| r.raw == "hello"),
        "the unsent prompt's row is removed"
    );
    assert_eq!(failed.model_label, "nous/plain-y", "the pick stays pending");
    let ops = fixture_ops_snapshot();
    assert!(
        ops.iter().any(|op| op.starts_with("config.set")),
        "the write was attempted: {ops:?}"
    );
    assert!(
        !ops.iter()
            .any(|op| op.starts_with("prompt.submit") && op.contains("hello")),
        "nothing was submitted: {ops:?}"
    );
}

/// QoL model picker copy: one wording for the empty-chat set, and `/model reset`
/// in an empty chat clears the pending pick and falls back to the default.
#[test]
fn fixture_empty_chat_model_copy_is_one_message() {
    let _guard = FX_LOG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    fixture_ops_reset();
    let engine = ChatEngine::with_config(EngineConfig::default());
    let rx = engine.receiver();
    engine.start_fixture();
    wait_snapshot(&rx, |_| true, 5_000);
    engine.new_session();
    wait_snapshot(&rx, |s| !s.active, 5_000);

    engine.send("/model plain-y", false);
    let set = wait_snapshot(
        &rx,
        |s| s.rows.iter().any(|r| r.text.contains("No chat yet")),
        5_000,
    );
    assert!(
        !set.rows.iter().any(|r| r.text.contains("Use `/new`")),
        "the old /new hint is gone"
    );
    assert_eq!(set.model_label, "plain-y");

    engine.send("/model reset", false);
    let reset = wait_snapshot(
        &rx,
        |s| s.model_label == "nous/glm-x" && s.model_is_default,
        5_000,
    );
    assert!(
        reset.rows.iter().any(|r| r
            .text
            .contains("Session model reset to the configured default.")),
        "the reset says so"
    );
    assert!(
        !reset
            .rows
            .iter()
            .any(|r| r.text.contains("Send a message first")),
        "the old reset hint is gone"
    );
    assert!(
        fixture_ops_snapshot()
            .iter()
            .all(|op| !op.starts_with("config.set")),
        "an empty chat writes nothing"
    );
}

// ── Card t_30973a07: one silent renewal after a mid-session auth failure ──

use futures_util::future::BoxFuture;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
//
// The fake gateway accepts WS upgrades and closes the FIRST socket, forcing
// the client to reconnect. Each reconnect acquires a credential, so acquire 2
// is the mid-session 401. The renewer is a fake with a short delay so the
// "reauthenticating" indicator is observable.

/// The fake credential source's answer for the n-th acquire (1-based).
type CredentialScript = fn(usize) -> Result<Credential, CredentialError>;

fn scripted_credential(
    calls: Arc<AtomicUsize>,
    script: CredentialScript,
) -> Box<dyn CredentialSource> {
    Box::new(CallbackSource::new(move |_generation| {
        let n = calls.fetch_add(1, Ordering::SeqCst) + 1;
        let answer = script(n);
        Box::pin(async move { answer })
    }))
}

/// Connect, then a 401 on the reconnect, then a credential the renewal fixed.
fn expired_once_then_renewed(n: usize) -> Result<Credential, CredentialError> {
    match n {
        1 => Ok(token_credential("tok-1")),
        2 => Err(CredentialError::AuthExpired("401 on reconnect".into())),
        _ => Ok(token_credential("tok-2")),
    }
}

/// Connect, then a 401 on the reconnect, and a 401 again after the renewal.
fn expired_twice(n: usize) -> Result<Credential, CredentialError> {
    match n {
        1 => Ok(token_credential("tok-1")),
        _ => Err(CredentialError::AuthExpired("401 again".into())),
    }
}

fn token_credential(value: &str) -> Credential {
    Credential {
        param: WsAuthParam::Token,
        value: value.to_owned(),
    }
}

/// A renewer that counts its calls and settles after a short delay.
fn scripted_renewer(calls: Arc<AtomicUsize>, ok: bool) -> Renewer {
    Arc::new(move || -> BoxFuture<'static, Result<(), String>> {
        calls.fetch_add(1, Ordering::SeqCst);
        Box::pin(async move {
            tokio::time::sleep(Duration::from_millis(300)).await;
            if ok {
                Ok(())
            } else {
                Err("renewal refused".to_owned())
            }
        })
    })
}

/// Loopback gateway: counts upgrades; closes the first socket so the client
/// reconnects. Later sockets stay open until the client goes away.
fn spawn_fake_gateway(rt: &Runtime, sockets: Arc<AtomicUsize>) -> String {
    use futures_util::StreamExt;
    let listener = rt
        .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
        .expect("fake gateway binds");
    let base = format!("http://{}", listener.local_addr().expect("local addr"));
    rt.spawn(async move {
        while let Ok((tcp, _)) = listener.accept().await {
            let n = sockets.fetch_add(1, Ordering::SeqCst) + 1;
            tokio::spawn(async move {
                let Ok(mut ws) = tokio_tungstenite::accept_async(tcp).await else {
                    return;
                };
                if n == 1 {
                    // Hold the live session long enough for the client to
                    // report `connected` before the close forces a reconnect.
                    tokio::time::sleep(Duration::from_millis(400)).await;
                    let _ = ws.close(None).await;
                    return;
                }
                while let Some(Ok(_)) = ws.next().await {}
            });
        }
    });
    base
}

struct RenewalHarness {
    _rt: Runtime,
    engine: ChatEngine,
    creds: Arc<AtomicUsize>,
    renewals: Arc<AtomicUsize>,
    sockets: Arc<AtomicUsize>,
}

fn renewal_harness(script: CredentialScript, renewer_ok: bool) -> RenewalHarness {
    let rt = Runtime::new().expect("test runtime");
    let sockets = Arc::new(AtomicUsize::new(0));
    let base = spawn_fake_gateway(&rt, sockets.clone());
    let creds = Arc::new(AtomicUsize::new(0));
    let renewals = Arc::new(AtomicUsize::new(0));
    let dir = temp_root("reauth");
    let engine = ChatEngine::with_config(EngineConfig {
        credential: Some(scripted_credential(creds.clone(), script)),
        ws_config: Some(WsConfig::new(base)),
        renewer: Some(scripted_renewer(renewals.clone(), renewer_ok)),
        store_dir: Some(dir.join("store")),
        profiles_dir: Some(dir.join("profiles")),
        ..EngineConfig::default()
    });
    RenewalHarness {
        _rt: rt,
        engine,
        creds,
        renewals,
        sockets,
    }
}

/// A successful renewal: the indicator reads "reauthenticating", then the
/// reconnect carries the renewed credential and the session continues.
#[test]
fn mid_session_401_renews_once_then_reconnects() {
    let h = renewal_harness(expired_once_then_renewed, true);
    let rx = h.engine.receiver();
    h.engine.activate("reauth");
    wait_transition(&rx, |s| s.gateway_label == "connected", 20_000);
    wait_transition(&rx, |s| s.gateway_label == "reauthenticating", 20_000);
    let back = wait_transition(
        &rx,
        |s| s.gateway_label == "connected" && s.can_submit,
        20_000,
    );
    assert!(back.error.is_empty(), "no error after a renewed session");
    assert_eq!(h.renewals.load(Ordering::SeqCst), 1, "exactly one renewal");
    assert_eq!(
        h.creds.load(Ordering::SeqCst),
        3,
        "connect, the 401, the renewed reconnect"
    );
    assert_eq!(
        h.sockets.load(Ordering::SeqCst),
        2,
        "one reconnect after the renewal"
    );
}

/// A failed renewal keeps the existing auth-expired state and message, and
/// nothing reconnects.
#[test]
fn failed_renewal_lands_in_auth_expired() {
    let h = renewal_harness(expired_once_then_renewed, false);
    let rx = h.engine.receiver();
    h.engine.activate("reauth");
    let expired = wait_transition(&rx, |s| s.gateway_label == "auth_expired", 20_000);
    assert!(
        expired.error_auth_stale,
        "the stale-auth flag drives re-auth"
    );
    assert_eq!(expired.error, crate::connect::AUTH_STALE_MESSAGE);
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(h.renewals.load(Ordering::SeqCst), 1);
    assert_eq!(
        h.creds.load(Ordering::SeqCst),
        2,
        "no reconnect after a failed renewal"
    );
    assert_eq!(h.sockets.load(Ordering::SeqCst), 1);
}

/// A 401 after the renewal is terminal: no second renewal, no retry loop.
#[test]
fn second_401_after_renewal_does_not_retry() {
    let h = renewal_harness(expired_twice, true);
    let rx = h.engine.receiver();
    h.engine.activate("reauth");
    let expired = wait_transition(&rx, |s| s.gateway_label == "auth_expired", 20_000);
    assert!(expired.error_auth_stale);
    let creds = wait_count(&h.creds, 3, 20_000);
    assert_eq!(creds, 3, "connect, the 401, the post-renewal 401");
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(
        h.renewals.load(Ordering::SeqCst),
        1,
        "one renewal per episode"
    );
    assert_eq!(
        h.creds.load(Ordering::SeqCst),
        3,
        "connect, the 401, the post-renewal 401"
    );
    assert_eq!(
        h.sockets.load(Ordering::SeqCst),
        1,
        "no socket after the second 401"
    );
    assert_eq!(expired.error, crate::connect::AUTH_STALE_MESSAGE);
}
