//! Remembers which groups the user had expanded while they are out of the
//! table, so they come back expanded.
//!
//! The outline view forgets the expansion of a row it removes. A search that
//! hides a group removes it, so without this the group would return collapsed
//! once the search is cleared.

use std::collections::HashSet;
use std::hash::Hash;

pub struct Expansion<T> {
    remembered: HashSet<T>,
}

impl<T> Default for Expansion<T> {
    fn default() -> Self {
        Self {
            remembered: HashSet::new(),
        }
    }
}

impl<T: Copy + Eq + Hash> Expansion<T> {
    /// A row leaves the table. `expanded` is whether it was open; `by_search`
    /// is whether the search opened it rather than the user, in which case it
    /// is not remembered.
    pub fn hide(&mut self, id: T, expanded: bool, by_search: bool) {
        if expanded && !by_search {
            self.remembered.insert(id);
        } else {
            self.remembered.remove(&id);
        }
    }

    /// A row enters the table. Returns whether it should be opened, and stops
    /// remembering it: from here the table keeps its state again.
    pub fn show(&mut self, id: T) -> bool {
        self.remembered.remove(&id)
    }

    /// Forgets the rows that no longer exist.
    pub fn retain(&mut self, mut exists: impl FnMut(&T) -> bool) {
        self.remembered.retain(|id| exists(id));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_expanded_group_returns_expanded() {
        let mut expansion = Expansion::default();
        expansion.hide(1, true, false);
        assert!(expansion.show(1));
    }

    #[test]
    fn it_is_opened_only_once() {
        let mut expansion = Expansion::default();
        expansion.hide(1, true, false);
        assert!(expansion.show(1));
        assert!(!expansion.show(1));
    }

    #[test]
    fn a_collapsed_group_returns_collapsed() {
        let mut expansion = Expansion::default();
        expansion.hide(1, false, false);
        assert!(!expansion.show(1));
    }

    #[test]
    fn a_group_the_search_expanded_returns_collapsed() {
        let mut expansion = Expansion::default();
        expansion.hide(1, true, true);
        assert!(!expansion.show(1));
    }

    #[test]
    fn the_last_state_wins() {
        let mut expansion = Expansion::default();
        expansion.hide(1, true, false);
        expansion.hide(1, false, false);
        assert!(!expansion.show(1));
    }

    #[test]
    fn groups_that_no_longer_exist_are_forgotten() {
        let mut expansion = Expansion::default();
        expansion.hide(1, true, false);
        expansion.hide(2, true, false);
        expansion.retain(|&id| id == 2);
        assert!(!expansion.show(1));
        assert!(expansion.show(2));
    }
}
