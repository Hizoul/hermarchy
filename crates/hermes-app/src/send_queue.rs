//! Client-side FIFO of composer sends typed while a turn is running (card
//! t_aaa23a8e; mobile `ChatSendStore` parity). Entries are keyed by the
//! stored session id they were typed into, so a queue never leaves its
//! session. Nothing here talks to the gateway: the engine dispatches the
//! head entry once that session's turn has ended.

use std::collections::{HashMap, VecDeque};

/// One queued send: `id` is stable for the entry's lifetime (the row id).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueuedSend {
    pub id: u64,
    pub text: String,
}

#[derive(Debug, Default)]
pub struct SendQueue {
    next_id: u64,
    by_session: HashMap<String, VecDeque<QueuedSend>>,
}

impl SendQueue {
    /// Append `text` to `session`'s queue; returns the new entry's id.
    pub fn push(&mut self, session: &str, text: String) -> u64 {
        self.next_id += 1;
        let id = self.next_id;
        self.by_session
            .entry(session.to_owned())
            .or_default()
            .push_back(QueuedSend { id, text });
        id
    }

    /// Remove and return the oldest entry of `session`'s queue.
    pub fn pop_front(&mut self, session: &str) -> Option<QueuedSend> {
        let queue = self.by_session.get_mut(session)?;
        let item = queue.pop_front();
        if queue.is_empty() {
            self.by_session.remove(session);
        }
        item
    }

    /// The pending entries of `session`, oldest first.
    pub fn pending<'a>(&'a self, session: &str) -> impl Iterator<Item = &'a QueuedSend> {
        self.by_session.get(session).into_iter().flatten()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fifo_per_session_and_ids_are_unique() {
        let mut q = SendQueue::default();
        let a1 = q.push("s1", "first".into());
        let a2 = q.push("s1", "second".into());
        let b1 = q.push("s2", "other".into());
        assert_ne!(a1, a2);
        assert_ne!(a2, b1);
        let texts: Vec<&str> = q.pending("s1").map(|e| e.text.as_str()).collect();
        assert_eq!(texts, ["first", "second"]);
        assert_eq!(q.pop_front("s1").unwrap().text, "first");
        assert_eq!(q.pop_front("s1").unwrap().text, "second");
        assert!(q.pop_front("s1").is_none());
        assert_eq!(q.pending("s1").count(), 0);
        assert_eq!(
            q.pending("s2").count(),
            1,
            "other session's queue is untouched"
        );
    }

    #[test]
    fn unknown_session_is_empty() {
        let mut q = SendQueue::default();
        assert_eq!(q.pending("nope").count(), 0);
        assert!(q.pop_front("nope").is_none());
        assert_eq!(q.pending("nope").count(), 0);
    }
}
