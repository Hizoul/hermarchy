//! Fixture harness for the chatsmoke canned gateway and the test seams: canned usage, process registry, turn sequence, prompts and the fixture wire log (second pass, no behaviour change).

use super::*;
use crate::chat_rows::RowView;
use hermes_store::{Message, Role};

pub(super) const FX_STORED_ID: &str = "fx-stored";
/// Simulated dashboard round trip for a fixture session switch (ms).
pub(super) const FIXTURE_RESUME_MS: u64 = 250;

/// Canned history of the fixture sessions (the switch smoke's targets).
/// Unknown ids have no history.
pub(super) fn fixture_history(stored_id: &str) -> Vec<(Role, &'static str)> {
    match stored_id {
        // Long enough to overflow the smoke's transcript: B must open at the bottom.
        "fx-other" => vec![
            (Role::User, "B question: what changed in beta?"),
            (
                Role::Assistant,
                "B answer: the beta migration landed. Schema v7 is in, the sync job reruns nightly, and the old importer is gone.",
            ),
            (Role::User, "B follow-up one: which tables moved?"),
            (
                Role::Assistant,
                "B answer one: sessions, messages and the usage rollups moved; the registry rows stayed put.",
            ),
            (Role::User, "B follow-up two: any rollback path?"),
            (
                Role::Assistant,
                "B answer two: yes, the previous build still reads v6, so a rollback is one restart away.",
            ),
        ],
        "fx-third" => vec![
            (Role::User, "C question: how is the bot room?"),
            (Role::Assistant, "C answer: the bot room is idle."),
        ],
        _ => Vec::new(),
    }
}

pub(super) const FX_RUNTIME_ID: &str = "fx-runtime";

/// Canned `session.usage` for the --chatsmoke gateway (E4.6): the meter shows
/// real-shaped numbers without a live dashboard.
pub(super) fn fixture_usage() -> SessionUsageResult {
    SessionUsageResult {
        model: Some("fixture-model".to_owned()),
        input: Some(1_200),
        output: Some(340),
        calls: Some(2),
        compressions: Some(0),
        context_used: Some(4_800),
        context_max: Some(200_000),
        context_percent: Some(2),
        cache_hit_pct: Some(35),
        avg_latency_s: Some(1.2),
        avg_tps: Some(9.5),
        cost_usd: Some(0.0042),
        cost_status: Some("estimated".to_owned()),
        ..SessionUsageResult::default()
    }
}

/// The fixture wire log (fixture mode ONLY): one pre-formatted
/// `<method> <compact params json>` line per process op the fixture path
/// builds — the exact shape the real path would send. Consumed by the
/// engine tests + the chatsmoke driver (bridge `fixtureOps`): the wire-shape
/// proof without sockets (T8 fixture discipline — fixture mode is
/// deliberately transport-free). Production never appends.
pub static FIXTURE_OPS: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Parked gateway server requests (`server_request_id`, `method`, params)
/// the fixture gateway holds for the bound session (card t_67bb7850). A
/// `session.resume` re-delivers them as replayed requests, as the real
/// gateway does through its `open_requests` reply. Empty by default.
pub static FIXTURE_OPEN_REQUESTS: Mutex<Vec<(String, String, Value)>> = Mutex::new(Vec::new());

/// Test seam: the next fixture `config.set` (the pending-model apply) fails
/// once, as a gateway rejection would. Consumed by the apply, so it is one-shot.
pub static FIXTURE_CONFIG_SET_FAIL: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Append one fixture wire call (fixture ops only).
pub(super) fn record_fixture_call(method: &str, params: &Value) {
    let encoded = serde_json::to_string(params).unwrap_or_else(|_| "<unserializable>".into());
    FIXTURE_OPS
        .lock()
        .expect("fixture ops log poisoned")
        .push(format!("{method} {encoded}"));
}

