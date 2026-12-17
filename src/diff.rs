//! Turns one ordered list of row ids into another with removals, moves and
//! insertions, so a table can keep its selection, expanded rows and scroll
//! position instead of reloading.

use std::collections::HashSet;
use std::hash::Hash;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op<T> {
    Remove(usize),
    /// `from` is always after `to`: the item jumps back to `to`.
    Move {
        from: usize,
        to: usize,
    },
    Insert(usize, T),
}

impl<T: Copy> Op<T> {
    /// Applies the step to `list`, as the table applies it to its rows.
    pub fn apply(self, list: &mut Vec<T>) {
        match self {
            Op::Remove(index) => {
                list.remove(index);
            }
            Op::Move { from, to } => {
                let item = list.remove(from);
                list.insert(to, item);
            }
            Op::Insert(index, item) => list.insert(index, item),
        }
    }
}

/// Reusable buffers, so diffing on every refresh does not allocate.
pub struct Differ<T> {
    wanted: HashSet<T>,
    work: Vec<T>,
}

impl<T> Default for Differ<T> {
    fn default() -> Self {
        Self {
            wanted: HashSet::new(),
            work: Vec::new(),
        }
    }
}

impl<T: Copy + Eq + Hash> Differ<T> {
    /// Fills `ops` with the steps that turn `old` into `new`. Each index
    /// refers to the list as the previous steps left it. Ids must be unique
    /// within each list.
    pub fn diff(&mut self, old: &[T], new: &[T], ops: &mut Vec<Op<T>>) {
        ops.clear();
        if old == new {
            return;
        }
        self.wanted.clear();
        self.wanted.extend(new.iter().copied());
        self.work.clear();
        self.work.extend_from_slice(old);
        for index in (0..old.len()).rev() {
            if !self.wanted.contains(&old[index]) {
                ops.push(Op::Remove(index));
                self.work.remove(index);
            }
        }
        // `work` now holds only wanted ids; reuse the set for what it has.
        self.wanted.clear();
        self.wanted.extend(self.work.iter().copied());
        for (to, &item) in new.iter().enumerate() {
            if self.work.get(to) == Some(&item) {
                continue;
            }
            let op = if self.wanted.contains(&item) {
                // Already placed items sit before `to`, so it is further on.
                let from = to + 1 + self.work[to + 1..].iter().position(|&x| x == item).unwrap();
                Op::Move { from, to }
            } else {
                Op::Insert(to, item)
            };
            ops.push(op);
            op.apply(&mut self.work);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(old: &[u32], new: &[u32]) -> Vec<Op<u32>> {
        let mut ops = Vec::new();
        Differ::default().diff(old, new, &mut ops);
        let mut list = old.to_vec();
        for &op in &ops {
            if let Op::Move { from, to } = op {
                assert!(from > to);
            }
            op.apply(&mut list);
        }
        assert_eq!(list, new, "ops {ops:?}");
        ops
    }

    #[test]
    fn equal_lists_need_nothing() {
        assert!(check(&[1, 2, 3], &[1, 2, 3]).is_empty());
    }

    #[test]
    fn a_rise_in_the_ranking_is_one_move() {
        assert_eq!(
            check(&[1, 2, 3, 4], &[4, 1, 2, 3]),
            [Op::Move { from: 3, to: 0 }]
        );
    }

    #[test]
    fn removals_insertions_and_moves_combine() {
        check(&[1, 2, 3, 4, 5], &[6, 5, 3, 7, 1]);
        check(&[], &[1, 2]);
        check(&[1, 2], &[]);
        check(&[3, 1, 2], &[1, 2, 3]);
    }

    #[test]
    fn shuffles_converge() {
        // A deterministic pseudo-random walk over many reorderings.
        let mut seed = 0x2545_f491_u32;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed
        };
        let mut old: Vec<u32> = (0..20).collect();
        for _ in 0..200 {
            let mut new: Vec<u32> = (0..30).filter(|_| next() % 3 != 0).collect();
            for index in (1..new.len()).rev() {
                new.swap(index, next() as usize % (index + 1));
            }
            check(&old, &new);
            old = new;
        }
    }
}
