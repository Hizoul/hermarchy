//! Kanban tab visibility (card t_beb2a1fe) — pure, Qt-free, unit-tested.
//!
//! The owner hides unused boards from the board tab row. This is a setting
//! of its own: it does NOT change which boards the Inbox reads
//! ([`crate::kanban_inbox`]). The stored value is the list of HIDDEN slugs,
//! so a board the engine has never seen is shown by default. A slug with no
//! matching board drops out on its own (see [`normalised_hidden`]).
//!
//! Guard rail: at least one board always stays on the row. The engine feeds
//! these functions the board slugs in engine order; QML only renders what the
//! bridge publishes.

/// Indices (engine board order) of the boards whose tab is shown: every
/// board whose slug is not in `hidden`.
pub fn visible_indices(board_slugs: &[String], hidden: &[String]) -> Vec<usize> {
    board_slugs
        .iter()
        .enumerate()
        .filter(|(_, slug)| !hidden.contains(slug))
        .map(|(index, _)| index)
        .collect()
}

/// The hidden list as it is stored: the known hidden slugs in board order,
/// without duplicates. Unknown slugs are dropped. If the list would hide
/// every board, the first board stays visible.
pub fn normalised_hidden(board_slugs: &[String], hidden: &[String]) -> Vec<String> {
    let mut out: Vec<String> = board_slugs
        .iter()
        .filter(|slug| hidden.contains(slug))
        .cloned()
        .collect();
    if !board_slugs.is_empty() && out.len() == board_slugs.len() {
        out.remove(0);
    }
    out
}

/// Whether `slug` may be hidden now: it is a known board and at least one
/// other board stays visible. The chooser locks the last visible board.
pub fn can_hide(board_slugs: &[String], hidden: &[String], slug: &str) -> bool {
    board_slugs.iter().any(|s| s == slug)
        && visible_indices(board_slugs, hidden)
            .iter()
            .any(|&index| board_slugs[index] != slug)
}

/// The hidden list after showing (`shown = true`) or hiding `slug`.
/// `None` when the change is refused: the slug is unknown, or the change
/// would hide every board.
pub fn set_shown(
    board_slugs: &[String],
    hidden: &[String],
    slug: &str,
    shown: bool,
) -> Option<Vec<String>> {
    if !board_slugs.iter().any(|s| s == slug) {
        return None;
    }
    let next: Vec<String> = board_slugs
        .iter()
        .filter(|s| {
            if s.as_str() == slug {
                !shown
            } else {
                hidden.contains(s)
            }
        })
        .cloned()
        .collect();
    if next.len() == board_slugs.len() {
        return None;
    }
    Some(next)
}

/// The board to select when the current one is off the row: the first
/// visible board, or `None` when the current one is already visible (or no
/// board is visible at all).
pub fn fallback_slug<'a>(
    board_slugs: &'a [String],
    hidden: &[String],
    selected: &str,
) -> Option<&'a str> {
    let visible = visible_indices(board_slugs, hidden);
    if visible.iter().any(|&index| board_slugs[index] == selected) {
        return None;
    }
    visible.first().map(|&index| board_slugs[index].as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slugs(names: &[&str]) -> Vec<String> {
        names.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn nothing_hidden_shows_every_board_in_order() {
        let boards = slugs(&["ops", "desktop", "home"]);
        assert_eq!(visible_indices(&boards, &[]), vec![0, 1, 2]);
    }

    #[test]
    fn hidden_boards_drop_out_and_keep_board_order() {
        let boards = slugs(&["ops", "desktop", "home"]);
        assert_eq!(visible_indices(&boards, &slugs(&["desktop"])), vec![0, 2]);
    }

    #[test]
    fn unknown_hidden_slugs_hide_nothing() {
        let boards = slugs(&["ops", "desktop"]);
        assert_eq!(visible_indices(&boards, &slugs(&["gone"])), vec![0, 1]);
    }

    #[test]
    fn normalised_hidden_drops_removed_boards_and_duplicates() {
        let boards = slugs(&["ops", "desktop", "home"]);
        let stored = slugs(&["home", "gone", "home", "ops"]);
        assert_eq!(
            normalised_hidden(&boards, &stored),
            slugs(&["ops", "home"]),
            "known slugs only, board order, no duplicates"
        );
    }

    #[test]
    fn normalised_hidden_keeps_the_first_board_when_all_are_hidden() {
        let boards = slugs(&["ops", "desktop"]);
        assert_eq!(
            normalised_hidden(&boards, &slugs(&["desktop", "ops"])),
            slugs(&["desktop"]),
            "the first board stays visible"
        );
        assert!(normalised_hidden(&[], &slugs(&["ops"])).is_empty());
    }

    #[test]
    fn at_least_one_board_stays_visible() {
        let boards = slugs(&["ops", "desktop"]);
        assert!(can_hide(&boards, &[], "ops"));
        assert!(
            !can_hide(&boards, &slugs(&["ops"]), "desktop"),
            "desktop is the last visible board"
        );
        assert!(!can_hide(&boards, &[], "unknown"));
        assert_eq!(
            set_shown(&boards, &[], "desktop", false),
            Some(slugs(&["desktop"]))
        );
        assert_eq!(
            set_shown(&boards, &slugs(&["ops"]), "desktop", false),
            None,
            "hiding the last visible board is refused"
        );
    }

    #[test]
    fn set_shown_round_trips_and_refuses_unknown_slugs() {
        let boards = slugs(&["ops", "desktop", "home"]);
        let hidden = set_shown(&boards, &[], "desktop", false).expect("hide desktop");
        assert_eq!(hidden, slugs(&["desktop"]));
        assert_eq!(
            set_shown(&boards, &hidden, "desktop", true),
            Some(vec![]),
            "showing again empties the list"
        );
        assert_eq!(set_shown(&boards, &[], "gone", false), None);
        assert_eq!(set_shown(&boards, &[], "gone", true), None);
    }

    #[test]
    fn fallback_moves_off_a_hidden_selection_to_the_first_visible_tab() {
        let boards = slugs(&["ops", "desktop", "home"]);
        let hidden = slugs(&["ops"]);
        assert_eq!(fallback_slug(&boards, &hidden, "ops"), Some("desktop"));
        assert_eq!(
            fallback_slug(&boards, &hidden, "home"),
            None,
            "still visible"
        );
        assert_eq!(
            fallback_slug(&boards, &[], ""),
            Some("ops"),
            "no selection: the first visible board"
        );
    }
}
