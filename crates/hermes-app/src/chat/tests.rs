//! Chat transcript and reducer unit tests (moved out of chat.rs, card t_b6967cef).

use super::*;

fn reducer_event(state: &mut EngineState, event: GatewayEvent) -> Vec<WriteAction> {
    reduce(state, &TimedEvent { seq: None, event })
}

// ── presentation ─────────────────────────────────────────────────────

#[test]
fn escape_html_neutralizes_markup() {
    assert_eq!(escape_html("<b>&\"</b>"), "&lt;b&gt;&amp;&quot;&lt;/b&gt;");
}

#[test]
fn agent_rows_carry_their_code_blocks_and_other_rows_do_not() {
    let agent = Message::new(
        "m-agent".into(),
        "s".into(),
        Role::Assistant,
        "see:\n\n```sh\nls -la\n```\n".into(),
        0,
    );
    let row = RowView::from_message(&agent);
    assert_eq!(row.code_blocks, vec!["ls -la".to_owned()]);
    assert!(row.text.contains("<pre>ls -la</pre>"), "{}", row.text);

    let user = Message::new("m-user".into(), "s".into(), Role::User, "```x```".into(), 0);
    let row = RowView::from_message(&user);
    assert!(row.code_blocks.is_empty());
    assert_eq!(row.text, "```x```");
}

#[test]
fn interrupt_sentinel_regex_matches_the_mobile_shape() {
    assert!(is_interrupt_sentinel("Operation interrupted."));
    assert!(is_interrupt_sentinel(
        "Operation interrupted: user request."
    ));
    assert!(is_interrupt_sentinel(
        "Operation interrupted during retry (upstream)."
    ));
    assert!(!is_interrupt_sentinel("Operation interrupted:"));
    assert!(!is_interrupt_sentinel("interrupted."));
    assert!(!is_interrupt_sentinel("The operation interrupted nothing."));
    assert!(is_interrupt_sentinel(REPETITION_LOOP_INTERRUPTED));
}

// ── reducer flows ────────────────────────────────────────────────────

#[test]
fn tokens_without_start_open_a_stream_row() {
    let mut state = EngineState::default();
    let writes = reducer_event(&mut state, GatewayEvent::Token { text: "hi".into() });
    assert!(writes.is_empty(), "nothing persists mid-token");
    assert_eq!(state.rows.len(), 1);
    assert_eq!(state.rows[0].kind, KIND_AGENT);
    assert_eq!(state.rows[0].status, STATUS_STREAMING);
    assert_eq!(state.rows[0].text, "<p>hi</p>");
}

#[test]
fn message_start_seals_the_previous_partial() {
    let mut state = EngineState::default();
    state.bind_runtime("rt-1", false);
    reducer_event(&mut state, GatewayEvent::MessageStart);
    reducer_event(
        &mut state,
        GatewayEvent::Token {
            text: "part".into(),
        },
    );
    let writes = reducer_event(&mut state, GatewayEvent::MessageStart);
    // The partial streamed text persists when the next message opens.
    let sealed = writes
        .iter()
        .filter_map(|w| match w {
            WriteAction::Persist(m) if m.role == Role::Assistant => Some(m.clone()),
            _ => None,
        })
        .next()
        .expect("the streamed partial persists");
    assert_eq!(sealed.content, "part");
    assert_eq!(state.rows.len(), 2, "sealed + fresh stream row");
    assert_eq!(state.rows[0].status, "", "the sealed row is done");
    assert_eq!(state.rows[1].status, STATUS_STREAMING);
}

