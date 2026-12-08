use qbice::storage::intern::Interned;
use rayc_hash::{FxHashMap, FxHashSet};
use rayc_qbice::TrackedEngine;
use rayc_type::{
    constraint::ty_relate::TyRelate,
    refined::LifetimeErasable,
    subst::Subst,
    ty::{
        Ty, TyKind,
        effect_row::{EffectLabel, EffectRow2, Guard, LabelOrType},
        inference::Inference,
    },
};

use crate::tast_builder::constraint_solver::{
    InferContext,
    flow_solver::{flow::Flow, flow_store::FlowStore, low_store::LowStore},
    provenance::CauseID,
};

mod flow;
mod flow_store;
mod low_store;
mod row;

/// A term of a row, as [`EffectRow2::extend`] takes it.
type Term = (LabelOrType, Guard);

/// `lesser` is performed under `handlers`, innermost first, where `greater`
/// is allowed.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FlowConstraint {
    lesser: Interned<Ty>,
    handlers: Vec<Interned<EffectLabel>>,
    greater: Interned<Ty>,
}

impl FlowConstraint {
    #[must_use]
    pub const fn new(
        lesser: Interned<Ty>,
        handlers: Vec<Interned<EffectLabel>>,
        greater: Interned<Ty>,
    ) -> Self {
        Self { lesser, handlers, greater }
    }

    /// The flow each way of `relate`, if it relates `EffectRow2` rows that
    /// still hold a non-lifetime inference variable: rows inside types have
    /// the same entries both ways.
    pub async fn of_row_equation(relate: &TyRelate, engine: &TrackedEngine) -> Option<[Self; 2]> {
        let (lesser, greater) = (relate.lesser(), relate.greater());
        let is_row = |ty: &Ty| match ty {
            Ty::EffectRow2(_) => true,
            Ty::Inference(inference) => inference.kind() == TyKind::EffectRow2,
            Ty::Application(_)
            | Ty::PolyVar(_)
            | Ty::SelfInstance(_)
            | Ty::EffectRow(_)
            | Ty::Lifetime(_) => false,
        };

        let is_equation = lesser != greater
            && (is_row(lesser) || is_row(greater))
            && (lesser.contains_non_lifetime_inference()
                || greater.contains_non_lifetime_inference())
            && lesser.kind_of(engine).await == TyKind::EffectRow2
            && greater.kind_of(engine).await == TyKind::EffectRow2;

        is_equation.then(|| {
            [
                Self::new(lesser.clone(), Vec::new(), greater.clone()),
                Self::new(greater.clone(), Vec::new(), lesser.clone()),
            ]
        })
    }
}

/// A flow left waiting when inference ended.
#[derive(Debug)]
pub struct WaitingFlow {
    pub cause_id: CauseID,

    /// What has flowed into the lesser row.
    pub lesser: Interned<Ty>,
    pub handlers: Vec<Interned<EffectLabel>>,
    pub greater: Interned<Ty>,
}

/// A flow that found entries with nowhere to go.
#[derive(Debug)]
pub struct NotAllowedFlow {
    cause_id: CauseID,

    /// The flows that carried those entries into the flow's lesser row.
    carried_by: Vec<CauseID>,
}

impl NotAllowedFlow {
    pub const fn cause_id(&self) -> CauseID { self.cause_id }

    pub fn carried_by(&self) -> impl Iterator<Item = CauseID> + '_ {
        self.carried_by.iter().copied()
    }
}

#[derive(Debug, Default)]
pub struct FlowSolver {
    low_store: LowStore,
    flow_store: FlowStore,

    /// The row variables that are not closed yet.
    rows: Vec<Inference>,

    /// The flows retired undecided, to be reported.
    waiting: Vec<WaitingFlow>,

    not_allowed: Vec<NotAllowedFlow>,
}

impl FlowSolver {
    pub fn add_flow(&mut self, constraint: FlowConstraint, cause_id: CauseID) {
        self.flow_store.add_flow(constraint, cause_id);
    }

    /// Records row variables to close once nothing can add to them.
    pub fn record_rows(&mut self, rows: impl IntoIterator<Item = Inference>) {
        self.rows.extend(rows.into_iter().filter(|row| row.kind() == TyKind::EffectRow2));
    }

