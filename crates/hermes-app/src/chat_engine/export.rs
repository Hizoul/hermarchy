//! Chat export (mobile `chat_menu_export_chat`): fetch `session.export` and
//! hand the file to the bridge. Moved out of chat_engine.rs (card
//! t_b6967cef); behaviour unchanged.

use super::*;

impl EngineTask {
    /// Chat export (mobile `chat_menu_export_chat`): `session.export` for the
    /// stored session, `format: md`, `redact: true`. Non-blocking, like the
    /// usage read: the call runs on a spawned task and posts its result back.
    pub(super) fn request_export(&mut self) {
        let stored = self.state.stored_id.clone();
        if stored.is_empty() {
            self.fail_error("Nothing to export yet: send a message first.");
            return;
        }
        if self.fixture {
            let file = chat_export::fixture_export();
            let _ = self
                .inbox_tx
                .send(Inbox::Op(ChatOp::ExportFetched { result: Ok(file) }));
            return;
        }
        let Some(ws) = self.ws().cloned() else {
            self.fail_error("Connect to a dashboard first (Connect screen).");
            return;
        };
        let inbox = self.inbox_tx.clone();
        let params = chat_export::export_params(&stored);
        tokio::spawn(async move {
            let result = ws
                .call(chat_export::EXPORT_METHOD, params)
                .await
                .map_err(|e| e.to_string())
                .and_then(|raw| chat_export::parse_export(&raw));
            let _ = inbox.send(Inbox::Op(ChatOp::ExportFetched { result }));
        });
    }

    /// Apply a `session.export` result: a file waits for the bridge's save
    /// dialog (next snapshot); a failure lands on the chat error line.
    pub(super) fn on_export_fetched(&mut self, result: Result<ExportFile, String>) {
        match result {
            Ok(file) => self.pending_export = Some(file),
            Err(message) => self.state.error = message,
        }
        self.mark_dirty();
    }
}
