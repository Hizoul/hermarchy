//! Q23 chat model and reasoning pickers, engine side: the `config.set` /
//! `config.get` calls for the session model and reasoning level, the
//! `model.options` catalog fetch, and the picker-open request. The rules
//! (capabilities, labels, row filter) live in `chat_model`; this file is the
//! wire. Mobile: `ChatModelSwitchDelegate.kt` (model switch, reasoning
//! `setReasoningLevel`) and `ChatViewModel.kt` (`handleReasoningSlashCommand`).

use super::*;
use hermes_proto::methods::MODEL_OPTIONS;
use hermes_proto::rest::ModelOptionsResponse;

impl EngineTask {
    /// Publish a picker-open request (the screen opens the picker once per
    /// new value of the snapshot's `picker_request`).
    pub(super) fn request_picker(&mut self, kind: &str) {
        self.picker_seq += 1;
        self.picker_request = format!("{kind}#{}", self.picker_seq);
        self.mark_dirty();
    }

    /// The reasoning pill and picker state for the snapshot: the session's
    /// reported level, the write in flight, and the rule the session model's
    /// capabilities give (full scale when the catalog does not list it).
    pub(super) fn reasoning_view(&self) -> chat_model::ReasoningView {
        let rule = match self.models.lock() {
            Ok(guard) => chat_model::reasoning_rule(chat_model::find_caps(
                &guard,
                self.state.session_model.as_deref(),
            )),
            Err(_) => chat_model::reasoning_rule(None),
        };
        chat_model::ReasoningView {
            level: self.state.reasoning_level.clone(),
            pending: self.state.reasoning_pending.clone(),
            rule,
        }
    }

    /// Switch the session model (`config.set` key `model`). A picker choice
    /// and a typed `/model <args>` both come here. The answer lands as
    /// `SessionModelSet`, so the engine never waits on the socket.
    pub(super) fn op_set_session_model(
        &mut self,
        spec: String,
        label: Option<String>,
        notify: bool,
    ) {
        if self.fixture {
            record_fixture_call(CONFIG_SET.name, &json!({ "key": "model", "value": spec }));
            if let Some(label) = label {
                self.state.session_model = Some(label);
            }
            if notify {
                self.slash_notice("Session model changed.".into());
            }
            self.mark_dirty();
            return;
        }
        let Some(runtime) = self.active_runtime() else {
            self.slash_notice("No active session. Use `/new` to create one.".into());
            return;
        };
        let Some(ws) = self.ws().cloned() else {
            self.slash_notice("Could not change the model: not connected.".into());
            return;
        };
        let params = serde_json::to_value(ConfigSetParams {
            key: "model".into(),
            value: spec,
            session_id: Some(runtime.clone()),
            scope: None,
            confirm_expensive_model: None,
        })
        .unwrap_or(Value::Null);
        let tx = self.inbox_tx.clone();
        tokio::spawn(async move {
            let result = ws
                .call_with_options(CONFIG_SET.name, params, SLASH_EXEC_TIMEOUT, true)
                .await
                .map_err(|e| e.to_string());
            let _ = tx.send(Inbox::Op(ChatOp::SessionModelSet {
                runtime_id: runtime,
                label,
                notify,
                result,
            }));
        });
    }

    pub(super) fn on_session_model_set(
        &mut self,
        runtime_id: String,
        label: Option<String>,
        notify: bool,
        result: Result<Value, String>,
    ) {
        if runtime_id != self.state.runtime_id {
            // The session changed while the call was in flight.
            return;
        }
        match result {
            Ok(_) => {
                if let Some(label) = label {
                    self.state.session_model = Some(label);
                }
                if notify {
                    self.slash_notice("Session model changed.".into());
                }
                // Live usage names the model too; the meter refresh keeps the
                // label and the reasoning rule on the gateway's answer.
                self.request_usage();
            }
            Err(e) => {
                if notify {
                    self.slash_notice(format!("Could not change the model: {e}"));
                }
            }
        }
        self.mark_dirty();
    }

    /// Write the reasoning level or a display value (`config.set` key
    /// `reasoning`). Mobile `setReasoningLevel`: one write at a time, and the
    /// capability checks apply unless the scope is global. `scope` is empty
    /// when the user typed none (a level then goes to the session; a display
    /// value is sent without a scope, as mobile does).
    pub(super) fn op_set_reasoning(
        &mut self,
        value: String,
        scope: String,
        enforce: bool,
        notify: bool,
    ) {
        let is_level = chat_model::is_reasoning_level(&value);
        let value = if is_level {
            value.to_lowercase()
        } else {
            value
        };
        if is_level && enforce {
            let rule = self.reasoning_view().rule;
            if !rule.supported {
                if notify {
                    self.slash_notice("Reasoning is not supported for the current model.".into());
                }
                return;
            }
            if value == "none" && !rule.can_disable {
                if notify {
                    self.slash_notice(
                        "Reasoning cannot be disabled for this model (always on).".into(),
                    );
                }
                return;
            }
        }
        if is_level && self.state.reasoning_pending.is_some() {
            if notify {
                self.slash_notice("A reasoning change is already in progress.".into());
            }
            return;
        }
        let scope_param = if !scope.is_empty() {
            Some(scope.clone())
        } else if is_level {
            Some("session".to_owned())
        } else {
            None
        };
        if self.fixture {
            record_fixture_call(
                CONFIG_SET.name,
                &json!({ "key": "reasoning", "value": value }),
            );
            if is_level {
                self.state.reasoning_level = Some(value.clone());
            }
            if notify {
                self.slash_notice(format!("reasoning: {value}"));
            }
            self.mark_dirty();
            return;
        }
        let Some(runtime) = self.active_runtime() else {
            if notify {
                self.slash_notice("Reasoning controls require an active session.".into());
            }
            return;
        };
        let Some(ws) = self.ws().cloned() else {
            if notify {
                self.slash_notice("Could not change reasoning: not connected.".into());
            }
            return;
        };
        if is_level {
            self.state.reasoning_pending = Some(value.clone());
        }
        self.mark_dirty();
        let params = serde_json::to_value(ConfigSetParams {
            key: "reasoning".into(),
            value: value.clone(),
            session_id: Some(runtime.clone()),
            scope: scope_param,
            confirm_expensive_model: None,
        })
        .unwrap_or(Value::Null);
        let tx = self.inbox_tx.clone();
        tokio::spawn(async move {
            let result = ws
                .call_with_options(CONFIG_SET.name, params, SLASH_EXEC_TIMEOUT, true)
                .await
                .map_err(|e| e.to_string());
            let _ = tx.send(Inbox::Op(ChatOp::ReasoningSet {
                runtime_id: runtime,
                value,
                notify,
                result,
            }));
        });
    }

