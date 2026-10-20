//! Kanban keyboard selection model (card Q3) — pure, Qt-free, unit-tested.
//!
//! The board renders its visible cards as ONE flat list with per-column
//! start offsets (kanban_bridge). This module owns the cursor over that
//! layout: a (column, row) pair. `row` indexes the column's VISIBLE cards.
//!
//! Every column is a stop, including collapsed and empty ones, so `c` can
//! expand a column the cursor sits on. A stop on a column without a card
//! has no flat index (-1): the page draws the column ring instead of a card
//! ring. Horizontal moves keep the row as close as the target column allows;
//! vertical moves stop at the column's ends (no wrap). QML only forwards
//! commands and draws the focus ring from the indices the bridge publishes.

/// One board column as seen by the navigator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NavCol {
    /// Visible (rendered) cards of this column; 0 for a collapsed column.
    pub visible: usize,
    /// Index of this column's first visible card in the flat list.
    pub start: usize,
    pub collapsed: bool,
}

/// The cursor: column index + row inside that column's visible cards.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sel {
    pub col: usize,
    pub row: usize,
}

/// The first card on the board (column order, row 0); the first column
/// when no column shows a card.
fn default_sel(cols: &[NavCol]) -> Option<Sel> {
    cols.iter()
        .position(|c| !c.collapsed && c.visible > 0)
        .map(|col| Sel { col, row: 0 })
        .or_else(|| (!cols.is_empty()).then_some(Sel { col: 0, row: 0 }))
}

/// Row for `col` that keeps as close to `row` as the column allows.
fn row_in(col: &NavCol, row: usize) -> usize {
    if col.collapsed || col.visible == 0 {
        0
    } else {
        row.min(col.visible - 1)
    }
}

/// Bring a stale or absent cursor back onto the board: keeps the column
/// when it still exists (row clamped), else falls to the default stop.
pub fn clamp(cols: &[NavCol], sel: Option<Sel>) -> Option<Sel> {
    match sel.and_then(|s| cols.get(s.col).map(|c| (s, c))) {
        Some((sel, col)) => Some(Sel {
            col: sel.col,
            row: row_in(col, sel.row),
        }),
        None => default_sel(cols),
    }
}

/// Move the cursor by `dx` columns (-1/0/1) and `dy` rows (-1/0/1). With no
/// cursor, the default stop is chosen first.
pub fn move_by(cols: &[NavCol], sel: Option<Sel>, dx: i32, dy: i32) -> Option<Sel> {
    let current = clamp(cols, sel)?;
    if dy != 0 {
        let col = cols[current.col];
        if col.collapsed || col.visible == 0 {
            return Some(current);
        }
        let row = current.row as i64 + i64::from(dy.signum());
        if row < 0 || row >= col.visible as i64 {
            return Some(current);
        }
        return Some(Sel {
            col: current.col,
            row: row as usize,
        });
    }
    if dx == 0 {
        return Some(current);
    }
    let target = current.col as i64 + i64::from(dx.signum());
    if target < 0 || target as usize >= cols.len() {
        return Some(current);
    }
    let target = target as usize;
    Some(Sel {
        col: target,
        row: row_in(&cols[target], current.row),
    })
}

/// First (`last == false`) or last visible card of the cursor's column;
/// unchanged on a column without cards.
pub fn edge(cols: &[NavCol], sel: Option<Sel>, last: bool) -> Option<Sel> {
    let current = clamp(cols, sel)?;
    let col = cols[current.col];
    if col.collapsed || col.visible == 0 {
        return Some(current);
    }
    let row = if last { col.visible - 1 } else { 0 };
    Some(Sel {
        col: current.col,
        row,
    })
}

/// The selection for a flat card index (a mouse pick), if it is a visible
/// card on the board.
pub fn from_flat(cols: &[NavCol], flat: i32) -> Option<Sel> {
    let flat = usize::try_from(flat).ok()?;
    cols.iter().enumerate().find_map(|(col, c)| {
        (!c.collapsed && flat >= c.start && flat < c.start + c.visible).then_some(Sel {
            col,
            row: flat - c.start,
        })
    })
}

