use std::borrow::Cow;

use qbice::storage::intern::Interned;
use rayc_qbice::TrackedEngine;

use super::{LoneAtomOrEffectRow, normalize::key_of};
use crate::ty::{
    Ty,
    effect_row::{EffectRow, EntryView, Generator},
};

/// How a greater row covers one entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Coverage<'g> {
    /// The representative of the family the entry matches, which the caller
    /// relates the entry's generator to.
    Covered(Cow<'g, Generator>),

    NotCovered,
}

impl EffectRow {
    /// Whether `greater` has every label `lesser` may have, under any
    /// substitution.
    pub async fn is_covered_by(
        lesser: &Interned<Ty>,
        greater: &Interned<Ty>,
        engine: &TrackedEngine,
    ) -> bool {
        for wanted in Self::view_of(lesser) {
            match wanted.is_covered_by(greater, engine).await {
                Coverage::Covered(_) => {}
                Coverage::NotCovered => return false,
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

impl EntryView<'_> {
    /// How `greater` covers this entry.
    pub async fn is_covered_by<'g>(
        &self,
        greater: &'g Interned<Ty>,
        engine: &TrackedEngine,
    ) -> Coverage<'g> {
        let key = key_of(&self.generator, engine).await;

        let representative = match EffectRow::lone_atom_or_row(greater) {
            LoneAtomOrEffectRow::LoneAtom(atom) => {
                (key_of(&atom, engine).await == key).then_some(Cow::Owned(atom))
            }

            LoneAtomOrEffectRow::EffectRow(row) => row
                .families
                .get(&key)
                .filter(|family| family.guards().any(|guard| guard.is_subset(&self.guard)))
                .map(|family| Cow::Borrowed(&family.representative)),
        };

        representative.map_or(Coverage::NotCovered, Coverage::Covered)
    }
}

#[cfg(test)]
mod test;