#[test]
fn complete_strips_the_sealed_orphan_prefix() {
    let mut state = EngineState::default();
    reducer_event(&mut state, GatewayEvent::MessageStart);
    let narration = "I'll check the system state for you.\n".to_owned();
    reducer_event(
        &mut state,
        GatewayEvent::Token {
            text: narration.clone(),
        },
    );
    // tool.start seals the partial (#771)…
    let writes = reducer_event(
        &mut state,
        GatewayEvent::ToolStart {
            name: Some("bash".into()),
            tool_id: Some("t1".into()),
            payload: json!({"command": "true"}),
        },
    );
    assert!(writes.iter().any(|w| matches!(
        w,
        WriteAction::Persist(m) if m.role == Role::Assistant && m.content == narration
    )));
    // …the stream reopens right away (turn stays active across tools)…
    assert!(state.streaming.is_some());
    reducer_event(
        &mut state,
        GatewayEvent::Token {
            text: "The answer is **final**.\n".into(),
        },
    );
    // …and the completion carries the FULL text (narration repeated,
    // #842): the strip removes exactly the sealed prefix.
    let writes = reducer_event(
        &mut state,
        GatewayEvent::MessageComplete {
            text: format!("{narration}The answer is **final**.\n"),
            reasoning: Some("trace".into()),
            completion_id: Some("c1".into()),
            usage: Some(json!({"output_tokens": 7, "avg_tps": 3.5})),
        },
    );
    let persisted = writes
        .iter()
        .filter_map(|w| match w {
            WriteAction::Persist(m) if m.role == Role::Assistant => Some(m.clone()),
            _ => None,
        })
        .next()
        .expect("the final agent row persists");
    assert_eq!(
        persisted.content, "The answer is **final**.\n",
        "#842 strip"
    );
    assert_eq!(persisted.completion_id.as_deref(), Some("c1"));
    assert_eq!(persisted.token_count, Some(7));
    // The view row re-renders: the strip happened on the plain text.
    let final_view = state
        .rows
        .iter()
        .find(|r| r.key == "c1")
        .expect("final row visible");
    assert!(
        final_view.text.contains("<b>"),
        "markdown is a view transform"
    );
    assert!(
        !final_view.text.contains("I'll check"),
        "#842 strip renders once"
    );
    assert!(state.sealed_orphans.is_empty());
}

#[test]
fn tool_image_path_accepts_only_absolute_image_files() {
    // Top-level image_path (envelope metadata) qualifies.
    assert_eq!(
        tool_image_path(&json!({"image_path": "/tmp/shot.PNG"})).as_deref(),
        Some("/tmp/shot.PNG")
    );
    // Fallback: result.image_path.
    assert_eq!(
        tool_image_path(&json!({"result": {"image_path": "/a/b.jpeg"}})).as_deref(),
        Some("/a/b.jpeg")
    );
    assert_eq!(
        tool_image_path(&json!({"image_path": "C:\\x\\y.webp"})).as_deref(),
        Some("C:\\x\\y.webp")
    );
    // Relative, non-image, or generic path/url fields never render.
    assert_eq!(tool_image_path(&json!({"image_path": "shot.png"})), None);
    assert_eq!(
        tool_image_path(&json!({"image_path": "/a/notes.txt"})),
        None
    );
    assert_eq!(tool_image_path(&json!({"path": "/a/b.png"})), None);
    assert_eq!(tool_image_path(&json!({"url": "https://x/y.png"})), None);
    assert_eq!(tool_image_path(&json!({"image_path": ""})), None);
}

#[test]
fn replayed_tool_rows_carry_the_stored_image_path() {
    let content = json!({"name": "vision", "image_path": "/srv/out/chart.gif"}).to_string();
    let message = Message::new("m1".into(), "s1".into(), Role::Tool, content, 0);
    assert_eq!(
        RowView::from_message(&message).image_path,
        "/srv/out/chart.gif"
    );
    let plain = Message::new("m2".into(), "s1".into(), Role::Tool, "{}".into(), 0);
    assert_eq!(RowView::from_message(&plain).image_path, "");
}

#[test]
fn live_tool_complete_sets_the_row_image_path() {
    let mut state = EngineState::default();
    reducer_event(
        &mut state,
        GatewayEvent::ToolStart {
            name: Some("vision_analyze".into()),
            tool_id: Some("call-9".into()),
            payload: json!({}),
        },
    );
    reducer_event(
        &mut state,
        GatewayEvent::ToolComplete {
            name: Some("vision_analyze".into()),
            tool_id: Some("call-9".into()),
            payload: json!({"result": {"ok": true}, "image_path": "/tmp/cap.png"}),
        },
    );
    let tool = state
        .rows
        .iter()
        .find(|r| r.kind == KIND_TOOL)
        .expect("the tool row");
    assert_eq!(tool.image_path, "/tmp/cap.png");
}

