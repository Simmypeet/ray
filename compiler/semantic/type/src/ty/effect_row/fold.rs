use qbice::storage::intern::Interned;
use rayc_qbice::TrackedEngine;

use super::{
    EffectAtom, EffectRow, ErasedGenerator, Family, Generator, Guard, LabelOrType,
    normalize::{Draft, Saturator, key_of},
};
use crate::{
    fold::{TyFoldable, TyFolder},
    refined::Refined,
    ty::{
        Ty,
        effect_row::{EffectLabel, ErasedLabel},
    },
};

impl TyFoldable for Generator {
    async fn fold_with(&self, folder: &mut impl TyFolder, engine: &TrackedEngine) -> Option<Self> {
        match self {
            Self::Label(label) => label.fold_with(folder, engine).await.map(Self::Label),
            Self::Atom(atom) => {
                atom.0.fold_with(folder, engine).await.map(EffectAtom).map(Self::Atom)
            }
        }
    }
}

/// A [`Family`] after a fold that changed it.
struct FoldedFamily {
    /// The entries the fold left alone, up to lifetimes.
    untouched: Draft,

    /// The other entries, to add again.
    touched: Vec<TouchedEntry>,
}

/// An entry a fold changed: `decided` still matters to its generator.
struct TouchedEntry {
    term: LabelOrType,
    decided: Guard,
    changed: Guard,
}

impl EffectRow {
    /// Folds the row, saturating again only with the entries the fold touches.
    pub(crate) async fn fold_with(
        &self,
        folder: &mut impl TyFolder,
        engine: &TrackedEngine,
    ) -> Option<Interned<Ty>> {
        let mut saturator = Saturator::new(Some(self), engine);
        let mut all_touched = Vec::new();
        let mut is_changed = false;

        for (key, family) in self.families.iter() {
            let outcome = Self::fold_family(key, family, folder, engine).await;
            if let Some(FoldedFamily { untouched, touched }) = outcome {
                is_changed = true;
                saturator.replace_family(key.clone(), untouched);
                all_touched.extend(touched);
            }
        }

        if !is_changed {
            return None;
        }

        // only now, since they may land on any family
        for TouchedEntry { term, decided, changed } in all_touched {
            saturator.add_term(term, &decided, changed).await;
        }

        Some(saturator.finish().await)
    }

    /// Returns `None` if the fold leaves the family alone.
    async fn fold_family(
        key: &ErasedGenerator,
        family: &Family,
        folder: &mut impl TyFolder,
        engine: &TrackedEngine,
    ) -> Option<FoldedFamily> {
        let new_representative = family.representative.fold_with(folder, engine).await;
        let is_same_lifetimes = new_representative.is_none();
        let representative = new_representative.unwrap_or_else(|| family.representative.clone());

        // not by comparing entries: `r := r - E` maps `r - E` to itself, but
        // not the rest of the family
        let is_same_shape = is_same_lifetimes || key_of(&representative, engine).await == *key;

        let mut untouched = Vec::new();
        let mut touched = Vec::new();
        for guard in &family.guards {
            let (kept, changed) = Self::fold_guard(guard, folder, engine).await;

            if is_same_shape && changed.is_empty() {
                untouched.push(guard.clone());
                continue;
            }

            // a new shape decides every label again
            let (decided, changed) = if is_same_shape {
                (kept, changed)
            } else {
                (Guard::new(), kept.into_iter().chain(changed).collect())
            };
            let term = representative.clone().into_label_or_type();
            touched.push(TouchedEntry { term, decided, changed });
        }

        if is_same_lifetimes && touched.is_empty() {
            return None;
        }

        Some(FoldedFamily { untouched: Draft::new(representative, untouched), touched })
    }

    /// The labels of `guard` the fold keeps, and those it changes.
    async fn fold_guard(
        guard: &Guard,
        folder: &mut impl TyFolder,
        engine: &TrackedEngine,
    ) -> (Guard, Guard) {
        let mut kept = Guard::new();
        let mut changed = Guard::new();

        for label in guard.exclusions() {
            let new_label = match label.fold_with(folder, engine).await {
                Some(new_label) => erase_label(new_label, engine).await,
                None => label.clone(),
            };

            if new_label == *label {
                kept.insert(new_label);
            } else {
                changed.insert(new_label);
            }
        }

        (kept, changed)
    }
}

/// Erases a label a fold changed.
fn erase_label(
    label: EffectLabel,
    engine: &TrackedEngine,
) -> impl Future<Output = ErasedLabel> + Send + '_ {
    Refined::new(label).erase_lifetimes(engine)
}

#[cfg(test)]
mod test;
