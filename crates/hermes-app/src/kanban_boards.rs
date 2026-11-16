//! Kanban board tabs and the board filter (card t_83fc458a) — pure, Qt-free,
//! unit-tested.
//!
//! The tab row shows every board while there are fewer than
//! [`OVERFLOW_AT`] boards. From that count on it shows the first
//! [`TAB_LIMIT`] boards and a "…" tab that opens the filtered list. Alt+1..4
//! select the visible tabs (kanban scope only); Alt+F opens the filter.
//! QML only renders what the bridge publishes from these functions.

/// Board tabs shown before the "…" overflow tab takes over.
pub const TAB_LIMIT: usize = 4;

/// From this many boards on, the row shows [`TAB_LIMIT`] tabs plus "…".
pub const OVERFLOW_AT: usize = 5;

/// How many board tabs the row shows for `total` boards.
pub fn visible_tabs(total: usize) -> usize {
    if total < OVERFLOW_AT {
        total
    } else {
        TAB_LIMIT
    }
}

/// Whether the "…" tab is shown for `total` visible boards. It is the
/// board chooser entry (t_beb2a1fe), so it is there whenever a board is: the
/// owner can reach the hidden boards and the chooser at any board count.
pub fn has_chooser(total: usize) -> bool {
    total > 0
}

/// Board index an Alt+`n` key selects (`n` is 1-based, 1..=4). `None` when
/// that tab is not shown: the key is unbound or there are fewer boards.
pub fn tab_index_for_key(total: usize, n: i32) -> Option<usize> {
    let slot = usize::try_from(n).ok()?;
    if slot == 0 || slot > visible_tabs(total) {
        return None;
    }
    Some(slot - 1)
}

/// Board indices the filter lists for `query`, in board order. Matching is
/// a case-insensitive substring test on the board label; a blank query lists
/// every board.
pub fn filter_indices(labels: &[String], query: &str) -> Vec<usize> {
    let needle = query.trim().to_lowercase();
    labels
        .iter()
        .enumerate()
        .filter(|(_, label)| needle.is_empty() || label.to_lowercase().contains(&needle))
        .map(|(index, _)| index)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels(names: &[&str]) -> Vec<String> {
        names.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn below_five_boards_every_board_is_a_tab_and_no_overflow() {
        for total in 0..OVERFLOW_AT {
            assert_eq!(visible_tabs(total), total, "{total} boards");
            assert!(!has_overflow(total), "{total} boards");
        }
    }

    #[test]
    fn five_or_more_boards_show_four_tabs() {
        for total in [5, 6, 9, 40] {
            assert_eq!(visible_tabs(total), TAB_LIMIT, "{total} boards");
        }
    }

    #[test]
    fn the_chooser_tab_is_there_at_every_board_count() {
        assert!(!has_chooser(0), "no boards: no row to choose from");
        for total in [1, 2, 4, 5, 40] {
            assert!(has_chooser(total), "{total} boards");
        }
    }

    #[test]
    fn alt_digits_pick_the_visible_tabs_only() {
        // Fewer than five: Alt+1..N, and Alt+(N+1) is unbound.
        assert_eq!(tab_index_for_key(3, 1), Some(0));
        assert_eq!(tab_index_for_key(3, 3), Some(2));
        assert_eq!(tab_index_for_key(3, 4), None);
        // Five or more: Alt+1..4 map to the first four boards.
        assert_eq!(tab_index_for_key(6, 1), Some(0));
        assert_eq!(tab_index_for_key(6, 4), Some(3));
        // Keys outside 1..=4 never select a tab.
        assert_eq!(tab_index_for_key(6, 0), None);
        assert_eq!(tab_index_for_key(6, 5), None);
        assert_eq!(tab_index_for_key(6, -1), None);
        // No boards: nothing to pick.
        assert_eq!(tab_index_for_key(0, 1), None);
    }

    #[test]
    fn blank_filter_lists_every_board_in_order() {
        let names = labels(&["Desktop", "Ops", "Home"]);
        assert_eq!(filter_indices(&names, ""), vec![0, 1, 2]);
        assert_eq!(filter_indices(&names, "   "), vec![0, 1, 2]);
    }

    #[test]
    fn filter_narrows_by_case_insensitive_substring() {
        let names = labels(&["Desktop", "Ops", "Home", "hobby-ops"]);
        assert_eq!(filter_indices(&names, "o"), vec![0, 1, 2, 3]);
        assert_eq!(filter_indices(&names, "OPS"), vec![1, 3]);
        assert_eq!(filter_indices(&names, " hom "), vec![2]);
        assert!(filter_indices(&names, "zzz").is_empty());
    }

    #[test]
    fn top_match_is_the_first_listed_board() {
        let names = labels(&["Ops", "hobby-ops"]);
        assert_eq!(filter_indices(&names, "ops").first(), Some(&0));
    }
}