#[test]
fn tool_complete_matches_running_first_then_any() {
    let mut state = EngineState::default();
    // Two tools share a payload with NO stable ids: the complete event
    // with a NEW id must still land on the RUNNING row (findToolIndex).
    // tool.start also reopens the stream row (turn stays active).
    reducer_event(
        &mut state,
        GatewayEvent::ToolStart {
            name: Some("bash".into()),
            tool_id: None,
            payload: json!({}),
        },
    );
    reducer_event(
        &mut state,
        GatewayEvent::ToolComplete {
            name: Some("bash".into()),
            tool_id: None,
            payload: json!({"exit": 0}),
        },
    );
    let tool = state
        .rows
        .iter()
        .find(|r| r.kind == KIND_TOOL)
        .expect("the tool row");
    assert_eq!(tool.status, STATUS_COMPLETED);
    assert_eq!(tool.text, "💻 bash · completed");
    assert!(
        state.streaming.is_some(),
        "the per-turn stream row stays open across tools"
    );
}

#[test]
fn tool_rows_keep_their_command_and_stream_the_live_tail() {
    let mut state = EngineState::default();
    reducer_event(
        &mut state,
        GatewayEvent::ToolStart {
            name: Some("bash".into()),
            tool_id: Some("t1".into()),
            payload: json!({"context": "df -h /", "args": {"command": "df -h /"}}),
        },
    );
    reducer_event(
        &mut state,
        GatewayEvent::ToolProgress {
            tool_id: Some("t1".into()),
            preview: Some("header\n\n/dev/sda1  43%  \n".into()),
        },
    );
    let tool = state.rows.iter().find(|r| r.kind == KIND_TOOL).unwrap();
    assert_eq!(tool.detail, "df -h /");
    assert_eq!(tool.preview, "/dev/sda1  43%");
    assert_eq!(
        tool.text, "💻 bash · running",
        "the header keeps name + status"
    );

    reducer_event(
        &mut state,
        GatewayEvent::ToolComplete {
            name: Some("bash".into()),
            tool_id: Some("t1".into()),
            payload: json!({"exit": 0}),
        },
    );
    let tool = state.rows.iter().find(|r| r.kind == KIND_TOOL).unwrap();
    assert_eq!(tool.detail, "df -h /", "the command survives completion");
    assert!(tool.preview.is_empty(), "the live tail ends with the call");
}

#[test]
fn progress_for_a_finished_tool_is_ignored() {
    let mut state = EngineState::default();
    reducer_event(
        &mut state,
        GatewayEvent::ToolStart {
            name: Some("bash".into()),
            tool_id: Some("t1".into()),
            payload: json!({}),
        },
    );
    reducer_event(
        &mut state,
        GatewayEvent::ToolComplete {
            name: Some("bash".into()),
            tool_id: Some("t1".into()),
            payload: json!({}),
        },
    );
    reducer_event(
        &mut state,
        GatewayEvent::ToolProgress {
            tool_id: Some("t1".into()),
            preview: Some("late line".into()),
        },
    );
    let tool = state.rows.iter().find(|r| r.kind == KIND_TOOL).unwrap();
    assert!(tool.preview.is_empty());
}

#[test]
fn tool_detail_prefers_context_then_args_command() {
    assert_eq!(tool_detail(&json!({"context": " ls "})), "ls");
    assert_eq!(tool_detail(&json!({"args": {"command": "pwd"}})), "pwd");
    assert_eq!(tool_detail(&json!({"context": "  "})), "");
    assert_eq!(live_tail("a\n\n  b  \n\n"), "b");
}

