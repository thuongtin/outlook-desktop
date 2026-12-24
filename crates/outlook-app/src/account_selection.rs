//! Multi-selection over account ids. `order` is always the visible rows as they
//! are drawn, so a range follows what the person sees, not the storage order.

use std::collections::BTreeSet;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Selection {
    ids: BTreeSet<i64>,
    anchor: Option<i64>,
    /// The row keyboard actions apply to.
    cursor: Option<i64>,
}

impl Selection {
    pub fn contains(&self, id: i64) -> bool {
        self.ids.contains(&id)
    }

    pub fn len(&self) -> usize {
        self.ids.len()
    }

    pub fn cursor(&self) -> Option<i64> {
        self.cursor
    }

    /// Selected ids in the order they are drawn.
    pub fn in_order(&self, order: &[i64]) -> Vec<i64> {
        order
            .iter()
            .copied()
            .filter(|id| self.ids.contains(id))
            .collect()
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// Plain click.
    pub fn only(&mut self, id: i64) {
        self.ids = BTreeSet::from([id]);
        self.anchor = Some(id);
        self.cursor = Some(id);
    }

    /// Cmd/Ctrl click.
    pub fn toggle(&mut self, id: i64) {
        if !self.ids.remove(&id) {
            self.ids.insert(id);
        }
        self.anchor = Some(id);
        self.cursor = Some(id);
    }

    /// Shift click: the range from the anchor, replacing the selection unless
    /// `additive`.
    pub fn extend(&mut self, id: i64, additive: bool, order: &[i64]) {
        let position = |wanted: i64| order.iter().position(|x| *x == wanted);
        let Some(to) = position(id) else {
            return;
        };
        let Some(from) = self.anchor.and_then(position) else {
            self.only(id);
            return;
        };
        if !additive {
            self.ids.clear();
        }
        self.ids.extend(&order[from.min(to)..=from.max(to)]);
        self.cursor = Some(id);
    }

    pub fn select_all(&mut self, order: &[i64]) {
        self.ids = order.iter().copied().collect();
        self.anchor = order.first().copied();
        if self.cursor.is_none_or(|c| !self.ids.contains(&c)) {
            self.cursor = self.anchor;
        }
    }

    /// Arrow keys. Returns the row the cursor landed on.
    pub fn step(&mut self, delta: isize, extend: bool, order: &[i64]) -> Option<i64> {
        let last = order.len().checked_sub(1)?;
        let next = match self.cursor.and_then(|c| order.iter().position(|x| *x == c)) {
            Some(at) => at.saturating_add_signed(delta).min(last),
            None => 0,
        };
        let id = order[next];
        if extend {
            self.extend(id, false, order);
        } else {
            self.only(id);
        }
        Some(id)
    }

    /// Drops rows that are gone or filtered out, so a bulk action never reaches
    /// an account the person cannot see.
    pub fn retain(&mut self, order: &[i64]) {
        let visible: BTreeSet<i64> = order.iter().copied().collect();
        self.ids.retain(|id| visible.contains(id));
        self.anchor = self.anchor.filter(|id| visible.contains(id));
        self.cursor = self.cursor.filter(|id| visible.contains(id));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    const ORDER: [i64; 5] = [50, 10, 40, 20, 30];

    #[::core::prelude::v1::test]
    fn shift_selects_the_range_as_drawn() {
        let mut s = Selection::default();
        s.only(10);
        s.extend(20, false, &ORDER);
        assert_eq!(s.in_order(&ORDER), [10, 40, 20]);
        // The anchor stays, so shrinking the range drops rows.
        s.extend(50, false, &ORDER);
        assert_eq!(s.in_order(&ORDER), [50, 10]);
    }

    #[::core::prelude::v1::test]
    fn filtering_drops_hidden_rows_from_the_selection() {
        let mut s = Selection::default();
        s.select_all(&ORDER);
        s.retain(&[40, 20]);
        assert_eq!(s.in_order(&ORDER), [40, 20]);
        assert_eq!(s.cursor(), None);
    }

    #[::core::prelude::v1::test]
    fn arrows_start_at_the_top_and_stop_at_the_ends() {
        let mut s = Selection::default();
        assert_eq!(s.step(1, false, &ORDER), Some(50));
        assert_eq!(s.step(-1, false, &ORDER), Some(50));
        assert_eq!(s.step(99, true, &ORDER), Some(30));
        assert_eq!(s.len(), 5);
        assert_eq!(s.step(1, false, &[]), None);
    }

    proptest! {
        #[test]
        fn selection_never_holds_a_hidden_row(
            ops in proptest::collection::vec((0u8..6, 0i64..12, any::<bool>()), 0..40),
            visible in proptest::collection::btree_set(0i64..12, 0..12),
        ) {
            let order: Vec<i64> = visible.into_iter().rev().collect();
            let mut s = Selection::default();
            for (op, id, flag) in ops {
                let shown = order.contains(&id);
                match op {
                    0 if shown => s.only(id),
                    1 if shown => s.toggle(id),
                    2 => s.extend(id, flag, &order),
                    3 => s.select_all(&order),
                    4 => { s.step(if flag { 1 } else { -1 }, id % 2 == 0, &order); }
                    5 => s.clear(),
                    _ => {}
                }
                prop_assert_eq!(s.in_order(&order).len(), s.len());
                prop_assert!(s.cursor().is_none_or(|c| order.contains(&c)));
            }
        }
    }
}
