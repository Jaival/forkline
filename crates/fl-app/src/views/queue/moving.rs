//! Rows that leave or arrive (B1, B2 and B4 of `docs/design/motion-plan.md`):
//! what changed between two reads, and the copies of what left while their
//! height goes to 0.

use std::collections::HashMap;
use std::time::Duration;

use fl_types::{QueueGroup, QueueRow};

use super::Item;
use crate::motion::{NEW_ROW, Once, ROW, stage};

/// More rows than this at once (a batch done, a long sync) do not animate.
const MAX_MOVING: usize = 3;

/// What an [`Item`] stands for, whatever its place in the list.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(super) enum Id<S> {
    Header(QueueGroup),
    Row(S),
}

impl Id<&str> {
    fn owned(self) -> Id<String> {
        match self {
            Id::Header(group) => Id::Header(group),
            Id::Row(key) => Id::Row(key.to_owned()),
        }
    }
}

impl Id<String> {
    fn is(&self, other: Id<&str>) -> bool {
        match (self, other) {
            (Id::Header(a), Id::Header(b)) => *a == b,
            (Id::Row(a), Id::Row(b)) => a == b,
            _ => false,
        }
    }
}

/// What `item` of a list over `rows` stands for. `None`: a copy.
pub(super) fn id(item: Item, rows: &[QueueRow]) -> Option<Id<&str>> {
    match item {
        Item::Header(group) => Some(Id::Header(group)),
        Item::Row(ix) => Some(Id::Row(&rows[ix].key)),
        Item::Gone(_) => None,
    }
}

/// From one list of items to another.
#[derive(Debug, PartialEq)]
pub(super) struct Diff {
    /// For each old item, its new place. `None`: it left.
    pub stays: Vec<Option<usize>>,
    /// The new places of what arrived.
    pub came: Vec<usize>,
}

/// An item that got news and moved for it left its old place and arrived at
/// the new one. A copy in `old` is in neither list: it was on its way out.
pub(super) fn diff(old: &[Item], old_rows: &[QueueRow], new: &[Item], new_rows: &[QueueRow]) -> Diff {
    let was: HashMap<Id<&str>, usize> = old.iter().enumerate().filter_map(|(at, item)| Some((id(*item, old_rows)?, at))).collect();
    let above = |items: &[Item], at: usize| at.checked_sub(1).map(|at| items[at]);
    let moved = |from: usize, to: usize| match (old[from], new[to]) {
        (Item::Row(a), Item::Row(b)) => {
            let (a, b) = (&old_rows[a], &new_rows[b]);
            (a.updated_at, a.group) != (b.updated_at, b.group)
                && above(old, from).and_then(|item| id(item, old_rows)) != above(new, to).and_then(|item| id(item, new_rows))
        }
        _ => false,
    };
    let mut stays = vec![None; old.len()];
    let mut came = Vec::new();
    for (to, item) in new.iter().enumerate() {
        match id(*item, new_rows).and_then(|id| was.get(&id)) {
            Some(&from) if !moved(from, to) => stays[from] = Some(to),
            _ => came.push(to),
        }
    }
    Diff { stays, came }
}

/// An item that left.
pub(super) struct Gone {
    pub group: QueueGroup,
    /// `None`: the header of `group`.
    pub row: Option<QueueRow>,
    /// What it stays below. `None`: the top of the list.
    after: Option<Id<String>>,
    /// How open it was when it left.
    from: f32,
}

struct Came {
    id: Id<String>,
    from: f32,
    /// It comes back from the side it left to.
    back: bool,
}

/// What leaves and arrives together.
pub(super) struct Moving {
    pub clock: Once,
    /// The time of the frame, 0 to 1.
    pub t: f32,
    pub gone: Vec<Gone>,
    came: Vec<Came>,
}

impl Moving {
    /// The items of `diff` to animate: `gone` are places in `old`, `came`
    /// places in `new`. `back`: the keys Undo brings back; `before`: what moved
    /// until now, to go on from there. `None` when there is nothing, or too
    /// much, to show.
    pub fn new(
        (old, old_rows): (&[Item], &[QueueRow]),
        (new, new_rows): (&[Item], &[QueueRow]),
        stays: &[Option<usize>],
        (gone, came): (&[usize], &[usize]),
        back: &[String],
        before: Option<&Moving>,
    ) -> Option<Self> {
        let rows = |items: &[Item], places: &[usize]| places.iter().filter(|at| matches!(items[**at], Item::Row(_))).count();
        if (gone.is_empty() && came.is_empty()) || rows(old, gone) > MAX_MOVING || rows(new, came) > MAX_MOVING {
            return None;
        }
        let gone: Vec<Gone> = gone
            .iter()
            .filter_map(|&at| {
                let (group, row) = match old[at] {
                    Item::Header(group) => (group, None),
                    Item::Row(ix) => (old_rows[ix].group, Some(old_rows[ix].clone())),
                    Item::Gone(_) => return None,
                };
                let after = (0..at).rev().find(|at| stays[*at].is_some()).and_then(|at| id(old[at], old_rows));
                let from = id(old[at], old_rows).and_then(|id| before?.came(id)).map_or(1., |(open, _)| open);
                Some(Gone { group, row, after: after.map(Id::owned), from })
            })
            .collect();
        let came: Vec<Came> = came
            .iter()
            .filter_map(|&at| {
                let id = id(new[at], new_rows)?;
                let from = before.and_then(|m| m.gone.iter().position(|g| g.is(id)).map(|ix| m.gone(ix))).unwrap_or(0.);
                let back = matches!(id, Id::Row(key) if back.iter().any(|k| k == key));
                Some(Came { id: id.owned(), from, back })
            })
            .collect();
        let duration: Duration = if gone.is_empty() && !came.iter().any(|c| c.back) { NEW_ROW } else { ROW };
        Some(Self { clock: Once::new(duration), t: 0., gone, came })
    }