#[test]
fn interrupted_close_becomes_a_system_notice() {
    let mut state = EngineState::default();
    reducer_event(&mut state, GatewayEvent::MessageStart);
    reducer_event(
        &mut state,
        GatewayEvent::Token {
            text: "partial".into(),
        },
    );
    let writes = reducer_event(
        &mut state,
        GatewayEvent::MessageComplete {
            text: "Operation interrupted.".into(),
            reasoning: None,
            completion_id: None,
            usage: None,
        },
    );
    // The partial STREAMED text persisted + the sentinel became a SYSTEM
    // row (no assistant row for the sentinel).
    assert!(writes.iter().any(|w| matches!(
        w,
        WriteAction::Persist(m) if m.role == Role::Assistant && m.content == "partial"
    )));
    assert!(writes.iter().any(|w| matches!(
        w,
        WriteAction::Persist(m) if m.role == Role::System && m.content == "Operation interrupted."
    )));
    assert!(!writes.iter().any(
        |w| matches!(w, WriteAction::Persist(m) if m.role == Role::Assistant
                && m.content.contains("interrupted"))
    ));
    assert!(state.streaming.is_none(), "the turn closed");
}

#[test]
fn thinking_label_follows_turn_and_running_tool() {
    let row = |kind: &'static str, text: &str, status: &'static str| RowView {
        image_path: String::new(),
        id: String::new(),
        kind,
        text: text.to_owned(),
        status,
        key: String::new(),
        code_blocks: Vec::new(),
        raw: String::new(),
        timestamp: 0,
        reasoning: String::new(),
        detail: String::new(),
        preview: String::new(),
        terminal: None,
        media: Vec::new(),
    };
    let idle = vec![row(KIND_AGENT, "done", "")];
    assert_eq!(thinking_label(&idle, false), "");
    assert_eq!(thinking_label(&idle, true), "Thinking…");
    let running = vec![
        row(KIND_TOOL, "💻 terminal · completed", STATUS_COMPLETED),
        row(KIND_TOOL, "💻 bash · running", STATUS_RUNNING),
    ];
    assert_eq!(thinking_label(&running, true), "Running bash…");
    assert_eq!(thinking_label(&running, false), "");
    let done = vec![row(KIND_TOOL, "💻 bash · completed", STATUS_COMPLETED)];
    assert_eq!(thinking_label(&done, true), "Thinking…");
}

#[test]
fn status_updates_shape_labels_and_notices() {
    let mut state = EngineState::default();
    reducer_event(
        &mut state,
        GatewayEvent::StatusUpdate {
            kind: Some("compacting".into()),
            text: None,
        },
    );
    assert_eq!(state.status_label, "Compressing context…");
    let writes = reducer_event(
        &mut state,
        GatewayEvent::StatusUpdate {
            kind: Some("warn".into()),
            text: Some("quota low".into()),
        },
    );
    assert!(writes.iter().any(|w| matches!(
        w,
        WriteAction::Persist(m) if m.role == Role::System && m.content == "quota low"
    )));
    reducer_event(
        &mut state,
        GatewayEvent::StatusUpdate {
            kind: Some("ready".into()),
            text: None,
        },
    );
    assert!(state.status_label.is_empty());
}

#[test]
fn notices_dedupe_per_key_and_tail() {
    let mut state = EngineState::default();
    let mut writes = Vec::new();
    state.push_notice(&mut writes, "k1", "once");
    state.push_notice(&mut writes, "k1", "once");
    assert_eq!(writes.len(), 1, "same key dedupes");
    assert_eq!(state.rows.len(), 1);
    // An IDENTICAL tail row (replayed notice) suppresses too.
    state.push_notice(&mut writes, "k2", "once");
    assert_eq!(writes.len(), 1, "identical tail suppressed");
}

#[test]
fn watermark_advances_monotonically() {
    let mut state = EngineState {
        stored_id: "s1".into(),
        ..EngineState::default()
    };
    let seqs = [5i64, 2, 9];
    for seq in seqs {
        let _ = reduce(
            &mut state,
            &TimedEvent {
                seq: Some(seq),
                event: GatewayEvent::MessageDone,
            },
        );
    }
    assert_eq!(state.seen_seqs.get("s1"), Some(&9));
}

#[test]
fn accepts_filters_by_runtime_binding() {
    let mut state = EngineState::default();
    // Nothing bound: named sessions are NOT ours — only blanks pass
    // (mobile isCurrentSession parity).
    assert!(!state.accepts(Some("anything")));
    state.bind_runtime("rt-1", false);
    assert!(state.accepts(Some("rt-1")));
    assert!(state.accepts(None));
    assert!(state.accepts(Some("")));
    assert!(!state.accepts(Some("rt-2")));
}

