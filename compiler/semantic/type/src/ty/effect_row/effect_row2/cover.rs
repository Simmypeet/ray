//! Cover: whether a row has every label another row may have.

use std::{borrow::Cow, collections::BTreeSet};

use qbice::storage::intern::Interned;
use rayc_hash::FxHashSet;
use rayc_qbice::TrackedEngine;

use super::LoneAtomOrEffectRow;
use crate::{
    refined::LifetimeErasable,
    ty::{
        Ty,
        effect_row::{
            AtomState, Comparison, EffectAtom, EffectRow2, ErasedLabel, Generator, Guard,
            effect_row2::{EntryView, Family},
        },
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
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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
        match EffectRow2::lone_atom_or_row(greater) {
            LoneAtomOrEffectRow::LoneAtom(gt_atom) => {
                match gt_atom.compare(&self.generator, engine).await {
                    Comparison::Blocked | Comparison::Apart => {
                        if self.generator.may_vanish(&self.guard, engine).await {
                            Coverage::Uncertain
                        } else {
                            Coverage::NotCovered
                        }
                    }

                    Comparison::WaitForInference => Coverage::Uncertain,
                    Comparison::SameShape => Coverage::Covered(Cow::Owned(gt_atom)),
                }
            }

            LoneAtomOrEffectRow::EffectRow(effect_row2) => {
                let mut uncertain = false;

                let key = self.generator.erase_lifetime(engine).await;

                // iterate through each family and find a candidate
                for (family_key, family) in effect_row2.families() {
                    match key.compare(family_key, engine).await {
                        Comparison::Blocked | Comparison::Apart => continue,
                        Comparison::WaitForInference => {
                            uncertain = true;
                            continue;
                        }

                        Comparison::SameShape => {}
                    }

                    match self.is_covered_by_family(family, greater, seen, engine).await {
                        Fit::Fits => {
                            return Coverage::Covered(Cow::Borrowed(&family.representative));
                        }
                        Fit::Fails => {}
                        Fit::Uncertain => uncertain = true,
                    }
                }

                if uncertain || self.generator.may_vanish(&self.guard, engine).await {
                    Coverage::Uncertain
                } else {
                    Coverage::NotCovered
                }
            }
        }
    }

    async fn is_covered_by_family(
        &self,
        family: &Family,
        greater: &Interned<Ty>,
        seen: &FxHashSet<ErasedLabel>,
        engine: &TrackedEngine,
    ) -> Fit {
        let mut uncertain = false;

        for greater_guard in &family.guards {
            match self.is_covered_by_entry(greater_guard, greater, seen, engine).await {
                Fit::Fits => return Fit::Fits,
                // some other entry may cover this one
                Fit::Fails => {}
                Fit::Uncertain => uncertain = true,
            }
        }

        if uncertain { Fit::Uncertain } else { Fit::Fails }
    }

    async fn is_covered_by_entry(
        &self,
        greater_guard: &Guard,
        greater: &Interned<Ty>,
        seen: &FxHashSet<ErasedLabel>,
        engine: &TrackedEngine,
    ) -> Fit {
        let mut uncertain = false;

        for greater_exclusion in greater_guard.exclusions() {
            // if it's already in the lesser side, it's not a hole
            if self.guard.contains(greater_exclusion) {
                continue;
            }

            match self.cover_hole(greater_exclusion, greater, seen, engine).await {
                Fit::Fits => {}

                Fit::Uncertain => uncertain = true,

                // this one hole has been found that will never be filled for sure.
                // therefore, this entry is failed certainly
                Fit::Fails => return Fit::Fails,
            }
        }

        if uncertain { Fit::Uncertain } else { Fit::Fits }
    }

    async fn cover_hole(
        &self,
        hole: &ErasedLabel,
        greater: &Interned<Ty>,
        seen: &FxHashSet<ErasedLabel>,
        engine: &TrackedEngine,
    ) -> Fit {
        // stop infinite loop
        if seen.contains(hole) {
            return Fit::Fails;
        }

        // by label first
        let entry = EntryView {
            generator: Cow::Owned(Generator::Label(hole.clone().into_inner())),
            guard: Cow::Borrowed(&self.guard),
        };

        let mut seen_cloned = seen.clone();
        seen_cloned.insert(hole.clone());

        let mut uncertain =
            match Box::pin(entry.is_covered_with_seen(greater, &seen_cloned, engine)).await {
                Coverage::Covered(_) => return Fit::Fits,
                Coverage::NotCovered => false,
                Coverage::Uncertain => true,
            };

        // by siblings next
        match EffectRow2::lone_atom_or_row(greater) {
            LoneAtomOrEffectRow::LoneAtom(generator) => {
                match generator.compare(&self.generator, engine).await {
                    Comparison::Blocked | Comparison::Apart => Fit::Fails,
                    Comparison::WaitForInference => Fit::Uncertain,
                    Comparison::SameShape => Fit::Fits,
                }
            }

            LoneAtomOrEffectRow::EffectRow(effect_row2) => {
                let key = self.generator.erase_lifetime(engine).await;

                for (family_key, family) in effect_row2.families() {
                    match key.compare(family_key, engine).await {
                        Comparison::Blocked | Comparison::Apart => continue,
                        Comparison::WaitForInference => {
                            uncertain = true;
                            continue;
                        }

                        Comparison::SameShape => {}
                    }

                    match self.sibling_cover_hole(hole, family, engine).await {
                        Fit::Fits => return Fit::Fits,
                        Fit::Fails => {}
                        Fit::Uncertain => uncertain = true,
                    }
                }

                if uncertain { Fit::Uncertain } else { Fit::Fails }
            }
        }
    }

    async fn sibling_cover_hole(
        &self,
        hole: &ErasedLabel,
        family: &Family,
        engine: &TrackedEngine,
    ) -> Fit {
        let mut uncertain = false;

        'next_entry: for guard in &family.guards {
            // all exclusion in a single entry must be apart
            for exclusion in guard.exclusions() {
                match hole.compare(exclusion, engine).await {
                    Comparison::Apart => {}

                    // this sibling couldn't provide the hole for sure
                    Comparison::WaitForInference => {
                        uncertain = true;
                        continue 'next_entry;
                    }
                    Comparison::Blocked | Comparison::SameShape => {
                        continue 'next_entry;
                    }
                }
            }

            // all is apart
            return Fit::Fits;
        }

        if uncertain { Fit::Uncertain } else { Fit::Fails }
    }
}

impl Generator {
    /// Whether inference may still leave nothing of this generator under
    /// `guard`.
    async fn may_vanish(&self, guard: &BTreeSet<ErasedLabel>, engine: &TrackedEngine) -> bool {
        match self {
            Self::Label(label) => {
                for excluded in guard {
                    if label.compare(excluded, engine).await == Comparison::WaitForInference {
                        return true;
                    }
                }

                false
            }
            Self::Atom(atom) => atom.is_unresolved(),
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
