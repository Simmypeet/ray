//! The guard of an entry, kept opaque so its set can change representation.

use std::collections::{BTreeSet, btree_set};

use qbice::{Decode, Encode, Identifiable, StableHash};

use crate::ty::effect_row::ErasedLabel;

/// The exclusions of an entry: the label shapes it leaves out.
#[derive(
    Debug,
    Clone,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    StableHash,
    Encode,
    Decode,
    Identifiable,
)]
pub struct Guard(BTreeSet<ErasedLabel>);

impl Guard {
    #[must_use]
    pub const fn new() -> Self { Self(BTreeSet::new()) }

    pub fn exclusions(&self) -> impl ExactSizeIterator<Item = &ErasedLabel> + Clone {
        self.0.iter()
    }

    #[must_use]
    pub fn len(&self) -> usize { self.0.len() }

    #[must_use]
    pub fn is_empty(&self) -> bool { self.0.is_empty() }

    #[must_use]
    pub fn contains(&self, label: &ErasedLabel) -> bool { self.0.contains(label) }

    /// Whether every exclusion of `self` is in `other`.
    #[must_use]
    pub fn is_subset(&self, other: &Self) -> bool { self.0.is_subset(&other.0) }

    /// The exclusions of `self` that `other` lacks.
    pub fn difference<'a>(&'a self, other: &'a Self) -> impl Iterator<Item = &'a ErasedLabel> {
        self.0.difference(&other.0)
    }

    pub fn insert(&mut self, label: ErasedLabel) -> bool { self.0.insert(label) }

    /// The guard with `label` no longer excluded.
    pub fn without<'a>(
        &'a self,
        label: &'a ErasedLabel,
    ) -> impl Iterator<Item = &'a ErasedLabel> + 'a {
        self.0.iter().filter(move |exclusion| *exclusion != label)
    }

    #[must_use]
    pub fn contains_non_lifetime_inference(&self) -> bool {
        self.0.iter().any(|label| label.contains_non_lifetime_inference())
    }
}

impl FromIterator<ErasedLabel> for Guard {
    fn from_iter<T: IntoIterator<Item = ErasedLabel>>(iter: T) -> Self {
        Self(iter.into_iter().collect())
    }
}

impl Extend<ErasedLabel> for Guard {
    fn extend<T: IntoIterator<Item = ErasedLabel>>(&mut self, iter: T) { self.0.extend(iter); }
}

impl IntoIterator for Guard {
    type Item = ErasedLabel;
    type IntoIter = btree_set::IntoIter<ErasedLabel>;

    fn into_iter(self) -> Self::IntoIter { self.0.into_iter() }
}