// ── token meter (E4.6): session.usage push → merged snapshot ─────────

fn usage_envelope(payload: Value) -> EventEnvelope {
    EventEnvelope {
        event_type: Some("session.usage".to_owned()),
        session_id: Some("rt-1".to_owned()),
        seq: None,
        payload: Some(payload),
    }
}

#[test]
fn session_usage_push_parses_nested_and_direct_shapes() {
    let nested = parse_gateway_event(&usage_envelope(
        json!({"usage": {"input": 10, "compressions": 1}}),
    ));
    assert!(matches!(
        nested,
        Some(GatewayEvent::SessionUsage { ref usage }) if usage.input == Some(10)
    ));
    let direct = parse_gateway_event(&usage_envelope(json!({"output": 7})));
    assert!(matches!(
        direct,
        Some(GatewayEvent::SessionUsage { ref usage }) if usage.output == Some(7)
    ));
}

#[test]
fn session_usage_push_that_does_not_decode_is_ignored() {
    // A wrongly typed member fails the typed decode: no event, no meter
    // change (the last good values stay).
    let bad = parse_gateway_event(&usage_envelope(json!({"usage": {"input": "lots"}})));
    assert!(bad.is_none());
}

#[test]
fn partial_pushes_merge_and_keep_omitted_values() {
    let mut state = EngineState::default();
    reducer_event(
        &mut state,
        GatewayEvent::SessionUsage {
            usage: Box::new(SessionUsageResult {
                model: Some("m".to_owned()),
                input: Some(100),
                compressions: Some(1),
                ..SessionUsageResult::default()
            }),
        },
    );
    reducer_event(
        &mut state,
        GatewayEvent::SessionUsage {
            usage: Box::new(SessionUsageResult {
                input: Some(180),
                ..SessionUsageResult::default()
            }),
        },
    );
    let merged = state.usage.as_ref().expect("usage merged").0.clone();
    assert_eq!(merged.input, Some(180), "latest tick wins");
    assert_eq!(merged.model.as_deref(), Some("m"), "omitted model kept");
    assert_eq!(merged.compressions, Some(1), "omitted compressions kept");
}

#[test]
fn usage_push_never_writes_a_transcript_row() {
    let mut state = EngineState::default();
    let writes = reducer_event(
        &mut state,
        GatewayEvent::SessionUsage {
            usage: Box::new(SessionUsageResult {
                input: Some(5),
                ..SessionUsageResult::default()
            }),
        },
    );
    assert!(writes.is_empty());
    assert!(state.rows.is_empty());
    assert!(!state.usage_unavailable);
}

#[test]
fn a_successful_push_clears_the_meter_failure_flag() {
    let mut state = EngineState {
        usage_unavailable: true,
        ..EngineState::default()
    };
    state.apply_usage(SessionUsageResult {
        calls: Some(1),
        ..SessionUsageResult::default()
    });
    assert!(!state.usage_unavailable);
    assert_eq!(state.usage.as_ref().and_then(|u| u.0.calls), Some(1));
}

// ── canonical history ────────────────────────────────────────────────

#[test]
fn canonical_rows_key_on_the_stored_session() {
    let rows = build_canonical_rows(
        "stored-1",
        &[
            json!({"row_id": 1, "role": "user", "text": "hi", "timestamp": 100.0}),
            json!({"row_id": 2, "role": "tool", "content": "{\"exit\":0}", "name": "bash",
                   "tool_call_id": "t1", "timestamp": 200.0}),
            json!({"row_id": 3, "role": "assistant", "text": "Operation interrupted."}),
            json!({"row_id": 4, "role": "user", "text": ""}), // empty → skipped
            json!({"role": "user", "text": "no row id"}),     // skipped
        ],
    );
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0].id, "rest-stored-1-1");
    assert_eq!(rows[0].session_id, "stored-1");
    assert_eq!(rows[1].role, Role::Tool);
    assert_eq!(rows[1].tool_status, Some(ToolStatus::Completed));
    // The interrupt sentinel normalized to SYSTEM on the canonical path.
    assert_eq!(rows[2].role, Role::System);
}