pub(super) fn fixture_process_registry() -> Vec<ProcessEntry> {
    vec![
        ProcessEntry {
            session_id: Some("fx-proc-1".into()),
            command: Some("watch -n1 date".into()),
            cwd: Some("/tmp/demo".into()),
            pid: Some(101),
            started_at: Some("2026-10-14T10:59:00+02:00".into()),
            uptime_seconds: Some(65),
            status: Some("running".into()),
            output_tail: Some("Tue Oct 14 10:59:00 2026\nTue Oct 14 10:59:02 2026".into()),
            ..ProcessEntry::default()
        },
        ProcessEntry {
            session_id: Some("fx-proc-2".into()),
            command: Some("python -u -m hermes.stream".into()),
            cwd: Some("/work".into()),
            pid: Some(102),
            uptime_seconds: Some(12),
            status: Some("running".into()),
            output_tail: Some("line one\nline two".into()),
            session_scoped: Some(true),
            ..ProcessEntry::default()
        },
        ProcessEntry {
            session_id: Some("fx-proc-3".into()),
            command: Some("echo done".into()),
            pid: Some(103),
            uptime_seconds: Some(400),
            status: Some("exited".into()),
            exit_code: Some(0),
            output_tail: Some("done".into()),
            ..ProcessEntry::default()
        },
    ]
}

/// Canned agent reply after the tool run. Keeps the bold sentence the smokes
/// check, then a list, a link, a fenced block with a language and a small
/// table — the Q4 renderer's visual fixture.
pub(super) const FIXTURE_FINAL: &str = "The answer is **final**.\n\
\n\
Three things to check:\n\
\n\
- disk usage, see [the report](https://example.com/disk)\n\
- nested: a `<b>` tag in code, and raw <script>x</script> stays text\n\
\x20\x20- the `ls -la` output\n\
\n\
```bash\n\
uptime && df -h /\n\
```\n\
\n\
| service | state |\n\
|:--|--:|\n\
| api | up |\n\
| db | up |\n";

/// Deterministic canned fixture turn: stream an interim narration, run a
/// tool, then complete with the FULL text (which repeats the sealed
/// narration) — pinning the #842 strip — plus usage stats.
/// Prompt text that holds the canned turn open on its running tool.
pub const FIXTURE_HOLD_MARKER: &str = "hold the turn";

pub(super) fn fixture_turn_sequence(hold: bool) -> Vec<(Duration, GatewayEvent)> {
    // The tool's completion waits this long when holding (fixture only; an
    // interrupt aborts the task).
    let tool_done = if hold {
        Duration::from_secs(600)
    } else {
        Duration::from_millis(45)
    };
    let narration = "I'll check the system state for you.\n";
    vec![
        (Duration::from_millis(30), GatewayEvent::MessageStart),
        (
            Duration::from_millis(35),
            GatewayEvent::Token {
                text: narration.to_owned(),
            },
        ),
        // Three commands in one turn: each gets its own tool block with its
        // command as the detail line; the middle one streams a live preview
        // (tool.progress) before it completes.
        (
            Duration::from_millis(10),
            GatewayEvent::ToolStart {
                name: Some("bash".into()),
                tool_id: Some("fx-tool-1".into()),
                payload: json!({"context": "uptime", "args": {"command": "uptime"}}),
            },
        ),
        (
            tool_done,
            GatewayEvent::ToolComplete {
                name: Some("bash".into()),
                tool_id: Some("fx-tool-1".into()),
                payload: json!({"exit": 0, "result_text": " 12:00:01 up 3 days, load average: 0.42"}),
            },
        ),
        (
            Duration::from_millis(10),
            GatewayEvent::ToolStart {
                name: Some("bash".into()),
                tool_id: Some("fx-tool-2".into()),
                payload: json!({"context": "df -h /", "args": {"command": "df -h /"}}),
            },
        ),
        (
            Duration::from_millis(20),
            GatewayEvent::ToolProgress {
                tool_id: Some("fx-tool-2".into()),
                preview: Some("Filesystem  Size  Used Avail Use% Mounted on\n/dev/sda1   220G   88G  120G  43% /".into()),
            },
        ),
        (
            Duration::from_millis(30),
            GatewayEvent::ToolComplete {
                name: Some("bash".into()),
                tool_id: Some("fx-tool-2".into()),
                payload: json!({"exit": 0}),
            },
        ),
        (
            Duration::from_millis(10),
            GatewayEvent::ToolStart {
                name: Some("bash".into()),
                tool_id: Some("fx-tool-3".into()),
                payload: json!({"context": "systemctl is-active api db", "args": {"command": "systemctl is-active api db"}}),
            },
        ),
        (
            Duration::from_millis(40),
            GatewayEvent::ToolComplete {
                name: Some("bash".into()),
                tool_id: Some("fx-tool-3".into()),
                payload: json!({"exit": 0}),
            },
        ),
        // A non-shell tool: its result text shows in the expanded block (Q20).
        (
            Duration::from_millis(10),
            GatewayEvent::ToolStart {
                name: Some("read_file".into()),
                tool_id: Some("fx-read-1".into()),
                payload: json!({"context": "Cargo.toml", "args": {"path": "Cargo.toml"}}),
            },
        ),
        (
            Duration::from_millis(20),
            GatewayEvent::ToolComplete {
                name: Some("read_file".into()),
                tool_id: Some("fx-read-1".into()),
                payload: json!({"result": "[package]\nname = \"demo\"\n"}),
            },
        ),
        (
            Duration::from_millis(35),
            GatewayEvent::Token {
                text: FIXTURE_FINAL.into(),
            },
        ),
        (
            Duration::from_millis(25),
            GatewayEvent::MessageComplete {
                // The gateway re-sends the FULL text including the sealed
                // narration (#842) — the reducer must strip it back down.
                text: format!("{narration}{FIXTURE_FINAL}"),
                reasoning: Some("fixture thinking trace".into()),
                completion_id: Some("fx-completion-1".into()),
                usage: Some(json!({"output_tokens": 42, "avg_tps": 9.5})),
            },
        ),
    ]
}

