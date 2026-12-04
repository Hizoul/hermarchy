//! Session lifecycle: store open, profile activate and wiring, bind and resume, /new reset, registry reload and the replay of parked prompts (second pass, no behaviour change).

use super::*;

impl EngineTask {
    /// Open-or-reuse both stores; a failure surfaces in the error field (the
    /// chat stays usable as soon as the stores open).
    pub(super) fn open_stores(&mut self) -> Option<String> {
        if self.store.is_none() {
            let opened = match &self.cfg.store_dir {
                Some(dir) => Store::open(dir.join("chat.db")),
                None => Store::open_default(),
            };
            match opened {
                Ok(store) => self.store = Some(store),
                Err(e) => return Some(format!("chat store unavailable: {e}")),
            }
        }
        if self.profiles.is_none() {
            let opened = match &self.cfg.profiles_dir {
                Some(dir) => ProfileStore::open(dir),
                None => ProfileStore::open_default(),
            };
            match opened {
                Ok(profiles) => self.profiles = Some(profiles),
                Err(e) => return Some(format!("profile store unavailable: {e}")),
            }
        }
        None
    }

    /// Attach to a saved connection profile (secrets via the profile store).
    /// Production path: the profile MUST exist. With BOTH injected seams
    /// (credential + ws config — the live-e2e / loopback-test path) the
    /// profile store is skipped.
    pub(super) async fn activate(&mut self, profile_id: String) {
        // Fixture mode (--demo, --screenshot, --chatsmoke) owns the state:
        // the page's activate("") must not look for a saved profile and
        // show the "No saved connection profile" error over the fixture.
        if self.fixture {
            return;
        }
        let test_seam = self.cfg.credential.is_some() && self.cfg.ws_config.is_some();
        if test_seam {
            // Both stores open from the OVERRIDDEN dirs (hermetic for the
            // live-e2e/engine tests; production runs never use the seam).
            if let Some(error) = self.open_stores() {
                self.state.error = error;
                self.mark_dirty();
                return;
            }
            let credential = self.cfg.credential.take().expect("seam checked");
            let ws_config = self.cfg.ws_config.take().expect("seam checked");
            let renewer = self.cfg.renewer.take();
            self.wire_profile(credential, ws_config, profile_id, renewer);
            return;
        }
        if let Some(error) = self.open_stores() {
            self.state.error = error;
            self.mark_dirty();
            return;
        }
        if let Some(active) = &self.profile
            && active.profile_id == profile_id
        {
            // Re-activate: the explicit connect() is also the AUTH_EXPIRED
            // way back in (mobile connect() parity).
            active.ws.connect();
            self.mark_dirty();
            return;
        }
        let profiles = self.profiles.as_ref().expect("profiles opened");
        let snapshot = profiles.snapshot();
        let profile = if profile_id.is_empty() {
            snapshot.selected().cloned()
        } else {
            snapshot.by_id(&profile_id).cloned()
        };
        let Some(profile) = profile else {
            self.state.error =
                "No saved connection profile — connect on the Connect screen.".into();
            self.mark_dirty();
            return;
        };
        let secrets = self
            .profiles
            .as_ref()
            .expect("profiles opened")
            .secrets_for(&profile.id);
        let auth = WireAuth::from_profile(&profile, &secrets).with_renewal(
            self.profiles.as_ref().expect("profiles opened").clone(),
            profile.clone(),
        );
        self.media_auth = Some(auth.media());
        let ws_config = WsConfig::new(auth.endpoint.to_string());
        let renewer = Some(auth.renewer());
        let credential: Box<dyn CredentialSource> =
            Box::new(CallbackSource::new(move |_generation| {
                let auth = auth.clone();
                Box::pin(async move { auth.acquire().await })
            }));
        self.wire_profile(credential, ws_config, profile.id.clone(), renewer);
    }

