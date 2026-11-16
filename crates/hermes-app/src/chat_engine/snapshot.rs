//! Engine snapshot assembly: dirty flag, one ChatSnapshot flush per inbox message, transcript rows with media URL resolution and queued-row projection (second pass, no behaviour change).

use super::*;

impl EngineTask {
    pub(super) fn mark_dirty(&mut self) {
        self.dirty = true;
    }

    pub(super) fn flush(&mut self) {
        if !self.dirty {
            return;
        }
        self.dirty = false;
        let turning = self.turn_open();
        let (model_label, model_is_default) = self.header_model();
        let snapshot = ChatSnapshot {
            rows: self.snapshot_rows(),
            active: !self.state.stored_id.is_empty(),
            stored_id: self.state.stored_id.clone(),
            title: self.state.title.clone(),
            gateway_label: self.gateway_label,
            can_submit: self.can_submit(),
            turning,
            status_label: self.state.status_label.clone(),
            thinking_label: crate::chat::thinking_label(&self.state.rows, turning),
            error: self.state.error.clone(),
            error_auth_stale: self.state.error_auth_stale,
            error_offers_new_chat: self.state.error == NOT_OWNED_ERROR_TEXT,
            sessions: self.sessions.clone(),
            processes: self.processes.clone(),
            proc_running_count: core::running_process_count(&self.processes),
            prompts: self.state.prompts.clone(),
            usage: crate::usage::meter_for_session(
                self.state.usage.as_ref(),
                self.state.usage_unavailable,
                self.state.session_model.as_deref(),
            ),
            export: self.pending_export.take(),
            session_model: self.state.session_model.clone(),
            model_label,
            model_is_default,
            rows_gen: self.rows_gen,
            loading: self.loading,
            reasoning: self.reasoning_view(),
            picker_request: self.picker_request.clone(),
        };
        let _ = self.snapshot_tx.send(snapshot);
    }

    /// Transcript rows plus the bound session's pending queued sends (user
    /// rows with status `queued`; they persist only once they are sent).
    pub(super) fn snapshot_rows(&self) -> Vec<crate::chat::RowView> {
        let media_auth = self.media_auth.as_ref();
        let mut rows: Vec<crate::chat::RowView> = self
            .state
            .rows
            .iter()
            .map(|row| {
                let mut row = row.clone();
                row.media = media::resolve_urls(&row.media, media_auth);
                row
            })
            .collect();
        rows.extend(
            self.queue
                .pending(&self.state.stored_id)
                .map(|queued| crate::chat::RowView {
                    id: format!("queued-{}", queued.id),
                    kind: crate::chat::KIND_USER,
                    text: crate::chat::escape_html(&queued.text),
                    status: "queued",
                    key: String::new(),
                    code_blocks: Vec::new(),
                    raw: queued.text.clone(),
                    timestamp: 0,
                    reasoning: String::new(),
                    detail: String::new(),
                    preview: String::new(),
                    terminal: None,
                    image_path: String::new(),
                    media: Vec::new(),
                }),
        );
        rows
    }
}
