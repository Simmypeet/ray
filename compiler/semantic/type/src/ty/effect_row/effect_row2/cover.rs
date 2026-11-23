use qbice::StableHash;
use rayc_qbice::TrackedEngine;

use crate::ty::effect_row::{Base, EffectLabel, compare::LabelComparison, effect_row2::EntryView};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash)]
pub enum Cover {
    Matched(Base),
    Captured(EffectLabel),
}

impl EntryView<'_> {
    async fn may_have(&self, erased_label: &EffectLabel, engine: &TrackedEngine) -> bool {
        if let Some(guard) = self.guard {
            // the guard of this entry, has explicitly forbidden the
            // `erased_label`, so it never may have it.
            if guard.labels.contains(erased_label) {
                return false;
            }
        }

        match self.base {
            Base::Label(effect_label) => {
                effect_label.compare(erased_label, engine).await != LabelComparison::Apart
            }

            // atom is opaque, so we have to overapproximate and say it may
            // have any label.
            Base::Atom(_) => true,
        }
    }

    async fn outright(
        wanted: &EntryView<'_>,
        greater: impl Iterator<Item = EntryView<'_>>,
        engine: &TrackedEngine,
    ) -> Option<Cover> {
        for greater_entry in greater {
            if !greater_entry.base.has_same_shape(wanted.base, engine).await {
                continue;
            }

            for greater_entry_guard in greater_entry.guard.into_iter().flat_map(|x| x.labels.iter())
            {
                // this label is removed in the greater side and `wanted` may
                // have it, so a part of `wanted` is not covered
                // by `greater`.
                if wanted.may_have(greater_entry_guard, engine).await {
                    // there can only be one "matching" base in a single row,
                    // so returning None here is safe.
                    return None;
                }
            }

            return Some(Cover::Matched(greater_entry.base.clone()));
        }

        None
    }
}
