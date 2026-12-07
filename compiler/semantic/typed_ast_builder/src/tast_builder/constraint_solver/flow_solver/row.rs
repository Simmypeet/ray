use qbice::storage::intern::Interned;
use rayc_solver::Solver;
use rayc_type::ty::{
    Ty,
    effect_row::{AtomState, EffectRow2, Generator, Guard, LabelOrType},
    inference::Inference,
};

type EffectTerm = (LabelOrType, Guard);
type EffectRow = Interned<Ty>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct MutableRow {
    pending: Vec<EffectTerm>,
    materialized: EffectRow,
}

impl MutableRow {
    pub(super) async fn materialize(&mut self, solver: &mut Solver) {
        let pending = std::mem::take(&mut self.pending);
        let new_row = EffectRow2::extend(&self.materialized, pending, solver.engine()).await;
        self.materialized = solver.normalize(&new_row).await;
    }

    pub(super) fn row(&self) -> &EffectRow {
        assert_eq!(self.pending.len(), 0, "row must be materialized before accessing");
        &self.materialized
    }
}

pub(super) struct FlowingRow {
    as_written: EffectRow,
    present: MutableRow,
}

impl FlowingRow {
    pub(super) async fn flush(&mut self, solver: &mut Solver) {
        self.as_written = solver.normalize(&self.as_written).await;
        self.present.materialize(solver).await;
    }

    pub(super) fn present(&self) -> &EffectRow { self.present.row() }

    /// The row is stable if the `present` row doesn't have any inference
    pub(super) fn is_stable(&self) -> bool { !self.present.row().contains_non_lifetime_inference() }

    pub(super) fn sole_infer_variable(&self) -> Option<(Inference, Guard)> {
        let mut cand = None;

        for entry in EffectRow2::view_of(self.present.row()) {
            let Generator::Atom(atom) = entry.generator() else {
                continue;
            };

            let Some(infer) = atom.as_ty().as_inference() else {
                continue;
            };

            match &cand {
                Some(_) => return None,
                None => cand = Some((*infer, entry.into_guard())),
            }
        }

        cand
    }

    pub(super) fn has_stuck_atoms(&self) -> bool {
        EffectRow2::view_of(&self.as_written).any(|x| match x.generator() {
            Generator::Label(_) => false,
            Generator::Atom(effect_atom) => {
                matches!(effect_atom.get_atom_state(), AtomState::Stuck)
            }
        })
    }
}