// ── live usage drives the session model (mobile #1721) ───────────────

fn usage_model(model: &str) -> SessionUsageResult {
    SessionUsageResult {
        model: Some(model.to_owned()),
        ..SessionUsageResult::default()
    }
}

#[test]
fn live_usage_sets_and_follows_the_session_model() {
    let mut state = EngineState::default();
    assert_eq!(state.session_model, None);
    state.apply_usage(usage_model("anthropic/claude-a"));
    assert_eq!(state.session_model.as_deref(), Some("anthropic/claude-a"));
    state.apply_usage(usage_model("gpt-b"));
    assert_eq!(state.session_model.as_deref(), Some("gpt-b"));
    // The meter's Model row is the same label.
    let rows = crate::usage::meter_rows(state.usage.as_ref().expect("usage"));
    assert_eq!(rows[0], ("Model".to_owned(), "gpt-b".to_owned()));
}

#[test]
fn a_bare_report_keeps_a_prefixed_label() {
    let mut state = EngineState {
        session_model: Some("anthropic/claude-a".into()),
        ..EngineState::default()
    };
    state.follow_model(Some("CLAUDE-A"));
    assert_eq!(state.session_model.as_deref(), Some("anthropic/claude-a"));
    state.follow_model(Some("  claude-a  "));
    assert_eq!(state.session_model.as_deref(), Some("anthropic/claude-a"));
    state.follow_model(Some("claude-b"));
    assert_eq!(state.session_model.as_deref(), Some("claude-b"));
}

#[test]
fn blank_or_missing_reports_never_clear_the_label() {
    let mut state = EngineState {
        session_model: Some("m".into()),
        ..EngineState::default()
    };
    state.follow_model(None);
    state.follow_model(Some("   "));
    assert_eq!(state.session_model.as_deref(), Some("m"));
}

#[test]
fn binding_a_different_runtime_drops_the_session_model() {
    let mut state = EngineState::default();
    state.bind_runtime("rt-1", false);
    state.session_model = Some("m".into());
    state.bind_runtime("rt-1", false);
    assert_eq!(
        state.session_model.as_deref(),
        Some("m"),
        "same runtime keeps it"
    );
    state.bind_runtime("rt-2", false);
    assert_eq!(state.session_model, None);
}

#[test]
fn model_label_unchanged_rules() {
    assert!(model_label_unchanged("a/b", "A/B"));
    assert!(model_label_unchanged("p/m", "m"));
    assert!(!model_label_unchanged("m", "p/m"));
    assert!(!model_label_unchanged("p/x", "m"));
}

// ── prose fallback + merge twins (chat-history loss) ────────────────

#[test]
fn prose_rows_fall_back_to_content_when_text_is_missing_or_empty() {
    let rows = build_canonical_rows(
        "stored-p",
        &[
            // content-only user prose (no text key at all)
            json!({"row_id": 1, "role": "user", "content": "yes sounds good"}),
            // empty text, prose in content
            json!({"row_id": 2, "role": "assistant", "text": "", "content": "Done."}),
            // non-empty text wins over content
            json!({"row_id": 3, "role": "assistant", "text": "from text", "content": "other"}),
            // tool-call-only turn: empty in both fields, still dropped
            json!({"row_id": 4, "role": "assistant", "content": "", "text": ""}),
            // block-list content: only type=text blocks are kept
            json!({"row_id": 5, "role": "assistant", "content": [
                {"type": "text", "text": "a"},
                {"type": "tool_use", "name": "x"},
                {"type": "text", "text": "b"}
            ]}),
        ],
    );
    let got: Vec<(&str, &str)> = rows
        .iter()
        .map(|m| (m.id.as_str(), m.content.as_str()))
        .collect();
    assert_eq!(
        got,
        vec![
            ("rest-stored-p-1", "yes sounds good"),
            ("rest-stored-p-2", "Done."),
            ("rest-stored-p-3", "from text"),
            ("rest-stored-p-5", "ab"),
        ]
    );
}

