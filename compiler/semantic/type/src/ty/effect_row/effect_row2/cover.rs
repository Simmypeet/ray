//! Cover: whether a row has every label another row may have.

use std::{borrow::Cow, collections::BTreeSet};

use qbice::storage::intern::Interned;
use rayc_hash::FxHashSet;
use rayc_qbice::TrackedEngine;

use super::normalize::key_of;
use crate::ty::{
    Ty,
    effect_row::{
        AtomState, EffectAtom, EffectRow2, ErasedLabel, Generator, compare::LabelComparison,
        effect_row2::EntryView,
    },
};

/// How a greater row covers one entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Coverage<'g> {
    /// The representative of the family the entry matches, which the caller
    /// relates the entry's generator to.
    Covered(Cow<'g, Generator>),

    NotCovered,

    /// Not covered yet, but resolving inference variables may cover it.
    Uncertain,
}

impl EffectRow2 {
    /// Whether `greater` has every label `lesser` may have, under any
    /// substitution; an uncertain entry isn't covered.
    pub async fn is_covered_by(
        lesser: &Interned<Ty>,
        greater: &Interned<Ty>,
        engine: &TrackedEngine,
    ) -> bool {
        for wanted in Self::view_of(lesser) {
            match wanted.is_covered_by(greater, engine).await {
                Coverage::Covered(_) => {}
                Coverage::NotCovered | Coverage::Uncertain => return false,
            }
        }

        true
    }

    /// Whether both rows may have the same labels, under any substitution.
    pub async fn covers_each_other(
        left: &Interned<Ty>,
        right: &Interned<Ty>,
        engine: &TrackedEngine,
    ) -> bool {
        Self::is_covered_by(left, right, engine).await
            && Self::is_covered_by(right, left, engine).await
    }
}

/// Whether something keeps an entry from being covered.
enum Fit {
    Fits,
    Uncertain,
    Fails,
}

impl EntryView<'_> {
    /// How `greater` covers this entry.
    pub async fn is_covered_by<'g>(
        &self,
        greater: &'g Interned<Ty>,
        engine: &TrackedEngine,
    ) -> Coverage<'g> {
        self.is_covered_with_seen(greater, &FxHashSet::default(), engine).await
    }

    /// `seen` are the holes being filled further up, which can't fill each
    /// other.
    async fn is_covered_with_seen<'g>(
        &self,
        greater: &'g Interned<Ty>,
        seen: &FxHashSet<ErasedLabel>,
        engine: &TrackedEngine,
    ) -> Coverage<'g> {
        let (greater_row, greater_atom) = EffectRow2::row_or_atom(greater);

        // a lone atom is one entry that excludes nothing
        if let Some(atom) = greater_atom
            && atom.has_same_shape(&self.generator, engine).await
        {
            return Coverage::Covered(Cow::Owned(atom));
        }

        let mut uncertain = false;

        let key = key_of(&self.generator, engine).await;
        if let Some(greater_family) = greater_row.and_then(|row| row.families.get(&key)) {
            for greater_entry in &greater_family.guards {
                match self.fit(greater_entry.exclusions(), greater, seen, engine).await {
                    Fit::Fits => {
                        return Coverage::Covered(Cow::Borrowed(&greater_family.representative));
                    }
                    Fit::Uncertain => uncertain = true,
                    Fit::Fails => {}
                }
            }
        }

        if uncertain
            || self.generator.may_vanish(&self.guard, engine).await
            || self.may_take_shape(greater, engine).await
        {
            Coverage::Uncertain
        } else {
            Coverage::NotCovered
        }
    }

    /// Whether the matched entry excluding `exclusions` covers this one.
    async fn fit(
        &self,
        exclusions: &BTreeSet<ErasedLabel>,
        greater: &Interned<Ty>,
        seen: &FxHashSet<ErasedLabel>,
        engine: &TrackedEngine,
    ) -> Fit {
        let mut fit = Fit::Fits;

        for exclusion in exclusions {
            match self.fit_despite(exclusion, greater, seen, engine).await {
                Fit::Fits => {}
                Fit::Uncertain => fit = Fit::Uncertain,
                Fit::Fails => return Fit::Fails,
            }
        }

        fit
    }

    /// Whether this entry lacks `exclusion`, or another entry of `greater`
    /// fills that hole.
    async fn fit_despite(
        &self,
        exclusion: &ErasedLabel,
        greater: &Interned<Ty>,
        seen: &FxHashSet<ErasedLabel>,
        engine: &TrackedEngine,
    ) -> Fit {
        if self.guard.contains(exclusion) {
            return Fit::Fits;
        }

        let mut undecided = false;
        if let Generator::Label(own) = &*self.generator {
            match own.compare(exclusion, engine).await {
                LabelComparison::Apart => return Fit::Fits,
                LabelComparison::WaitForInference => undecided = true,
                LabelComparison::Blocked | LabelComparison::SameShape => {}
            }
        }
        for excluded in self.guard.iter() {
            if excluded.compare(exclusion, engine).await == LabelComparison::WaitForInference {
                undecided = true;
            }
        }

        let filled = if seen.contains(exclusion) {
            Coverage::NotCovered
        } else {
            let mut seen = seen.clone();
            seen.insert(exclusion.clone());

            let hole = EntryView {
                generator: Cow::Owned(Generator::Label(exclusion.clone().into_inner())),
                guard: Cow::Borrowed(&*self.guard),
            };
            Box::pin(hole.is_covered_with_seen(greater, &seen, engine)).await
        };

        match filled {
            Coverage::Covered(_) => Fit::Fits,
            Coverage::Uncertain => Fit::Uncertain,
            Coverage::NotCovered if undecided => Fit::Uncertain,
            Coverage::NotCovered => Fit::Fails,
        }
    }

    /// Whether inference may still give a family of `greater` this entry's
    /// shape.
    async fn may_take_shape(&self, greater: &Interned<Ty>, engine: &TrackedEngine) -> bool {
        for representative in EffectRow2::generators_of(greater) {
            if representative.may_become(&self.generator, engine).await {
                return true;
            }
        }

        false
    }
}

impl Generator {
    /// Whether inference may still leave nothing of this generator under
    /// `guard`.
    async fn may_vanish(&self, guard: &BTreeSet<ErasedLabel>, engine: &TrackedEngine) -> bool {
        match self {
            Self::Label(label) => {
                for excluded in guard {
                    if label.compare(excluded, engine).await == LabelComparison::WaitForInference {
                        return true;
                    }
                }

                false
            }
            Self::Atom(atom) => atom.is_unresolved(),
        }
    }

    /// Whether inference may still make this generator give labels of
    /// `other`'s shape.
    async fn may_become(&self, other: &Self, engine: &TrackedEngine) -> bool {
        match (self, other) {
            (Self::Label(own), Self::Label(other)) => {
                own.compare(other, engine).await == LabelComparison::WaitForInference
            }
            (Self::Atom(atom), Self::Label(_) | Self::Atom(_)) => atom.is_unresolved(),
            (Self::Label(_), Self::Atom(_)) => false,
        }
    }
}

impl EffectAtom {
    /// Whether inference may still change what this atom holds.
    fn is_unresolved(&self) -> bool {
        match self.get_atom_state() {
            AtomState::Flexible | AtomState::Stuck => true,
            AtomState::Rigid => false,
        }
    }
}

#[cfg(test)]
mod test;