    /// How open the copy `ix` still is: 1 is its full height.
    pub fn gone(&self, ix: usize) -> f32 {
        self.gone[ix].from * (1. - stage(self.t, 0., 1.))
    }

    /// How open an arriving item is, and whether it comes back from the side.
    /// `None`: it did not arrive now.
    pub fn came(&self, id: Id<&str>) -> Option<(f32, bool)> {
        let came = self.came.iter().find(|c| c.id.is(id))?;
        Some((came.from + (1. - came.from) * stage(self.t, 0., 1.), came.back))
    }

    /// `items` with the copies in their old places.
    pub fn place(&self, items: Vec<Item>, rows: &[QueueRow]) -> Vec<Item> {
        let add = |placed: &mut Vec<Item>, id: Option<Id<&str>>| {
            for (ix, gone) in self.gone.iter().enumerate() {
                let here = match (&gone.after, id) {
                    (Some(after), Some(id)) => after.is(id),
                    (after, id) => after.is_none() && id.is_none(),
                };
                if here {
                    placed.push(Item::Gone(ix));
                }
            }
        };
        let mut placed = Vec::with_capacity(items.len() + self.gone.len());
        add(&mut placed, None);
        for item in items {
            placed.push(item);
            add(&mut placed, id(item, rows));
        }
        placed
    }
}

impl Gone {
    fn is(&self, id: Id<&str>) -> bool {
        match (&self.row, id) {
            (None, Id::Header(group)) => self.group == group,
            (Some(row), Id::Row(key)) => row.key == key,
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::row;
    use super::*;

    const G: QueueGroup = QueueGroup::Mentioned;

    fn rows(keys: &[(&str, i64)]) -> Vec<QueueRow> {
        keys.iter().map(|(key, at)| QueueRow { updated_at: *at, ..row(key, G) }).collect()
    }

    fn items(rows: &[QueueRow]) -> Vec<Item> {
        std::iter::once(Item::Header(G)).chain((0..rows.len()).map(Item::Row)).collect()
    }

    /// `(places that left, places that arrived)`
    fn change(old: &[(&str, i64)], new: &[(&str, i64)]) -> (Vec<usize>, Vec<usize>) {
        let (old, new) = (rows(old), rows(new));
        let diff = diff(&items(&old), &old, &items(&new), &new);
        ((0..diff.stays.len()).filter(|at| diff.stays[*at].is_none()).collect(), diff.came)
    }

    #[test]
    fn a_diff_finds_what_left_arrived_and_moved_with_news() {
        assert_eq!(change(&[("a", 3), ("b", 2)], &[("a", 3), ("b", 2)]), (vec![], vec![]));
        assert_eq!(change(&[("a", 3), ("b", 2)], &[("b", 2)]), (vec![1], vec![]));
        assert_eq!(change(&[("a", 3)], &[("n", 4), ("a", 3)]), (vec![], vec![1]));
        // News for "b" move it to the top; "a" has news in its place.
        assert_eq!(change(&[("a", 3), ("b", 2)], &[("b", 9), ("a", 3)]), (vec![2], vec![1]));
        assert_eq!(change(&[("a", 3), ("b", 2)], &[("a", 9), ("b", 2)]), (vec![], vec![]));
    }

    #[test]
    fn copies_stay_below_what_was_above_them() {
        let old = rows(&[("a", 5), ("b", 4), ("c", 3), ("d", 2)]);
        let new = rows(&[("a", 5), ("d", 2)]);
        let (was, is) = (items(&old), items(&new));
        let diff = diff(&was, &old, &is, &new);
        let moving = Moving::new((&was, &old), (&is, &new), &diff.stays, (&[2, 3], &[]), &[], None).unwrap();
        assert_eq!(moving.place(is, &new), [Item::Header(G), Item::Row(0), Item::Gone(0), Item::Gone(1), Item::Row(1)]);
    }
}
