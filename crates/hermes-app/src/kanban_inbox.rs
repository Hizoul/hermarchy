//! Kanban Inbox (card t_5bc81ab7) — pure, Qt-free, unit-tested.
//!
//! The Inbox is the leftmost board tab. It lists the open work of every
//! board (or of the boards the owner picked in its settings list): every
//! status except `done`, running work first. Clicking a card opens its
//! detail inline in the Inbox. The engine feeds these functions the board
//! list and the rows; QML only renders what the bridge publishes.

/// The one status the Inbox never shows.
pub const DONE: &str = "done";

/// Display order: what is running comes first, then what waits on a human,
/// then what is queued. Statuses not listed sort after these, in arrival order.
const INBOX_ORDER: [&str; 7] = [
    "running",
    "blocked",
    "review",
    "ready",
    "todo",
    "scheduled",
    "triage",
];

/// Whether a task in `status` belongs in the Inbox: everything but `done`.
pub fn status_in_inbox(status: &str) -> bool {
    status != DONE
}

/// Sort rank of a status in the Inbox (lower first). Case-insensitive: the
/// card view carries the display status (`"READY"`), not the wire one.
pub fn status_rank(status: &str) -> usize {
    INBOX_ORDER
        .iter()
        .position(|known| known.eq_ignore_ascii_case(status))
        .unwrap_or(INBOX_ORDER.len())
}

/// Indices (engine board order) of the boards the Inbox reads. `limit` is
/// the owner's settings list: `None` (the default) reads every board;
/// `Some(slugs)` reads only the listed boards. Slugs with no matching board
/// are ignored, so a board removed from the engine drops out on its own.
pub fn inbox_board_indices(board_slugs: &[String], limit: Option<&[String]>) -> Vec<usize> {
    board_slugs
        .iter()
        .enumerate()
        .filter(|(_, slug)| match limit {
            None => true,
            Some(chosen) => chosen.iter().any(|picked| picked == *slug),
        })
        .map(|(index, _)| index)
        .collect()
}

/// Normalise the settings list: when every current board is picked, the
/// limit is dropped (`None`), so new boards are read by default again.
pub fn normalised_limit(board_slugs: &[String], picked: Vec<String>) -> Option<Vec<String>> {
    let all_picked = board_slugs.iter().all(|slug| picked.contains(slug));
    if all_picked {
        None
    } else {
        Some(
            board_slugs
                .iter()
                .filter(|slug| picked.contains(slug))
                .cloned()
                .collect(),
        )
    }
}

/// Stable sort of Inbox rows by status rank; ties keep board order.
pub fn order_rows<T>(rows: &mut [T], status_of: impl Fn(&T) -> &str) {
    rows.sort_by_key(|row| status_rank(status_of(row)));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slugs(names: &[&str]) -> Vec<String> {
        names.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn done_is_the_only_status_left_out() {
        assert!(!status_in_inbox("done"));
        for status in [
            "triage",
            "todo",
            "scheduled",
            "ready",
            "running",
            "blocked",
            "review",
        ] {
            assert!(status_in_inbox(status), "{status} must be in the Inbox");
        }
    }

    #[test]
    fn default_reads_every_board_in_order() {
        let boards = slugs(&["ops", "desktop", "home"]);
        assert_eq!(inbox_board_indices(&boards, None), vec![0, 1, 2]);
        assert_eq!(inbox_board_indices(&[], None), Vec::<usize>::new());
    }

    #[test]
    fn limit_keeps_only_the_chosen_boards_in_board_order() {
        let boards = slugs(&["ops", "desktop", "home"]);
        let picked = slugs(&["home", "ops"]);
        assert_eq!(inbox_board_indices(&boards, Some(&picked)), vec![0, 2]);
    }

    #[test]
    fn empty_limit_reads_no_board_and_unknown_slugs_are_ignored() {
        let boards = slugs(&["ops", "desktop"]);
        assert!(inbox_board_indices(&boards, Some(&[])).is_empty());
        let gone = slugs(&["removed", "desktop"]);
        assert_eq!(inbox_board_indices(&boards, Some(&gone)), vec![1]);
    }

    #[test]
    fn picking_every_board_restores_the_default() {
        let boards = slugs(&["ops", "desktop"]);
        assert_eq!(normalised_limit(&boards, slugs(&["desktop", "ops"])), None);
        assert_eq!(
            normalised_limit(&boards, slugs(&["desktop"])),
            Some(slugs(&["desktop"]))
        );
        // Unknown slugs in the picked list never count as picked boards.
        assert_eq!(
            normalised_limit(&boards, slugs(&["ops", "gone"])),
            Some(slugs(&["ops"]))
        );
    }

    #[test]
    fn display_cased_status_sorts_like_the_wire_status() {
        // The card view carries "RUNNING"/"TODO"; the rank must not depend on case.
        assert_eq!(status_rank("RUNNING"), status_rank("running"));
        assert!(status_rank("RUNNING") < status_rank("TODO"));
        let mut rows = vec![("TODO", "a"), ("READY", "b"), ("RUNNING", "c")];
        order_rows(&mut rows, |row| row.0);
        let order: Vec<&str> = rows.iter().map(|row| row.1).collect();
        assert_eq!(order, vec!["c", "b", "a"]);
    }

    #[test]
    fn running_work_sorts_first_and_ties_keep_board_order() {
        let mut rows = vec![
            ("triage", "a"),
            ("running", "b"),
            ("todo", "c"),
            ("running", "d"),
            ("blocked", "e"),
            ("weird", "f"),
        ];
        order_rows(&mut rows, |row| row.0);
        let order: Vec<&str> = rows.iter().map(|row| row.1).collect();
        assert_eq!(order, vec!["b", "d", "e", "c", "a", "f"]);
    }
}
