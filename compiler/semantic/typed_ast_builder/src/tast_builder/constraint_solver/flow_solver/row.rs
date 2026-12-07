use qbice::storage::intern::Interned;
use rayc_hash::FxHashMap;
use rayc_qbice::TrackedEngine;
use rayc_solver::Solver;
use rayc_type::ty::{
    Ty,
    effect_row::{EffectRow2, EntryView, ErasedLabel, Generator, Guard},
    inference::Inference,
};

use crate::tast_builder::constraint_solver::{
    flow_solver::{LowStore, Term},
    provenance::Provenance,
};

/// A row of effects under inference, with the `lows` so far
#[derive(Debug)]
pub(super) struct FlowRow {
    current: Interned<Ty>,

    /// Invariant: `present` always contains no effect inference variables
    present: Interned<Ty>,

    /// Growth of the lows that `present` doesn't have yet.
    pending: Vec<Term>,

    /// The guards of each row variable's entries in `current`.
    flexible: FxHashMap<Inference, Vec<Guard>>,
}

impl FlowRow {
    /// `row` under the latest substitution, with the lows so far.
    pub(super) async fn new(
        row: &Interned<Ty>,
        provenance: &Provenance,
        solver: &Solver,
        lows: &LowStore,
    ) -> Self {
        let current = provenance.latest(row, solver).await;
        let mut flexible = FxHashMap::<_, Vec<_>>::default();
        let mut terms = Vec::new();

        for entry in EffectRow2::view_of(&current) {
            let Some(var) = entry.generator().as_inference_variable() else {
                terms.push(entry.into_term());
                continue;
            };

            let guard = entry.into_guard();
            if let Some(low) = lows.low(var) {
                terms.extend(EffectRow2::view_of(low).map(|low_entry| minus(low_entry, &guard)));
            }
            flexible.entry(var).or_default().push(guard);
        }

        let present = EffectRow2::new_effect_row(terms, solver.engine()).await;
        Self { current, present, pending: Vec::new(), flexible }
    }

    pub(super) const fn current(&self) -> &Interned<Ty> { &self.current }

    pub(super) const fn present(&self) -> &Interned<Ty> { &self.present }

    /// Buffers growth of the low of `var`; returns whether this row has it.
    pub(super) fn buffer(&mut self, var: Inference, terms: &[Term]) -> bool {
        let Some(guards) = self.flexible.get(&var) else { return false };

        for guard in guards {
            for (generator, own) in terms {
                let mut own = own.clone();
                own.extend(guard.exclusions().cloned());
                self.pending.push((generator.clone(), own));
            }
        }

        true
    }

    pub(super) async fn flush(&mut self, engine: &TrackedEngine) {
        if self.pending.is_empty() {
            return;
        }

        let pending = std::mem::take(&mut self.pending);
        self.present = EffectRow2::extend(&self.present, pending, engine).await;
    }

    /// The row variables of `current`.
    pub(super) fn variables(&self) -> impl Iterator<Item = Inference> + '_ {
        self.flexible.keys().copied()
    }

    pub(super) fn guards_of(&self, var: Inference) -> impl Iterator<Item = &Guard> {
        self.flexible.get(&var).into_iter().flatten()
    }

    /// Whether a part of `current` other than its row variables may still
    /// change under inference.
    pub(super) fn is_undecided(&self) -> bool {
        EffectRow2::view_of(&self.current).any(|entry| {
            if entry.generator().as_inference_variable().is_some() {
                entry.exclusions().into_iter().any(|label| label.contains_non_lifetime_inference())
            } else {
                entry.contains_non_lifetime_inference()
            }
        })
    }

    /// The labels `present` has outright, with no guard.
    pub(super) async fn outright_labels(&self, engine: &TrackedEngine) -> Vec<ErasedLabel> {
        let mut labels = Vec::new();
        for entry in EffectRow2::view_of(&self.present) {
            if let Generator::Label(label) = entry.generator()
                && entry.exclusions().into_iter().next().is_none()
            {
                labels.push(
                    rayc_type::refined::LifetimeErasable::erase_lifetime(label, engine).await,
                );
            }
        }

        labels
    }
}

/// `entry` with `guard` excluded too.
fn minus(entry: EntryView<'_>, guard: &Guard) -> Term {
    let (generator, mut own) = entry.into_term();
    own.extend(guard.exclusions().cloned());
    (generator, own)
}
