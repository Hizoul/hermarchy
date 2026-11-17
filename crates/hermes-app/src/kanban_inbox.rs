//! Kanban Inbox (card t_5bc81ab7) — pure, Qt-free, unit-tested.
//!
//! The Inbox is the leftmost board tab. It lists the open work of every
//! board (or of the boards the owner picked in its settings list): every
//! status except `done`, grouped into status sections (t_e7def01a). Clicking
//! a card opens its detail inline in the Inbox. The engine feeds these
//! functions the board list and the rows; QML only renders what the bridge
//! publishes.

/// The one status the Inbox never shows.
pub const DONE: &str = "done";

/// Section keys (wire statuses) and titles, in display order. A section
/// shows a header only when it has cards. Statuses outside this list fall
/// into their own "Other" section, after these, in first-seen order.
pub const SECTIONS: [(&str, &str); 7] = [
    ("running", "In Progress"),
    ("ready", "Ready"),
    ("todo", "Todo"),
    ("triage", "Triage"),
    ("blocked", "Blocked"),
    ("review", "Review"),
    ("scheduled", "Scheduled"),
];

/// One Inbox section: its key (lowercase wire status) and its header title.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Section {
    pub key: String,
    pub title: String,
}

/// Whether a task in `status` belongs in the Inbox: everything but `done`.
pub fn status_in_inbox(status: &str) -> bool {
    status != DONE
}

/// The section a status belongs to. Case-insensitive: the card view carries
/// the display status (`"READY"`), not the wire one. An unknown status gets
/// its own section, titled with the status name.
pub fn section_for(status: &str) -> Section {
    let lower = status.to_ascii_lowercase();
    match SECTIONS.iter().find(|(key, _)| *key == lower) {
        Some((key, title)) => Section {
            key: (*key).to_owned(),
            title: (*title).to_owned(),
        },
        None => Section {
            title: lower.clone(),
            key: lower,
        },
    }
}

/// Display rank of a section key: its position in [`SECTIONS`], or past the
/// end for an unknown status.
fn section_rank(key: &str) -> usize {
    SECTIONS
        .iter()
        .position(|(known, _)| *known == key)
        .unwrap_or(SECTIONS.len())
}