/// Prompt marker of the terminal-pipeline fixture turn (card t_3db6ec4f).
pub const FIXTURE_PIPELINE_MARKER: &str = "pipeline turn";

/// The shell command the pipeline fixture runs (acceptance example).
pub const FIXTURE_PIPELINE_COMMAND: &str = "cd x && make 2>&1 | tee log | grep ERR";

/// Canned turn with one shell call: `cd x && make 2>&1 | tee log | grep ERR`,
/// a long stdout (scrolls in the block) and a stderr line, exit 0 from the
/// last stage. Covers the command split, the `<`/`>` markers, the output
/// stream split and the footer exit.
pub(super) fn fixture_pipeline_sequence() -> Vec<(Duration, GatewayEvent)> {
    let narration = "Building and filtering the log.\n";
    let mut stdout: String = (1..=30).map(|i| format!("cc unit{i}.c\n")).collect();
    stdout.push_str("ERR main.c:12: undefined reference to `foo'\nERR link failed\n");
    let final_text = "The link failed: `foo` is undefined.";
    vec![
        (Duration::from_millis(30), GatewayEvent::MessageStart),
        (
            Duration::from_millis(35),
            GatewayEvent::Token {
                text: narration.to_owned(),
            },
        ),
        (
            Duration::from_millis(10),
            GatewayEvent::ToolStart {
                name: Some("terminal".into()),
                tool_id: Some("fx-pipe-1".into()),
                payload: json!({"context": FIXTURE_PIPELINE_COMMAND, "args": {"command": FIXTURE_PIPELINE_COMMAND}}),
            },
        ),
        (
            Duration::from_millis(45),
            GatewayEvent::ToolComplete {
                name: Some("terminal".into()),
                tool_id: Some("fx-pipe-1".into()),
                payload: json!({
                    "result": {
                        "stdout": stdout,
                        "stderr": "make: warning: stale log\n",
                        "exit_code": 0
                    }
                }),
            },
        ),
        (
            Duration::from_millis(35),
            GatewayEvent::Token {
                text: final_text.into(),
            },
        ),
        (
            Duration::from_millis(25),
            GatewayEvent::MessageComplete {
                text: format!("{narration}{final_text}"),
                reasoning: None,
                completion_id: Some("fx-pipe-completion".into()),
                usage: None,
            },
        ),
    ]
}

impl EngineTask {
    /// Canned kill: flip the registry row to exited on a real kill.
    pub(super) fn canned_kill_result(&mut self, process_id: &str) -> ProcessKillResult {
        let Some(registry) = self.fixture_processes.as_mut() else {
            return ProcessKillResult::default();
        };
        match registry
            .iter_mut()
            .find(|entry| entry.session_id.as_deref() == Some(process_id))
        {
            Some(entry) if entry.status.as_deref() != Some("exited") => {
                entry.status = Some("exited".into());
                entry.exit_code = Some(143);
                ProcessKillResult {
                    status: Some("killed".into()),
                    exit_code: Some(143),
                    ..Default::default()
                }
            }
            Some(_) => ProcessKillResult {
                status: Some("already_exited".into()),
                ..Default::default()
            },
            None => ProcessKillResult {
                status: Some("not_found".into()),
                ..Default::default()
            },
        }
    }

