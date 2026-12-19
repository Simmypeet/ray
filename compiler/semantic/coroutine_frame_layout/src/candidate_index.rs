use rayc_hash::FxHashMap;
use rayc_transitive_closure::BitSet;

use crate::savable::Savable;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CandidateIndex {
    values: Vec<Savable>,
    numbers: FxHashMap<Savable, usize>,
}

impl CandidateIndex {
    pub(crate) fn new(values: impl IntoIterator<Item = Savable>) -> Self {
        let mut values = values.into_iter().collect::<Vec<_>>();
        values.sort_unstable();
        values.dedup();

        let numbers = values.iter().enumerate().map(|(number, value)| (*value, number)).collect();

        Self { values, numbers }
    }

    #[must_use]
    pub const fn len(&self) -> usize { self.values.len() }

    #[must_use]
    pub const fn is_empty(&self) -> bool { self.values.is_empty() }

    #[must_use]
    pub fn number_of(&self, value: Savable) -> Option<usize> { self.numbers.get(&value).copied() }

    #[must_use]
    pub fn value_of(&self, number: usize) -> Savable { self.values[number] }

    #[must_use]
    pub fn values(&self) -> impl ExactSizeIterator<Item = Savable> + '_ {
        self.values.iter().copied()
    }

    #[must_use]
    pub fn empty_set(&self) -> BitSet { BitSet::new(self.values.len()) }

    #[must_use]
    pub fn set_of(&self, values: impl IntoIterator<Item = Savable>) -> BitSet {
        let mut set = self.empty_set();
        self.extend_set(&mut set, values);
        set
    }

    pub fn extend_set(&self, set: &mut BitSet, values: impl IntoIterator<Item = Savable>) {
        for value in values {
            if let Some(number) = self.number_of(value) {
                set.set(number);
            }
        }
    }
}