/// Group rows into their sections, in display order. Within a section the
/// rows keep their input (board) order; empty sections do not appear. The
/// unknown ("Other") sections follow the known ones in first-seen order.
pub fn group_rows<T>(rows: Vec<T>, status_of: impl Fn(&T) -> &str) -> Vec<(Section, Vec<T>)> {
    let mut groups: Vec<(Section, Vec<T>)> = Vec::new();
    for row in rows {
        let section = section_for(status_of(&row));
        match groups
            .iter_mut()
            .find(|(known, _)| known.key == section.key)
        {
            Some((_, items)) => items.push(row),
            None => groups.push((section, vec![row])),
        }
    }
    // Stable sort: unknown sections keep their first-seen order.
    groups.sort_by_key(|(section, _)| section_rank(&section.key));
    groups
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

/// Relative age of a unix-seconds timestamp: "just now", "5 min ago",
/// "3 h ago", "2 d ago". A timestamp in the future reads as "just now".
pub fn age_text(now: i64, then: i64) -> String {
    const MIN: i64 = 60;
    const HOUR: i64 = 60 * MIN;
    const DAY: i64 = 24 * HOUR;
    let age = (now - then).max(0);
    if age < MIN {
        "just now".to_owned()
    } else if age < HOUR {
        format!("{} min ago", age / MIN)
    } else if age < DAY {
        format!("{} h ago", age / HOUR)
    } else {
        format!("{} d ago", age / DAY)
    }
}

/// The age line of a card: "created 2 d ago · started 3 h ago". A missing
/// timestamp is left out; both missing gives "".
pub fn times_text(now: i64, created: Option<i64>, started: Option<i64>) -> String {
    let mut parts = Vec::new();
    if let Some(created) = created {
        parts.push(format!("created {}", age_text(now, created)));
    }
    if let Some(started) = started {
        parts.push(format!("started {}", age_text(now, started)));
    }
    parts.join(" · ")
}

/// The link counts of a card: "1 parent · 2 children". Zero counts are left
/// out; both zero gives "".
pub fn links_text(parents: i64, children: i64) -> String {
    let mut parts = Vec::new();
    if parents > 0 {
        parts.push(format!(
            "{parents} {}",
            if parents == 1 { "parent" } else { "parents" }
        ));
    }
    if children > 0 {
        parts.push(format!(
            "{children} {}",
            if children == 1 { "child" } else { "children" }
        ));
    }
    parts.join(" · ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slugs(names: &[&str]) -> Vec<String> {
        names.iter().map(|s| s.to_string()).collect()
    }

    /// (status, label) rows in; (section title, labels) per group out.
    fn groups(rows: &[(&'static str, &'static str)]) -> Vec<(String, Vec<&'static str>)> {
        group_rows(rows.to_vec(), |row| row.0)
            .into_iter()
            .map(|(section, items)| {
                (
                    section.title,
                    items.into_iter().map(|item| item.1).collect(),
                )
            })
            .collect()
    }

    fn titles(rows: &[(&'static str, &'static str)]) -> Vec<String> {
        groups(rows).into_iter().map(|(title, _)| title).collect()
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
    fn every_known_status_maps_to_its_section_title() {
        assert_eq!(section_for("running").title, "In Progress");
        assert_eq!(section_for("ready").title, "Ready");
        assert_eq!(section_for("todo").title, "Todo");
        assert_eq!(section_for("triage").title, "Triage");
        assert_eq!(section_for("blocked").title, "Blocked");
        assert_eq!(section_for("review").title, "Review");
        assert_eq!(section_for("scheduled").title, "Scheduled");
        assert_eq!(section_for("running").key, "running");
    }

    #[test]
    fn section_match_ignores_case() {
        // The card view carries the display status ("READY"), not the wire one.
        assert_eq!(section_for("READY"), section_for("ready"));
        assert_eq!(section_for("Blocked").title, "Blocked");
    }

    #[test]
    fn unknown_status_gets_an_other_section_named_after_it() {
        let other = section_for("Archived-ish");
        assert_eq!(other.key, "archived-ish");
        assert_eq!(other.title, "archived-ish");
    }

    #[test]
    fn sections_come_out_in_the_fixed_order() {
        let rows = [
            ("scheduled", "a"),
            ("review", "b"),
            ("blocked", "c"),
            ("triage", "d"),
            ("todo", "e"),
            ("ready", "a"),
            ("running", "b"),
        ];
        assert_eq!(
            titles(&rows),
            vec![
                "In Progress",
                "Ready",
                "Todo",
                "Triage",
                "Blocked",
                "Review",
                "Scheduled"
            ]
        );
    }

    #[test]
    fn empty_sections_are_dropped() {
        let rows = [("blocked", "a"), ("ready", "b")];
        assert_eq!(titles(&rows), vec!["Ready", "Blocked"]);
        assert!(titles(&[]).is_empty());
    }

    #[test]
    fn rows_keep_board_order_inside_a_section() {
        let rows = [
            ("todo", "a"),
            ("ready", "b"),
            ("todo", "c"),
            ("todo", "d"),
            ("ready", "e"),
        ];
        assert_eq!(
            groups(&rows),
            vec![
                ("Ready".to_owned(), vec!["b", "e"]),
                ("Todo".to_owned(), vec!["a", "c", "d"]),
            ]
        );
    }

    #[test]
    fn unknown_statuses_follow_the_known_ones_in_first_seen_order() {
        let rows = [
            ("zombie", "a"),
            ("ready", "b"),
            ("weird", "c"),
            ("zombie", "d"),
        ];
        assert_eq!(
            groups(&rows),
            vec![
                ("Ready".to_owned(), vec!["b"]),
                ("zombie".to_owned(), vec!["a", "d"]),
                ("weird".to_owned(), vec!["c"]),
            ]
        );
    }

    #[test]
    fn grouping_keeps_every_row() {
        let rows = [
            ("triage", "a"),
            ("running", "b"),
            ("todo", "c"),
            ("running", "d"),
            ("blocked", "e"),
            ("weird", "f"),
        ];
        let total: usize = groups(&rows).iter().map(|(_, items)| items.len()).sum();
        assert_eq!(total, rows.len());
    }

    #[test]
    fn display_cased_status_groups_with_the_wire_status() {
        assert_eq!(
            groups(&[("TODO", "a"), ("ready", "b"), ("READY", "c")]),
            vec![
                ("Ready".to_owned(), vec!["b", "c"]),
                ("Todo".to_owned(), vec!["a"]),
            ]
        );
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
    fn age_is_relative_in_the_coarsest_unit() {
        let now = 1_000_000;
        assert_eq!(age_text(now, now - 5), "just now");
        assert_eq!(age_text(now, now + 60), "just now", "future reads as now");
        assert_eq!(age_text(now, now - 5 * 60), "5 min ago");
        assert_eq!(age_text(now, now - 3 * 3600), "3 h ago");
        assert_eq!(age_text(now, now - 2 * 86_400), "2 d ago");
    }

    #[test]
    fn times_line_leaves_out_missing_stamps() {
        let now = 1_000_000;
        assert_eq!(
            times_text(now, Some(now - 2 * 86_400), Some(now - 3 * 3600)),
            "created 2 d ago · started 3 h ago"
        );
        assert_eq!(times_text(now, Some(now - 60), None), "created 1 min ago");
        assert_eq!(times_text(now, None, None), "");
    }

    #[test]
    fn links_line_counts_parents_and_children() {
        assert_eq!(links_text(1, 2), "1 parent · 2 children");
        assert_eq!(links_text(0, 1), "1 child");
        assert_eq!(links_text(3, 0), "3 parents");
        assert_eq!(links_text(0, 0), "");
    }
}