    async fn schedule_added_flows(&mut self, infer_ctx: &InferContext) {
        self.flow_store.schedule_added_flows(infer_ctx, &self.low_store).await;
    }

    pub fn retire_waiting(&mut self) { self.flow_store.retire_waiting(&mut self.waiting); }

    /// Steps every flow that something it reads changed for, until none is
    /// left.
    pub async fn saturate(
        &mut self,
        bound: impl IntoIterator<Item = Inference>,
        infer_ctx: &InferContext,
    ) {
        for var in bound {
            self.flow_store.wake_affected_flows(var);
        }

        // schedule the flows added since the last "saturate" call
        self.schedule_added_flows(infer_ctx).await;

        while let Some(id) = self.flow_store.pop_next_flow(infer_ctx, &self.low_store).await {
            let flow = self.flow_store.get_mut(id);

            let outcome = flow.step(infer_ctx.engine()).await;
            let cause_id = flow.cause_id();
            let sources = flow.sources().collect::<Vec<_>>();

            if !outcome.not_allowed.is_empty() {
                let mut carried_by = Vec::new();
                for generator in &outcome.not_allowed {
                    let erased_generator = generator.erase_lifetime(infer_ctx.engine()).await;
                    carried_by.extend(self.low_store.placed_by(&erased_generator, sources.clone()));
                }

                self.not_allowed.push(NotAllowedFlow { cause_id, carried_by });
            }

            let mut growths = Vec::with_capacity(outcome.growths.len());
            for (var, entry) in outcome.growths {
                let erased_generator = entry.generator().erase_lifetime(infer_ctx.engine()).await;
                self.low_store.record_placement(var, erased_generator, cause_id, sources.clone());
                growths.push((var, entry.into_term()));
            }

            self.grow(growths, infer_ctx.engine()).await;
        }
    }

    /// The flows that found an entry with nowhere to go.
    pub fn not_allowed(&self) -> impl Iterator<Item = &NotAllowedFlow> + '_ {
        self.not_allowed.iter()
    }

    /// Binds every row variable that no waiting flow, nor a variable in
    /// `residual`, can still add to, to its low.
    pub async fn close(
        &mut self,
        residual: FxHashSet<Inference>,
        infer_ctx: &InferContext,
    ) -> Subst {
        let open = self.flow_store.open_rows(residual);
        // REVIEW: i think infer_ctx.is_bound should always be false. perhaps,
        // assert?
        self.close_rows(|row| !open.contains(row) && !infer_ctx.is_bound(*row), infer_ctx.engine())
            .await
    }

    /// Binds every row variable that isn't bound yet to its low.
    pub async fn close_all(&mut self, infer_ctx: &InferContext) -> Subst {
        self.close_rows(|row| !infer_ctx.is_bound(*row), infer_ctx.engine()).await
    }

    /// Takes the flows retired undecided.
    pub fn take_waiting(&mut self) -> Vec<WaitingFlow> { std::mem::take(&mut self.waiting) }

    async fn close_rows(
        &mut self,
        mut closes: impl FnMut(&Inference) -> bool,
        engine: &TrackedEngine,
    ) -> Subst {
        let mut subst = Subst::default();
        let mut kept = Vec::new();

        for row in std::mem::take(&mut self.rows) {
            if !closes(&row) {
                kept.push(row);
                continue;
            }

            let low = match self.low_store.low(row) {
                Some(low) => low.clone(),
                None => EffectRow2::new_effect_row([], engine).await,
            };
            subst.insert(row, low);
        }

        self.rows = kept;
        subst
    }

    async fn grow(&mut self, growths: Vec<(Inference, Term)>, engine: &TrackedEngine) {
        let mut grouped = FxHashMap::<Inference, Vec<Term>>::default();
        for (var, term) in growths {
            grouped.entry(var).or_default().push(term);
        }

        for (var, terms) in grouped {
            if !self.low_store.grow(var, terms.iter().cloned(), engine).await {
                continue;
            }

            self.flow_store.on_low_grew(var, &terms);
        }
    }
}