    /// Canned stop-all: flip every running registry row; return the count.
    pub(super) fn canned_stop(&mut self) -> i64 {
        let Some(registry) = self.fixture_processes.as_mut() else {
            return 0;
        };
        let mut killed = 0;
        for entry in registry.iter_mut() {
            if entry.status.as_deref() != Some("exited") {
                entry.status = Some("exited".into());
                entry.exit_code = Some(143);
                killed += 1;
            }
        }
        killed
    }

    /// `--screenshot chat --auth-stale`: raise the same AUTH_STALE state the
    /// live status handler raises (fixture mode only, no gateway involved).
    pub(super) fn emit_fixture_auth_stale(&mut self) {
        if !self.fixture {
            return;
        }
        self.state.error = crate::connect::AUTH_STALE_MESSAGE.into();
        self.state.error_auth_stale = true;
        self.mark_dirty();
    }

    /// Fixture mode (card Q9): one approval (server-request shape) and one
    /// clarify, through the same reducer path as live prompts.
    pub(super) async fn emit_fixture_prompts(&mut self) {
        if !self.fixture {
            return;
        }
        let approval = approval_prompt(
            Some("fx-approval-1".to_owned()),
            &json!({
                "session_id": self.state.runtime_id,
                "request_id": "fx-approval-req-1",
                "command": "make install",
                "description": "Fixture: install build tools",
                "choices": ["once", "session", "always", "deny"],
                "allow_permanent": true,
                "allow_session": true,
            }),
        );
        let clarify = clarify_prompt(
            Some("fx-clarify-1".to_owned()),
            Some("fx-clarify-req-1".to_owned()),
            &[ClarifyQuestion {
                qid: "q0".to_owned(),
                question: "Which branch should the fixture use?".to_owned(),
                // Six options (card t_eb1bd4f5): the row must stay one line
                // per option and scroll sideways, with no overflow affordance.
                choices: Some(vec![
                    "main".to_owned(),
                    "dev".to_owned(),
                    "staging".to_owned(),
                    "release/2.0".to_owned(),
                    "hotfix/login-timeout".to_owned(),
                    "experimental/streaming-tools-rewrite".to_owned(),
                ]),
                multi_select: false,
            }],
            None,
        );
        let batch = clarify_prompt(
            Some("fx-batch-1".to_owned()),
            Some("fx-batch-req-1".to_owned()),
            &[
                ClarifyQuestion {
                    qid: "q0".to_owned(),
                    question: "Which base branch should the fixture use?".to_owned(),
                    choices: Some(vec!["main".to_owned(), "dev".to_owned()]),
                    multi_select: false,
                },
                ClarifyQuestion {
                    qid: "q1".to_owned(),
                    question: "Which checks should run?".to_owned(),
                    // Six options (card t_a80f1d9b): the chips must stay one
                    // line each and scroll sideways, like the single-choice row.
                    // The first three keep their order: the smoke picks by index.
                    choices: Some(vec![
                        "lint".to_owned(),
                        "test".to_owned(),
                        "docs".to_owned(),
                        "fmt".to_owned(),
                        "clippy".to_owned(),
                        "color-literal guard".to_owned(),
                    ]),
                    multi_select: true,
                },
                ClarifyQuestion {
                    qid: "q2".to_owned(),
                    question: "What should the commit say?".to_owned(),
                    choices: None,
                    multi_select: false,
                },
            ],
            // Replay: q0 is already locked by the server.
            Some(&std::collections::BTreeMap::from([(
                "q0".to_owned(),
                Some("main".to_owned()),
            )])),
        );
        for prompt in [approval, clarify, batch].into_iter().flatten() {
            self.apply_gateway_event(
                None,
                GatewayEvent::PromptRequested {
                    prompt: Box::new(prompt),
                },
            )
            .await;
        }
    }

    /// Fixture session switch: the canned histories of the fixture sessions,
    /// after a simulated dashboard round trip (`FIXTURE_RESUME_MS`). A
    /// superseded switch drops its result, like the real flow.
    pub(super) async fn fixture_resume(&mut self, stored_id: &str, generation: u64) -> bool {
        tokio::time::sleep(Duration::from_millis(FIXTURE_RESUME_MS)).await;
        if generation != self.current_gen() {
            return false;
        }
        let rows: Vec<RowView> = fixture_history(stored_id)
            .iter()
            .enumerate()
            .map(|(index, (role, text))| {
                let message = Message::new(
                    format!("fx-hist-{stored_id}-{index}"),
                    stored_id.to_owned(),
                    *role,
                    (*text).to_owned(),
                    core::now_ms() + index as i64,
                );
                RowView::from_message(&message)
            })
            .collect();
        self.state.rows = rows;
        self.state.bind_runtime(FX_RUNTIME_ID, false);
        true
    }

