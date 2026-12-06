use std::{borrow::Cow, collections::BTreeSet};

use qbice::{StableHash, storage::intern::Interned};
use rayc_hash::FxHashSet;
use rayc_qbice::TrackedEngine;

use crate::{
    refined::LifetimeErasable,
    ty::{
        Ty,
        effect_row::{
            EffectLabel, EffectRow2, ErasedLabel, Generator, compare::LabelComparison,
            effect_row2::EntryView,
        },
    },
};

/// What in the greater row provides a wanted entry.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, StableHash)]
pub struct Cover {
    /// Entries with the same generator, to be related to the wanted one.
    matched: Vec<Generator>,

    /// Labels whose handlers may receive a part of the wanted entry.
    captured: Vec<EffectLabel>,
}

impl Cover {
    pub fn matched(&self) -> impl Iterator<Item = &Generator> { self.matched.iter() }

    pub fn captured(&self) -> impl Iterator<Item = &EffectLabel> { self.captured.iter() }
}

impl EffectRow2 {
    /// Whether `greater` has every label `lesser` may have, under any
    /// substitution.
    pub async fn covers(
        lesser: &Interned<Ty>,
        greater: &Interned<Ty>,
        engine: &TrackedEngine,
    ) -> bool {
        let greater = Self::view_of(greater);

        for wanted in Self::view_of(lesser) {
            if wanted.find_cover(greater.clone(), engine).await.is_none() {
                return false;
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
        Self::covers(left, right, engine).await && Self::covers(right, left, engine).await
    }
}

impl<'a> EntryView<'a> {
    /// Returns how `greater` covers this entry; all of `greater` is fixed.
    pub async fn find_cover<'g>(
        &self,
        greater: impl Iterator<Item = EntryView<'g>> + Clone,
        engine: &TrackedEngine,
    ) -> Option<Cover> {
        self.find_cover_in(greater.clone(), greater, engine).await
    }

    /// Returns how `greater` covers this entry, where only `fixed` is known for
    /// good; the rest of `greater` only provides what the labels leave.
    pub async fn find_cover_in<'f, 'g>(
        &self,
        fixed: impl Iterator<Item = EntryView<'f>> + Clone,
        greater: impl Iterator<Item = EntryView<'g>> + Clone,
        engine: &TrackedEngine,
    ) -> Option<Cover> {
        self.cover_with_seen(&FxHashSet::default(), fixed, greater, engine).await
    }

    /// The labels of `fixed` that capture a part of this entry, and the rest.
    pub async fn split<'f>(
        &self,
        fixed: impl Iterator<Item = EntryView<'f>> + Clone,
        engine: &TrackedEngine,
    ) -> (Vec<EffectLabel>, EntryView<'a>) {
        self.labels_first(&FxHashSet::default(), fixed, engine).await
    }

    /// `seen` are the label shapes being provided further up, which aren't
    /// tried again: two guarded labels can wait for each other.
    async fn cover_with_seen<'f, 'g>(
        &self,
        seen: &FxHashSet<ErasedLabel>,
        fixed: impl Iterator<Item = EntryView<'f>> + Clone,
        greater: impl Iterator<Item = EntryView<'g>>,
        engine: &TrackedEngine,
    ) -> Option<Cover> {
        let matched = self.outright(fixed.clone(), engine).await;
        if !matched.is_empty() {
            return Some(Cover { matched, captured: Vec::new() });
        }

        let (captured, rest) = self.labels_first(seen, fixed, engine).await;
        let matched = rest.outright(greater, engine).await;
        if matched.is_empty() {
            return None;
        }

        Some(Cover { matched, captured })
    }

    /// The generators of the entries of `greater` with the same generator that
    /// leave out nothing this entry may have.
    async fn outright<'g>(
        &self,
        greater: impl Iterator<Item = EntryView<'g>>,
        engine: &TrackedEngine,
    ) -> Vec<Generator> {
        let mut matched = Vec::new();

        'entries: for entry in greater {
            if matched.contains(&*entry.generator)
                || !entry.generator.has_same_shape(&self.generator, engine).await
            {
                continue;
            }

            for exclusion in entry.guard.iter() {
                if self.may_have(exclusion, engine).await {
                    continue 'entries;
                }
            }

            matched.push(entry.generator.into_owned());
        }

        matched
    }

    /// Takes out of this entry every label of `fixed` it may have and `fixed`
    /// provides, capturing what provides it.
    async fn labels_first<'f>(
        &self,
        seen: &FxHashSet<ErasedLabel>,
        fixed: impl Iterator<Item = EntryView<'f>> + Clone,
        engine: &TrackedEngine,
    ) -> (Vec<EffectLabel>, EntryView<'a>) {
        let own = self.generator.erased_label(engine).await;

        let mut shapes = BTreeSet::new();
        for entry in fixed.clone() {
            shapes.extend(entry.generator.erased_label(engine).await);
        }

        let mut captured = Vec::new();
        let mut provided = Vec::new();

        for shape in shapes {
            // a label of this entry's own shape covers all of it, not a part
            if own.as_ref() == Some(&shape)
                || seen.contains(&shape)
                || !self.may_have(&shape, engine).await
            {
                continue;
            }

            let mut shape_seen = seen.clone();
            shape_seen.extend(own.iter().cloned());
            shape_seen.insert(shape.clone());

            let wanted = EntryView {
                generator: Cow::Owned(Generator::Label(shape.clone().into_inner())),
                guard: self.guard.clone(),
            };

            let found =
                Box::pin(wanted.cover_with_seen(&shape_seen, fixed.clone(), fixed.clone(), engine))
                    .await;

            if let Some(found) = found {
                let labels = found
                    .matched
                    .into_iter()
                    .map(|generator| generator.into_label().expect("a label matches only labels"))
                    .chain(found.captured);

                for label in labels {
                    if !captured.contains(&label) {
                        captured.push(label);
                    }
                }

                provided.push(shape);
            }
        }

        let mut guard = self.guard.clone();
        if !provided.is_empty() {
            guard.to_mut().extend(provided);
        }

        (captured, EntryView { generator: self.generator.clone(), guard })
    }

    async fn may_have(&self, erased_label: &ErasedLabel, engine: &TrackedEngine) -> bool {
        // the guard of this entry, has explicitly forbidden the
        // `erased_label`, so it never may have it.
        if self.guard.contains(erased_label) {
            return false;
        }

        match &*self.generator {
            Generator::Label(effect_label) => {
                effect_label.compare(erased_label, engine).await != LabelComparison::Apart
            }

            // atom is opaque, so we have to overapproximate and say it may
            // have any label.
            Generator::Atom(_) => true,
        }
    }
}

impl Generator {
    async fn erased_label(&self, engine: &TrackedEngine) -> Option<ErasedLabel> {
        match self {
            Self::Label(label) => Some(label.erase_lifetime(engine).await),
            Self::Atom(_) => None,
        }
    }

    fn into_label(self) -> Option<EffectLabel> {
        match self {
            Self::Label(label) => Some(label),
            Self::Atom(_) => None,
        }
    }
}

#[cfg(test)]
mod test;
