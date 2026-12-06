use std::collections::{BTreeMap, BTreeSet};

use qbice::storage::intern::Interned;
use rayc_qbice::TrackedEngine;

use super::{
    EffectAtom, EffectRow2, ErasedGenerator, Family, Generator, LabelOrType, normalize::key_of,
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

/// What folding one [`Family`] did to it.
enum FamilyFold {
    Unchanged,

    /// Only the representative's lifetimes changed.
    LifetimesOnly(Generator),

    /// The family needs normalizing again.
    Dirty {
        term: LabelOrType,
        guards: Vec<FoldedGuard>,
    },
}

/// A guard after a fold: exclusions it left alone stay decided, the ones it
/// changed are decided again.
struct FoldedGuard {
    decided: BTreeSet<ErasedLabel>,
    changed: Vec<ErasedLabel>,
}

impl EffectRow2 {
    /// Folds the row, normalizing only the families the fold affects.
    pub(crate) async fn fold_with(
        &self,
        folder: &mut impl TyFolder,
        engine: &TrackedEngine,
    ) -> Option<Interned<Ty>> {
        let mut changed = false;
        let mut families = BTreeMap::new();
        let mut drafts = BTreeMap::new();

        for (key, family) in self.families.iter() {
            match Self::fold_family(key, family, folder, engine).await {
                FamilyFold::Unchanged => {
                    families.insert(key.clone(), family.clone());
                }

                FamilyFold::LifetimesOnly(representative) => {
                    changed = true;
                    families.insert(
                        key.clone(),
                        engine.intern(Family { representative, guards: family.guards.clone() }),
                    );
                }

                FamilyFold::Dirty { term, guards } => {
                    changed = true;
                    for FoldedGuard { decided, changed } in guards {
                        Self::add_term(&mut drafts, term.clone(), &decided, changed, engine).await;
                    }
                }
            }
        }

        if !changed {
            return None;
        }

        Some(Self::finish(families, drafts, engine).await)
    }

    async fn fold_family(
        key: &ErasedGenerator,
        family: &Family,
        folder: &mut impl TyFolder,
        engine: &TrackedEngine,
    ) -> FamilyFold {
        let new_representative = family.representative.fold_with(folder, engine).await;

        let mut labels_changed = false;
        let mut guards = Vec::with_capacity(family.guards.len());
        for guard in &family.guards {
            let mut new_guard = FoldedGuard { decided: BTreeSet::new(), changed: Vec::new() };

            for label in guard.exclusions.iter() {
                match label.fold_with(folder, engine).await {
                    Some(new_label) => {
                        new_guard.changed.push(erase_label(new_label, engine).await);
                    }
                    None => {
                        new_guard.decided.insert(label.clone());
                    }
                }
            }

            labels_changed |= !new_guard.changed.is_empty();
            guards.push(new_guard);
        }

        let Some(representative) = new_representative else {
            if !labels_changed {
                return FamilyFold::Unchanged;
            }

            let term = family.representative.clone().into_label_or_type();
            return FamilyFold::Dirty { term, guards };
        };

        // decisions ignore lifetimes, so the same key keeps them
        if key_of(&representative, engine).await == *key {
            if !labels_changed {
                return FamilyFold::LifetimesOnly(representative);
            }

            FamilyFold::Dirty { term: representative.into_label_or_type(), guards }
        } else {
            // rekeyed: decide every label again
            let guards = guards
                .into_iter()
                .map(|guard| FoldedGuard {
                    decided: BTreeSet::new(),
                    changed: guard.decided.into_iter().chain(guard.changed).collect(),
                })
                .collect();

            FamilyFold::Dirty { term: representative.into_label_or_type(), guards }
        }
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