    /// Fixture gateway side of `session.resume` (card t_67bb7850): record
    /// the call, then re-deliver the parked requests as replayed, through the
    /// same handler the ws reader feeds.
    pub(super) async fn fixture_resume_open_requests(&mut self, params: &Value) {
        record_fixture_call("session.resume", params);
        let open = FIXTURE_OPEN_REQUESTS
            .lock()
            .expect("fixture open requests poisoned")
            .clone();
        for (id, method, body) in open {
            self.on_server_request(id, method, &body, true).await;
        }
    }

    pub(super) fn start_fixture(&mut self) {
        self.fixture = true;
        // Q11: the canned gateway serves one catalog entry, so the fixture
        // exercises both the local and the gateway menu rows.
        if let Ok(mut guard) = self.catalog.lock() {
            *guard = slash::parse_catalog(&json!({
                "pairs": [["/usage", "Show token usage"]]
            }));
        }
        // Q23: a canned catalog for the model picker and the reasoning rule:
        // one model with reasoning that cannot be turned off, one without
        // any reasoning parameter, and one with the full scale.
        if let Ok(mut guard) = self.models.lock()
            && let Ok(parsed) = serde_json::from_value::<hermes_proto::rest::ModelOptionsResponse>(
                json!({
                    // The profile's configured default (contract ModelOptionsResult).
                    "provider": "nous",
                    "model": "glm-x",
                    "providers": [{
                        "slug": "nous",
                        "name": "Nous",
                        "models": ["glm-x", "plain-y", "full-z"],
                        "capabilities": {
                            "glm-x": { "supports_reasoning": true, "can_disable_reasoning": false, "supports_tools": true },
                            "plain-y": { "supports_reasoning": false },
                            "full-z": { "supports_reasoning": true, "can_disable_reasoning": true }
                        }
                    }]
                }),
            )
        {
            *guard = parsed;
        }
        // In-memory only by default (the shipped --chatsmoke: no sockets, no
        // stores); the fixture_persist seam — engine tests — keeps the OPEN
        // temp store so persistence round-trips without sockets.
        if self.cfg.fixture_persist {
            if let Some(error) = self.open_stores() {
                self.state.error = error;
                self.mark_dirty();
            }
        } else {
            self.store = None;
            self.profiles = None;
        }
        self.state.reset_for_session(FX_STORED_ID);
        self.state.bind_runtime(FX_RUNTIME_ID, false);
        self.state.title = "Fixture chat".into();
        self.sessions = vec![SessionEntry {
            session_id: FX_STORED_ID.to_owned(),
            title: "Fixture chat".to_owned(),
            updated_at: core::now_ms(),
        }];
        // E1.3: the canned process registry — the same rows the smoke +
        // unit tests assert against (deterministic; no sockets involved).
        self.fixture_processes = Some(fixture_process_registry());
        self.processes = core::process_views(
            self.fixture_processes
                .as_deref()
                .expect("registry just seeded"),
        );
        // With the persist seam the registry row exists too (restart-parity
        // coverage for the picker); in-memory mode drops it with the rest.
        self.run_writes(vec![WriteAction::UpsertSession(SessionRecord {
            session_id: FX_STORED_ID.to_owned(),
            title: "Fixture chat".to_owned(),
            created_at: now_ms(),
            updated_at: now_ms(),
        })]);
        self.gateway_label = "connected";
        self.mark_dirty();
    }

    pub(super) fn spawn_fixture_turn(&mut self, hold: bool) {
        self.spawn_fixture_sequence(fixture_turn_sequence(hold));
    }

    /// Run one canned event sequence as the turn's gateway stream.
    pub(super) fn spawn_fixture_sequence(&mut self, sequence: Vec<(Duration, GatewayEvent)>) {
        let tx = self.fixture_tx.clone();
        self.fixture_turn = Some(tokio::spawn(async move {
            for (delay, event) in sequence {
                tokio::time::sleep(delay).await;
                if tx.send(event).await.is_err() {
                    break; // the engine dropped
                }
            }
        }));
        // A fresh submit re-opens canned delivery (an interrupt may have
        // been dropping the PREVIOUS turn's residue — real-gateway parity:
        // a new model call streams again).
        self.fixture_drop = false;
    }
}
