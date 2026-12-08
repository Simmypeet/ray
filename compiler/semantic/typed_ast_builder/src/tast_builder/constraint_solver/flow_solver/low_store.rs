use qbice::storage::intern::Interned;
use rayc_hash::{FxHashMap, FxHashSet};
use rayc_qbice::TrackedEngine;
use rayc_type::ty::{
    Ty,
    effect_row::{EffectRow2, ErasedGenerator},
    inference::Inference,
};

use crate::tast_builder::constraint_solver::{flow_solver::Term, provenance::CauseID};

/// The least row of each row variable so far.
#[derive(Debug, Default)]
pub(super) struct LowStore {
    lows: FxHashMap<Inference, Interned<Ty>>,

    placements: FxHashMap<Inference /* the key is sink */, Vec<Placement>>,
}

/// A flow put an entry of this shape into a low, reading the lows of
/// `sources`.
#[derive(Debug)]
struct Placement {
    shape: ErasedGenerator,
    cause_id: CauseID,
    sources: Vec<Inference>,
}

impl LowStore {
    /// Adds `terms` to the low of `var`; returns whether it grew.
    pub(super) async fn grow(
        &mut self,
        var: Inference,
        terms: impl IntoIterator<Item = Term>,
        engine: &TrackedEngine,
    ) -> bool {
        let low = match self.lows.get(&var) {
            Some(low) => low.clone(),
            None => EffectRow2::new_effect_row([], engine).await,
        };

        let assert = |(label_or_ty, guard): Term| {
            assert!(!guard.contains_non_lifetime_inference(), "should be fixed");
            assert!(!label_or_ty.contains_non_lifetime_inference(), "should be fixed");
            (label_or_ty, guard)
        };

        let grown = EffectRow2::extend(&low, terms.into_iter().map(assert), engine).await;
        let changed = grown != low;

        self.lows.insert(var, grown);
        changed
    }

    pub(super) fn low(&self, var: Inference) -> Option<&Interned<Ty>> { self.lows.get(&var) }

    pub(super) fn record_placement(
        &mut self,
        sink: Inference,
        generator: ErasedGenerator,
        cause_id: CauseID,
        sources: Vec<Inference>,
    ) {
        let placement = Placement { shape: generator, cause_id, sources };
        self.placements.entry(sink).or_default().push(placement);
    }

    pub(super) fn placed_by(
        &self,
        shape: &ErasedGenerator,
        sources: Vec<Inference>,
    ) -> Vec<CauseID> {
        let mut visited = FxHashSet::default();
        let mut pending = sources;
        let mut causes = Vec::new();

        while let Some(var) = pending.pop() {
            if !visited.insert(var) {
                continue;
            }

            for placement in self.placements.get(&var).into_iter().flatten() {
                if placement.shape == *shape {
                    causes.push(placement.cause_id);
                    pending.extend(placement.sources.iter().copied());
                }
            }
        }

        causes
    }
}