    pub(super) fn on_reasoning_set(
        &mut self,
        runtime_id: String,
        value: String,
        notify: bool,
        result: Result<Value, String>,
    ) {
        if runtime_id != self.state.runtime_id {
            return;
        }
        let is_level = chat_model::is_reasoning_level(&value);
        if is_level {
            self.state.reasoning_pending = None;
        }
        match result {
            Ok(answer) => {
                // Mobile: the answer must name the key and a value.
                let echo = answer
                    .get("value")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|v| !v.is_empty())
                    .map(str::to_owned);
                let key_ok = answer.get("key").and_then(Value::as_str) == Some("reasoning");
                match (key_ok, echo) {
                    (true, Some(echo)) => {
                        if is_level {
                            self.state.reasoning_level = Some(echo.clone());
                        }
                        if notify {
                            self.slash_notice(format!("reasoning: {echo}"));
                        }
                    }
                    _ => {
                        if notify {
                            self.slash_notice(
                                "Could not change reasoning: unexpected config.set answer.".into(),
                            );
                        }
                    }
                }
            }
            Err(e) => {
                if notify {
                    self.slash_notice(format!("Could not change reasoning: {e}"));
                }
            }
        }
        self.mark_dirty();
    }

    /// Read the session's reasoning level (`config.get` key `reasoning`):
    /// on bind, and for the `/reasoning` status line (`notify`).
    pub(super) fn request_reasoning_read(&mut self, notify: bool) {
        if self.fixture {
            return;
        }
        let Some(runtime) = self.active_runtime() else {
            if notify {
                self.slash_notice("Reasoning controls require an active session.".into());
            }
            return;
        };
        let Some(ws) = self.ws().cloned() else {
            return;
        };
        let params = serde_json::to_value(ConfigGetParams {
            key: "reasoning".into(),
            session_id: Some(runtime.clone()),
            cwd: None,
        })
        .unwrap_or(Value::Null);
        let tx = self.inbox_tx.clone();
        tokio::spawn(async move {
            let result = ws
                .call_with_options(CONFIG_GET.name, params, SLASH_EXEC_TIMEOUT, true)
                .await
                .map_err(|e| e.to_string());
            let _ = tx.send(Inbox::Op(ChatOp::ReasoningRead {
                runtime_id: runtime,
                notify,
                result,
            }));
        });
    }

    pub(super) fn on_reasoning_read(
        &mut self,
        runtime_id: String,
        notify: bool,
        result: Result<Value, String>,
    ) {
        if runtime_id != self.state.runtime_id {
            return;
        }
        match result {
            Ok(answer) => {
                let value = answer
                    .get("value")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|v| !v.is_empty())
                    .map(str::to_owned);
                let display = answer
                    .get("display")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|v| !v.is_empty())
                    .unwrap_or("unknown")
                    .to_owned();
                if let Some(level) = value
                    .as_deref()
                    .filter(|v| chat_model::is_reasoning_level(v))
                {
                    self.state.reasoning_level = Some(level.to_lowercase());
                }
                if notify {
                    self.slash_notice(format!(
                        "reasoning: {} · display {display}",
                        value.as_deref().unwrap_or("unknown")
                    ));
                }
            }
            Err(e) => {
                if notify {
                    self.slash_notice(format!("Could not read reasoning status: {e}"));
                }
            }
        }
        self.mark_dirty();
    }

    /// Fetch the provider/model catalog (`model.options`, mobile WS-first
    /// `ModelOptionsRepository`). Lands as `ModelsLoaded`.
    pub(super) fn fetch_models(&self, ws: WsClient, refresh: bool) {
        let models = self.models.clone();
        let tx = self.inbox_tx.clone();
        tokio::spawn(async move {
            let raw = ws
                .call_with_options(
                    MODEL_OPTIONS.name,
                    json!({ "include_unconfigured": false, "refresh": refresh }),
                    CATALOG_TIMEOUT,
                    true,
                )
                .await;
            if let Ok(value) = raw
                && let Ok(parsed) = serde_json::from_value::<ModelOptionsResponse>(value)
                && let Ok(mut guard) = models.lock()
            {
                *guard = parsed.providers;
                let _ = tx.send(Inbox::Op(ChatOp::ModelsLoaded));
            }
        });
    }

    /// `RefreshModels` op: fetch again on the live connection.
    pub(super) fn refresh_models(&self) {
        if self.fixture {
            return;
        }
        if let Some(ws) = self.ws().cloned() {
            self.fetch_models(ws, false);
        }
    }
}