#[test]
fn canonical_merge_keeps_identical_canonical_rows_and_drops_live_twins() {
    let path = std::env::temp_dir().join(format!(
        "chat-merge-{}-{}.db",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    let store = Store::open(&path).expect("open temp store");
    // Live (unconfirmed) row that a canonical row supersedes by content.
    store
        .upsert_messages(vec![Message::new(
            "m-live-1".into(),
            "stored-m".into(),
            Role::User,
            "ok".into(),
            1,
        )])
        .expect("seed live row");
    // Canonical rows: two identical short replies must both survive.
    let canonical = build_canonical_rows(
        "stored-m",
        &[
            json!({"row_id": 1, "role": "user", "text": "yes", "timestamp": 10.0}),
            json!({"row_id": 2, "role": "assistant", "text": "Done.", "timestamp": 11.0}),
            json!({"row_id": 3, "role": "user", "text": "yes", "timestamp": 12.0}),
            json!({"row_id": 4, "role": "user", "text": "ok", "timestamp": 13.0}),
        ],
    );
    merge_canonical_rows(&store, "stored-m", canonical).expect("merge");
    // Re-merging the same resume must not erase its own rows either.
    let again = build_canonical_rows(
        "stored-m",
        &[json!({"row_id": 1, "role": "user", "text": "yes", "timestamp": 10.0})],
    );
    merge_canonical_rows(&store, "stored-m", again).expect("re-merge");

    let stored = store.messages_for_session("stored-m".into()).expect("load");
    let _ = std::fs::remove_file(&path);
    let ids: Vec<&str> = stored.iter().map(|m| m.id.as_str()).collect();
    assert!(
        ids.contains(&"rest-stored-m-1"),
        "first 'yes' lost: {ids:?}"
    );
    assert!(
        ids.contains(&"rest-stored-m-3"),
        "second 'yes' lost: {ids:?}"
    );
    assert!(
        ids.contains(&"rest-stored-m-2"),
        "assistant 'Done.' lost: {ids:?}"
    );
    assert!(
        ids.contains(&"rest-stored-m-4"),
        "canonical 'ok' lost: {ids:?}"
    );
    assert!(
        !ids.contains(&"m-live-1"),
        "live twin of canonical 'ok' should be superseded: {ids:?}"
    );
}

#[test]
fn tool_rows_carry_one_emoji_per_tool_type() {
    assert_eq!(tool_emoji("terminal"), "💻");
    assert_eq!(tool_emoji("bash"), "💻", "shell aliases are shell blocks");
    assert_eq!(tool_emoji("execute_code"), "▶️");
    assert_eq!(tool_emoji("read_file"), "📄");
    for name in ["write_file", "edit_file", "patch"] {
        assert_eq!(tool_emoji(name), "✏️", "{name}");
    }
    for name in ["search_files", "session_search"] {
        assert_eq!(tool_emoji(name), "🔍", "{name}");
    }
    for name in ["web_search", "web_extract"] {
        assert_eq!(tool_emoji(name), "🌐", "{name}");
    }
    assert_eq!(tool_emoji("browser_click"), "🔧", "other");
    assert_eq!(
        tool_text("read_file", "completed"),
        "📄 read_file · completed"
    );
    assert_eq!(
        tool_name_of_text("📄 read_file · running"),
        Some("read_file")
    );
    assert_eq!(tool_name_of_text(" · running"), None);
}

#[test]
fn tool_result_text_reads_string_and_object_results() {
    let text = |v: Value| tool_result_text(&v.to_string());
    assert_eq!(text(json!({"result": "hi\n\n"})), "hi");
    assert_eq!(text(json!({"result": {"output": "out"}})), "out");
    assert_eq!(text(json!({"result": {"error": "boom"}})), "boom");
    assert_eq!(text(json!({"result": {"code": 3}})), "");
    assert_eq!(text(json!({"exit": 0})), "");
    assert_eq!(tool_result_text("not json"), "");
    let long = "x".repeat(TOOL_RESULT_CAP + 10);
    let cut = text(json!({"result": long}));
    assert_eq!(
        cut.chars().count(),
        TOOL_RESULT_CAP + 2,
        "cap plus the ellipsis line"
    );
    assert!(cut.ends_with("\n…"));
}