    /// Spawn the ws client + its inbox forwarders (status + events), record
    /// the ActiveProfile, mark the registry + restore flows pending.
    pub(super) fn wire_profile(
        &mut self,
        credential: Box<dyn CredentialSource>,
        ws_config: WsConfig,
        profile_id: String,
        renewer: Option<Renewer>,
    ) {
        let generation = self.generation + 1;
        self.generation = generation;
        // Scope change: the dedupe history belongs to the previous profile.
        self.stream_gate.reset();
        // Card t_30973a07: a new generation gets a fresh renewal budget.
        self.renewer = renewer;
        self.reauth = Reauth::default();
        let ws = WsClient::spawn_boxed(ws_config, credential);
        // First connect of the fresh generation: spawn_boxed starts
        // DISCONNECTED on purpose (mobile parity — the explicit connect() is
        // the only way in; re-activate's connect() above is the AUTH_EXPIRED
        // exit). Without this a fresh activation never opens a socket and
        // can_submit stays false forever (T11 live-e2e catch).
        ws.connect();
        // Status forwarder.
        let mut status_rx = ws.subscribe_status();
        let status_inbox = self.inbox_tx.clone();
        tokio::spawn(async move {
            loop {
                if status_rx.changed().await.is_err() {
                    break;
                }
                let status = *status_rx.borrow();
                if status_inbox
                    .send(Inbox::Status { generation, status })
                    .is_err()
                {
                    break;
                }
            }
        });
        // Event forwarder (the Lagged recovery is the resync op).
        let mut events_rx = ws.subscribe_events();
        let events_inbox = self.inbox_tx.clone();
        tokio::spawn(async move {
            loop {
                match events_rx.recv().await {
                    Ok(incoming) => {
                        if events_inbox
                            .send(Inbox::Incoming {
                                generation,
                                incoming,
                            })
                            .is_err()
                        {
                            break;
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => {
                        let _ = events_inbox.send(Inbox::Lagged { generation });
                        break;
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
        });
        self.profile = Some(ActiveProfile { profile_id, ws });
        self.pending_restore = true;
        // Q11: a new connection starts with no catalog; the Connected status
        // fetches it again (see handle_status).
        if let Ok(mut guard) = self.catalog.lock() {
            guard.clear();
        }
        self.mark_dirty();
    }

    /// `session.create {source:"desktop"}` with the 10 s guard.
    pub(super) async fn create_session(&mut self) -> Option<(String, String)> {
        self.creating = true;
        let result = self
            .ws()
            .expect("profile checked by deliver")
            .call_with_timeout(
                "session.create",
                serde_json::to_value(SessionCreateParams {
                    source: Some(DESKTOP_SESSION_SOURCE.to_owned()),
                    ..SessionCreateParams::default()
                })
                .unwrap_or_else(|_| json!({})),
                CREATE_TIMEOUT,
            )
            .await;
        self.creating = false;
        match result {
            Ok(raw) => match serde_json::from_value::<wire::CreatedSession>(raw) {
                Ok(decoded) => {
                    let runtime_id = decoded.session_id.unwrap_or_default();
                    let stored_id = decoded.stored_session_id.unwrap_or_default();
                    if runtime_id.is_empty() || stored_id.is_empty() {
                        self.fail_error("session.create returned no session ids.");
                        None
                    } else {
                        Some((runtime_id, stored_id))
                    }
                }
                Err(e) => {
                    self.fail_error(format!("session.create decode failed: {e}"));
                    None
                }
            },
            Err(_) => {
                self.fail_error("Session creation failed or timed out.");
                None
            }
        }
    }

    /// Bind the freshly created session: the FIRST binding keeps the composed
    /// rows (their store entries re-key via `Rekey`), later bindings reset
    /// (a real session switch). Also registers the session.
    pub(super) fn bind_session(&mut self, stored: &str, runtime: &str) {
        let first_bind = self.state.stored_id.is_empty();
        if self.state.stored_id != stored {
            if first_bind {
                self.state.stored_id = stored.to_owned();
            } else {
                self.state.reset_for_session(stored);
            }
        }
        self.state.bind_runtime(runtime, false);
        let mut writes = vec![WriteAction::UpsertSession(SessionRecord {
            session_id: stored.to_owned(),
            title: String::new(),
            created_at: now_ms(),
            updated_at: now_ms(),
        })];
        if first_bind {
            for row in self.state.rows.clone() {
                writes.push(WriteAction::Rekey {
                    id: row.id.clone(),
                    to_session: stored.to_owned(),
                });
            }
        }
        self.run_writes(writes);
        self.mark_dirty();
        self.request_usage(); // E4.6: meter read on session open
        self.request_reasoning_read(false); // Q23: the pill's level
    }

    /// The user-row canonical binding: `prompt.submit.user_row_id` re-keys
    /// the live row onto the canonical row id (mobile keeps live id +
    /// restId separately; the desktop MVP re-keys — recorded decision).
    pub(super) async fn bind_user_row(&mut self, live_id: String, row_key: i64) {
        let canonical = format!("rest-{}-{}", self.state.stored_id, row_key);
        if let Some(idx) = self.state.rows.iter().position(|r| r.id == live_id) {
            self.state.rows[idx].id = canonical.clone();
        }
        let Some(store) = self.store.clone() else {
            return;
        };
        let stored_id = self.state.stored_id.clone();
        let _ = tokio::task::spawn_blocking(move || -> Result<(), hermes_store::StoreError> {
            let Some(old) = store.get_message(live_id.clone())? else {
                return Ok(());
            };
            let mut bound = old.clone();
            bound.id = canonical.clone();
            // The canonical id IS the row identity on this store.
            bound.rest_id = None;
            bound.provenance = Provenance::Unknown;
            bound.session_id = stored_id;
            store.upsert_message(bound)?;
            let _ = store.delete_unconfirmed_message(live_id);
            Ok(())
        })
        .await;
        self.mark_dirty();
    }

    /// Session switch / restore: fresh binding + transcript reload + the
    /// canonical merge (the resume result carries the projected history when
    /// `omit_messages` is unset). Returns success.
    ///
    /// `generation` is the switch generation this flow serves. The transcript is
    /// cleared and a loading snapshot is flushed BEFORE the network call, so
    /// the previous chat's rows never reach the screen for the new one. A
    /// flow whose generation is superseded while it waits drops its result.
    pub(super) async fn resume_flow(&mut self, stored_id: String, generation: u64) -> bool {
        self.rows_gen = generation;
        self.loading = true;
        let ok = self.resume_flow_inner(stored_id, generation).await;
        self.loading = false;
        ok
    }

    async fn resume_flow_inner(&mut self, stored_id: String, generation: u64) -> bool {
        let was_turning = self.state.streaming.is_some();
        if was_turning {
            // A switch cancels any open turn state (mobile resets streaming
            // on session switches).
        }
        self.state.reset_for_session(&stored_id);
        // reset_for_session cleared the title; the registry carries the
        // saved one (re-upserting "" would clobber it in the store until a
        // fresh session.title event).
        self.state.title = self
            .sessions
            .iter()
            .find(|s| s.session_id == stored_id)
            .map(|s| s.title.clone())
            .unwrap_or_default();
        self.mark_dirty();
        // The loading frame: old rows are gone, the new history is pending.
        self.flush();
        if self.fixture {
            return self.fixture_resume(&stored_id, generation).await;
        }
        if self.profile.is_none() {
            self.fail_error("Connect to a dashboard first (Connect screen).");
            return false;
        }
        let raw = self
            .ws()
            .expect("profile checked")
            .call_with_timeout(
                "session.resume",
                serde_json::to_value(SessionResumeParams {
                    session_id: stored_id.clone(),
                    source: Some(DESKTOP_SESSION_SOURCE.to_owned()),
                    // omit_messages UNSET: the result carries the history.
                    omit_messages: None,
                    profile: None,
                })
                .unwrap_or_else(|_| json!({})),
                SUBMIT_TIMEOUT,
            )
            .await;
        let Ok(raw) = raw else {
            self.fail_error("Session resume failed or timed out.");
            return false;
        };
        let Ok(decoded) = serde_json::from_value::<wire::ResumedSession>(raw.clone()) else {
            self.fail_error("session.resume decode failed.");
            return false;
        };
        let runtime = decoded.session_id.unwrap_or_default();
        if runtime.is_empty() {
            self.fail_error("session.resume returned no runtime id.");
            return false;
        }
        if generation != self.current_gen() {
            // Superseded by a newer switch while the call was in flight: the
            // newer flow owns the engine state now, so this answer is dropped.
            return false;
        }
        self.state.bind_runtime(&runtime, false);
        // Reconnect replay (card Q9): a parked approval comes back on the
        // resume payload (`pending_approval`) and from the approval queue.
        // Parked clarify requests replay as server requests (open_requests).
        self.replay_pending_prompts(&runtime, &raw).await;
        // Canonical merge + store reload (fixture: memory-only).
        if !self.fixture
            && let Some(store) = self.store.clone()
        {
            let canonical =
                build_canonical_rows(&stored_id, decoded.messages.as_deref().unwrap_or(&[]));
            let stored_for_merge = stored_id.clone();
            let merge_result = tokio::task::spawn_blocking(move || {
                merge_canonical_rows(&store, &stored_for_merge, canonical)
            })
            .await;
            match merge_result {
                Ok(Ok(())) => {}
                Ok(Err(e)) => {
                    self.fail_error(format!("canonical merge failed: {e}"));
                    return false;
                }
                Err(e) => {
                    self.fail_error(format!("canonical merge panicked: {e}"));
                    return false;
                }
            }
            if let Some(store) = self.store.clone() {
                let _ = self.state.load_rows_from_store(&store);
            }
        }
        self.run_writes(vec![WriteAction::UpsertSession(SessionRecord {
            session_id: stored_id.clone(),
            title: self.state.title.clone(),
            created_at: now_ms(),
            updated_at: now_ms(),
        })]);
        self.request_usage(); // E4.6: meter read on session open
        self.request_reasoning_read(false); // Q23: the pill's level
        true
    }

    /// The `/new` reset: a fresh unbound chat (the next prompt creates the
    /// session). The registry rides the ACTIVE session, so its rows drop too.
    pub(super) fn reset_for_new_session(&mut self) {
        self.state = core::EngineState {
            seen_seqs: self.state.seen_seqs.clone(),
            epoch: self.state.epoch.clone(),
            ..core::EngineState::default()
        };
        self.processes.clear();
        self.mark_dirty();
    }

    /// Surface what the gateway still holds for a session on (re)attach: the
    /// resume payload's `pending_approval`, then the approval queue
    /// (`approval.pending`). Best-effort: a failed read leaves the cards for
    /// the next resume. Dedupe is the reducer's (same request id = same card).
    pub(super) async fn replay_pending_prompts(&mut self, runtime: &str, resume: &Value) {
        if let Some(pending) = resume.get("pending_approval").filter(|v| v.is_object())
            && let Some(prompt) = approval_prompt(None, pending)
        {
            self.state.upsert_prompt(prompt);
        }
        let Some(ws) = self.ws().cloned() else {
            return;
        };
        let params = ApprovalPendingParams {
            session_id: runtime.to_owned(),
        };
        let Ok(result) = ws.call_typed(&APPROVAL_PENDING, params).await else {
            return;
        };
        for item in result.approvals {
            let Ok(value) = serde_json::to_value(&item) else {
                continue;
            };
            if let Some(prompt) = approval_prompt(None, &value) {
                self.state.upsert_prompt(prompt);
            }
        }
        self.mark_dirty();
    }

    /// Reconnect re-attach (card t_95ea6ce8). A bound session's still-open
    /// server requests (parked clarify and approval prompts) come back only on
    /// a `session.resume` reply, as `open_requests` re-delivered through the
    /// ws reader with `replayed: true`. The reply's body is ignored here:
    /// `resume_flow` would clear the transcript and prompts. Prompts already
    /// open keep their state, and a re-delivered request with the same
    /// server id upserts into its existing card, so nothing duplicates.
    pub(super) async fn reattach_open_requests(&mut self) {
        let runtime = self.state.runtime_id.clone();
        let stored = self.state.stored_id.clone();
        if runtime.is_empty() || stored.is_empty() {
            return;
        }
        let params = serde_json::to_value(SessionResumeParams {
            session_id: stored,
            source: Some(DESKTOP_SESSION_SOURCE.to_owned()),
            // The transcript is not needed here; only `open_requests` is.
            omit_messages: Some(true),
            profile: None,
        })
        .unwrap_or_else(|_| json!({}));
        if self.fixture {
            // Fixture gateway (card t_67bb7850): same call, scripted reply.
            self.fixture_resume_open_requests(&params).await;
            return;
        }
        let Some(ws) = self.ws().cloned() else {
            return;
        };
        if let Err(err) = ws
            .call_with_timeout("session.resume", params, SUBMIT_TIMEOUT)
            .await
        {
            eprintln!("[clarify-trace] reconnect re-attach failed: {err:?}");
        }
    }

    /// Restart parity: resume the most recent registry session on the first
    /// connect after an activate.
    pub(super) async fn restore_last(&mut self) {
        self.reload_registry().await;
        if let Some(latest) = self.sessions.first().cloned() {
            let generation = self.current_gen();
            let _ = self.resume_flow(latest.session_id, generation).await;
            self.mark_dirty();
        }
    }

    /// Registry (re)load — the picker data (most recent first).
    pub(super) async fn reload_registry(&mut self) {
        let registry = if self.fixture {
            vec![SessionEntry {
                session_id: FX_STORED_ID.to_owned(),
                title: "Fixture chat".to_owned(),
                updated_at: core::now_ms(),
            }]
        } else if let Some(store) = self.store.clone() {
            let loaded = tokio::task::spawn_blocking(move || store.list_sessions()).await;
            match loaded {
                Ok(Ok(records)) => records
                    .into_iter()
                    .map(|record| SessionEntry {
                        session_id: record.session_id,
                        title: record.title,
                        updated_at: record.updated_at,
                    })
                    .collect(),
                Ok(Err(e)) => {
                    self.state.error = format!("session registry load failed: {e}");
                    self.sessions.clone()
                }
                Err(_) => self.sessions.clone(),
            }
        } else {
            self.sessions.clone()
        };
        self.sessions = registry;
        self.mark_dirty();
    }
}
