//! Q6 session switcher model (pure, Qt-free, unit-tested).
//!
//! The chat bridge owns the session registry; QML pushes it to the shell as
//! a JSON array (`[{"id","title","updated"}]`, most recent first, the same
//! order as the registry). The shell owns the switcher's query, selection and
//! filtering; this module holds the pure parts: parsing, labels, fuzzy
//! filtering (reusing the registry's `fuzzy_match`) and relative times.

use serde::Deserialize;

/// Label for a session without a title (same wording as the Sessions menu).
pub const UNTITLED: &str = "Untitled session";

/// One switcher row: the session id, its title and its last update (epoch ms).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionItem {
    pub id: String,
    pub title: String,
    pub updated: i64,
}

impl SessionItem {
    /// The text the switcher shows and filters on.
    pub fn label(&self) -> &str {
        if self.title.trim().is_empty() {
            UNTITLED
        } else {
            self.title.trim()
        }
    }
}

#[derive(Deserialize)]
struct WireItem {
    id: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    updated: i64,
}

/// Parse the QML-pushed JSON array. Malformed input yields an empty list
/// (the switcher then shows "No matching sessions") instead of failing.
pub fn parse_items(json: &str) -> Vec<SessionItem> {
    let wire: Vec<WireItem> = serde_json::from_str(json).unwrap_or_default();
    wire.into_iter()
        .filter(|w| !w.id.is_empty())
        .map(|w| SessionItem {
            id: w.id,
            title: w.title,
            updated: w.updated,
        })
        .collect()
}

/// Indexes of the items matching `query`, best match first. An empty query
/// keeps the registry order.
pub fn filter(items: &[SessionItem], query: &str) -> Vec<usize> {
    if query.is_empty() {
        return (0..items.len()).collect();
    }
    let mut scored: Vec<(i32, usize)> = items
        .iter()
        .enumerate()
        .filter_map(|(i, item)| crate::shortcuts::fuzzy_match(item.label(), query).map(|s| (s, i)))
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    scored.into_iter().map(|(_, i)| i).collect()
}

/// Human relative time of `updated` as seen at `now` (both epoch ms).
pub fn relative_time(now: i64, updated: i64) -> String {
    const MIN: i64 = 60_000;
    const HOUR: i64 = 60 * MIN;
    const DAY: i64 = 24 * HOUR;
    let age = (now - updated).max(0);
    if age < MIN {
        "just now".to_owned()
    } else if age < HOUR {
        format!("{} min ago", age / MIN)
    } else if age < DAY {
        format!("{} h ago", age / HOUR)
    } else if age < 30 * DAY {
        format!("{} d ago", age / DAY)
    } else {
        format!("{} mo ago", age / (30 * DAY))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: &str, title: &str, updated: i64) -> SessionItem {
        SessionItem {
            id: id.into(),
            title: title.into(),
            updated,
        }
    }

    #[test]
    fn parses_pushed_json_and_drops_bad_rows() {
        let items = parse_items(
            r#"[{"id":"a","title":"Alpha","updated":5},{"id":"","title":"x"},{"id":"b"}]"#,
        );
        assert_eq!(items, vec![item("a", "Alpha", 5), item("b", "", 0)]);
        assert!(parse_items("not json").is_empty());
    }

    #[test]
    fn blank_title_shows_the_untitled_label() {
        assert_eq!(item("a", "  ", 0).label(), UNTITLED);
        assert_eq!(item("a", " Deploy ", 0).label(), "Deploy");
    }

    #[test]
    fn filter_is_fuzzy_and_ranked() {
        let items = vec![
            item("1", "Kanban board review", 0),
            item("2", "Deploy the Chat screen", 0),
            item("3", "Untitled session", 0),
        ];
        assert_eq!(filter(&items, ""), vec![0, 1, 2]);
        // subsequence "dch" hits only the chat title
        assert_eq!(filter(&items, "dch"), vec![1]);
        assert_eq!(filter(&items, "zzz"), Vec::<usize>::new());
        // the untitled row is filterable by its label
        assert_eq!(filter(&items, "untit"), vec![2]);
    }

    #[test]
    fn relative_time_buckets() {
        let now = 10_000_000_000;
        assert_eq!(relative_time(now, now - 5_000), "just now");
        assert_eq!(relative_time(now, now - 180_000), "3 min ago");
        assert_eq!(relative_time(now, now - 7_200_000), "2 h ago");
        assert_eq!(relative_time(now, now - 3 * 86_400_000), "3 d ago");
        assert_eq!(relative_time(now, now - 70 * 86_400_000), "2 mo ago");
        // a future timestamp (clock skew) reads as just now
        assert_eq!(relative_time(now, now + 1_000), "just now");
    }
}
