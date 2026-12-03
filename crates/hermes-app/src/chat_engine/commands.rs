//! Composer slash commands: local and gateway routing, /model reset, command catalog fetch and the system notices they post (Q11; second pass, no behaviour change).

use super::picker::NO_CHAT_MODEL_NOTICE;
use super::*;

impl EngineTask {
    /// A system notice row for a slash command's result (mobile
    /// `addSystemMessage`-style local feedback).
    pub(super) fn slash_notice(&mut self, text: String) {
        let key = format!("slash-{}", new_row_id());
        let mut writes = Vec::new();
        self.state.push_notice(&mut writes, &key, &text);
        self.run_writes(writes);
        self.mark_dirty();
    }

    /// Q11: a typed slash line, routed by `slash::route`. Local actions run
    /// here; a gateway command goes to `slash.exec`, falling back to
    /// `command.dispatch` on error (mobile `dispatchViaRpc`). Nothing on this
    /// path is ever sent as a prompt.
    pub(super) async fn op_slash(&mut self, text: String) {
        let catalog = self.catalog.lock().map(|g| g.clone()).unwrap_or_default();
        match slash::route(&text, &catalog) {
            Route::Prompt => {}
            Route::Local(Local::New) => self.reset_for_new_session(),
            Route::Local(Local::Interrupt) => self.op_interrupt().await,
            Route::Local(Local::Stop) => self.op_stop_all().await,
            Route::Local(Local::Help) => {
                let help = slash::help_text(&catalog);
                self.slash_notice(help);
            }
            Route::Unsupported { name } => self.slash_notice(slash::unsupported_notice(&name)),
            Route::ModelReset => self.op_model_reset().await,
            // Q23: the desktop's own model and reasoning routes (picker.rs).
            Route::ModelPicker => self.request_picker("model"),
            Route::ModelSet { spec } => self.op_set_session_model(spec, None, true),
            Route::ReasoningStatus => self.request_reasoning_read(true),
            Route::ReasoningSet(args) => {
                let enforce = args.scope.as_deref() != Some("global");
                self.op_set_reasoning(args.value, args.scope.unwrap_or_default(), enforce, true);
            }
            Route::Deferred { name } => self.slash_notice(slash::deferred_notice(&name)),
            Route::Unknown { name } => self.slash_notice(slash::unknown_notice(&name)),
            Route::Gateway { name, command } => self.op_slash_gateway(&name, command).await,
        }
    }

    /// `/model reset` (mobile `ChatModelSwitchDelegate.resetSessionModel`):
    /// `config.set` key `model` = `reset` on the bound session, which drops the
    /// session pin. Success refreshes the usage meter so the session model
    /// follows the gateway's answer; the echoed value is used when it names a
    /// model (older gateways echo the command, never a label).
    pub(super) async fn op_model_reset(&mut self) {
        const NAME: &str = "/model reset";
        if self.active_runtime().is_none() {
            // Empty chat: nothing is written; the pending pick (if any) is dropped.
            self.state.pending_model = None;
            self.slash_notice("Session model reset to the configured default.".into());
            self.mark_dirty();
            return;
        }
        if self.fixture {
            record_fixture_call(
                CONFIG_SET.name,
                &json!({ "key": "model", "value": "reset" }),
            );
            self.state.session_model = None;
            self.slash_notice("Session model reset to the configured default.".into());
            return;
        }
        let Some(runtime) = self.active_runtime() else {
            // Unreachable: the empty-chat branch above returned.
            self.slash_notice(NO_CHAT_MODEL_NOTICE.into());
            return;
        };
        let Some(ws) = self.ws().cloned() else {
            self.slash_notice(format!("Could not run {NAME}: not connected."));
            return;
        };
        let params = serde_json::to_value(ConfigSetParams {
            key: "model".into(),
            value: "reset".into(),
            session_id: Some(runtime.clone()),
            scope: None,
            confirm_expensive_model: None,
        })
        .unwrap_or(Value::Null);
        let result = ws
            .call_with_options(CONFIG_SET.name, params, SLASH_EXEC_TIMEOUT, true)
            .await;
        if runtime != self.state.runtime_id {
            // The session changed while the call was in flight: its answer is stale.
            return;
        }
        match result {
            Ok(value)
                if value
                    .get("key")
                    .and_then(Value::as_str)
                    .is_some_and(|k| k != "model") =>
            {
                self.slash_notice(format!(
                    "Could not run {NAME}: unexpected config.set answer."
                ));
            }
            Ok(value) => {
                let echoed = value
                    .get("value")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|v| !v.is_empty() && !v.eq_ignore_ascii_case("reset"));
                if let Some(model) = echoed {
                    self.state.session_model = Some(model.to_owned());
                }
                self.slash_notice("Session model reset to the configured default.".into());
                self.request_usage();
            }
            Err(e) => self.slash_notice(format!("Could not run {NAME}: {e}")),
        }
        self.mark_dirty();
    }

    pub(super) async fn op_slash_gateway(&mut self, name: &str, command: String) {
        if self.fixture {
            record_fixture_call(slash::SLASH_EXEC, &json!({ "command": command }));
            self.slash_notice(format!("fixture: {name} ran"));
            return;
        }
        let Some(runtime) = self.active_runtime() else {
            self.slash_notice(format!(
                "No active session yet. Send a message first, then run {name}."
            ));
            return;
        };
        let Some(ws) = self.ws().cloned() else {
            self.slash_notice(format!("Could not run {name}: not connected."));
            return;
        };
        let exec = ws
            .call_with_options(
                slash::SLASH_EXEC,
                json!({ "session_id": runtime, "command": command }),
                SLASH_EXEC_TIMEOUT,
                true,
            )
            .await;
        let notice = match exec {
            Ok(result) => slash::exec_output(name, &result),
            Err(_) => {
                let arg = command
                    .split_once(' ')
                    .map(|(_, rest)| rest.trim())
                    .unwrap_or("");
                let bare = name.trim_start_matches('/');
                let dispatch = ws
                    .call_with_options(
                        slash::COMMAND_DISPATCH,
                        json!({ "name": bare, "arg": arg, "session_id": runtime }),
                        SLASH_EXEC_TIMEOUT,
                        true,
                    )
                    .await;
                match dispatch {
                    Ok(result) => slash::exec_output(name, &result),
                    Err(e) => format!("Could not run {name}: {e}"),
                }
            }
        };
        self.slash_notice(notice);
    }

    /// Q11: fetch `commands.catalog` for this connection (mobile fetches it
    /// after connect; the cache lives as long as the connection). A failure
    /// leaves the catalog empty, so only the local commands are offered.
    pub(super) fn fetch_catalog(&self, ws: WsClient) {
        let catalog = self.catalog.clone();
        tokio::spawn(async move {
            let result = ws
                .call_with_options(slash::COMMANDS_CATALOG, json!({}), CATALOG_TIMEOUT, true)
                .await;
            if let Ok(raw) = result
                && let Ok(mut guard) = catalog.lock()
            {
                *guard = slash::parse_catalog(&raw);
            }
        });
    }
}
