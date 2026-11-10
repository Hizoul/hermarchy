//! Composer queue (card t_aaa23a8e): queued sends wait for the running turn to
//! end, then go out in FIFO order. Moved out of chat_engine.rs (card
//! t_b6967cef); behaviour unchanged.

use super::*;

impl EngineTask {
    /// Composer Queue key (card t_aaa23a8e). While a turn runs the text joins
    /// the bound session's FIFO; it is shown as a pending row until
    /// `pump_queue` sends it. Idle, slash and blank input take the Send path.
    pub(super) async fn op_queue(&mut self, text: String) {
        if !self.turn_open() || text.trim_start().starts_with('/') || text.trim().is_empty() {
            self.op_send(text, false).await;
            return;
        }
        let session = self.state.stored_id.clone();
        self.queue.push(&session, text);
        self.mark_dirty();
    }

    /// Send the oldest queued message of the bound session once its turn is
    /// over (and the gateway is usable). Runs after every inbox message, so
    /// the head goes out as soon as the turn-end event closes the turn.
    pub(super) async fn pump_queue(&mut self) {
        if self.turn_open() || !self.can_submit() {
            return;
        }
        let session = self.state.stored_id.clone();
        let Some(next) = self.queue.pop_front(&session) else {
            return;
        };
        let mut writes = Vec::new();
        let row_id = self.state.append_user_row(&mut writes, &next.text);
        self.run_writes(writes);
        self.mark_dirty();
        if self.fixture {
            self.spawn_fixture_turn(next.text.contains(FIXTURE_HOLD_MARKER));
            return;
        }
        self.deliver(next.text, row_id).await;
    }
}