/// The flat index of the cursor's card (`start + row`), or -1 when the
/// cursor sits on a column without a visible card.
pub fn flat_index(cols: &[NavCol], sel: Option<Sel>) -> i32 {
    match sel.and_then(|s| cols.get(s.col).map(|c| (s, c))) {
        Some((sel, col)) if !col.collapsed && col.visible > 0 => (col.start + sel.row) as i32,
        _ => -1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn col(visible: usize, start: usize, collapsed: bool) -> NavCol {
        NavCol {
            visible,
            start,
            collapsed,
        }
    }

    // Column 0: 3 cards. Column 1: collapsed. Column 2: 2 cards.
    fn board() -> Vec<NavCol> {
        vec![col(3, 0, false), col(0, 3, true), col(2, 3, false)]
    }

    #[test]
    fn no_cursor_picks_the_first_card() {
        assert_eq!(move_by(&board(), None, 0, 1), Some(Sel { col: 0, row: 1 }));
        assert_eq!(clamp(&board(), None), Some(Sel { col: 0, row: 0 }));
    }

    #[test]
    fn empty_board_without_columns_has_no_cursor() {
        assert_eq!(clamp(&[], None), None);
        assert_eq!(move_by(&[], None, 1, 0), None);
    }

    #[test]
    fn vertical_moves_stop_at_the_ends() {
        let cols = board();
        let top = Some(Sel { col: 0, row: 0 });
        assert_eq!(move_by(&cols, top, 0, -1), top);
        let down = move_by(&cols, top, 0, 1);
        assert_eq!(down, Some(Sel { col: 0, row: 1 }));
        assert_eq!(move_by(&cols, down, 0, 5), Some(Sel { col: 0, row: 2 }));
    }

    #[test]
    fn horizontal_moves_visit_collapsed_columns_and_keep_the_row() {
        let cols = board();
        let sel = Some(Sel { col: 0, row: 2 });
        let rail = move_by(&cols, sel, 1, 0);
        assert_eq!(rail, Some(Sel { col: 1, row: 0 }));
        assert_eq!(flat_index(&cols, rail), -1);
        assert_eq!(move_by(&cols, rail, 1, 0), Some(Sel { col: 2, row: 0 }));
        assert_eq!(
            move_by(&cols, Some(Sel { col: 2, row: 1 }), -1, 0),
            Some(Sel { col: 1, row: 0 })
        );
        assert_eq!(
            move_by(&cols, Some(Sel { col: 1, row: 0 }), -1, 0),
            Some(Sel { col: 0, row: 0 })
        );
    }

    #[test]
    fn horizontal_at_the_edge_stays_put() {
        let cols = board();
        let last = Some(Sel { col: 2, row: 0 });
        assert_eq!(move_by(&cols, last, 1, 0), last);
    }

    #[test]
    fn vertical_moves_are_inert_on_a_collapsed_column() {
        let cols = board();
        let rail = Some(Sel { col: 1, row: 0 });
        assert_eq!(move_by(&cols, rail, 0, 1), rail);
        assert_eq!(edge(&cols, rail, true), rail);
    }

    #[test]
    fn home_and_end_are_the_column_edges() {
        let cols = board();
        let mid = Some(Sel { col: 0, row: 1 });
        assert_eq!(edge(&cols, mid, false), Some(Sel { col: 0, row: 0 }));
        assert_eq!(edge(&cols, mid, true), Some(Sel { col: 0, row: 2 }));
    }

    #[test]
    fn clamp_shrinks_the_row_after_a_reload() {
        let cols = vec![col(1, 0, false)];
        assert_eq!(
            clamp(&cols, Some(Sel { col: 0, row: 4 })),
            Some(Sel { col: 0, row: 0 })
        );
    }

    #[test]
    fn clamp_falls_back_when_the_column_is_gone() {
        assert_eq!(
            clamp(&board(), Some(Sel { col: 9, row: 0 })),
            Some(Sel { col: 0, row: 0 })
        );
    }

    #[test]
    fn mouse_pick_maps_a_flat_index_to_its_cell() {
        let cols = board();
        assert_eq!(from_flat(&cols, 4), Some(Sel { col: 2, row: 1 }));
        assert_eq!(from_flat(&cols, 3), Some(Sel { col: 2, row: 0 }));
        assert_eq!(from_flat(&cols, 9), None);
        assert_eq!(from_flat(&cols, -1), None);
    }

    #[test]
    fn flat_index_follows_the_column_start() {
        let cols = board();
        assert_eq!(flat_index(&cols, Some(Sel { col: 2, row: 1 })), 4);
        assert_eq!(flat_index(&cols, None), -1);
    }
}
