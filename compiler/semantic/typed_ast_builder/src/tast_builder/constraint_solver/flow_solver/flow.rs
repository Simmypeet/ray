use qbice::storage::intern::Interned;
use rayc_hash::FxHashSet;
use rayc_qbice::TrackedEngine;
use rayc_solver::Solver;
use rayc_type::{
    refined::LifetimeErasable,
    ty::{
        Ty, TyKind,
        effect_row::{
            Comparison, Coverage, EffectLabel, EffectRow2, EntryView, ErasedLabel, Generator,
        },
        inference::Inference,
    },
};

use crate::tast_builder::constraint_solver::{
    flow_solver::{FlowConstraint, LowStore, Term, WaitingFlow, row::FlowRow},
    provenance::{CauseID, Provenance},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FlowStatus {
    Active(Active),

    /// Decided for good.
    Done,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Active {
    holds: bool,
    stale: bool,
}

/// What happens to one entry of the lesser row.
enum Decision {
    Settled,
    Unsettled,

    /// The entry goes to the low of the greater row's variable.
    Place(Inference, EntryView<'static>),

    /// The greater row can't have the entry.
    NotAllowed,
}

pub(super) struct StepOutcome {
    pub(super) growths: Vec<(Inference, EntryView<'static>)>,

    /// The entries with nowhere to go.
    pub(super) not_allowed: Vec<Generator>,
}

/// The labels a flow takes its lesser row past, innermost first.
#[derive(Debug)]
struct Handlers {
    labels: Vec<Interned<EffectLabel>>,
    erased: Vec<ErasedLabel>,
}

impl Handlers {
    /// `labels` under the latest substitution.
    async fn new(
        labels: &[Interned<EffectLabel>],
        provenance: &Provenance,
        solver: &Solver,
    ) -> Self {
        let mut latest = Vec::with_capacity(labels.len());
        let mut erased = Vec::with_capacity(labels.len());
        for label in labels {
            let label = provenance.latest(label, solver).await;
            erased.push((*label).erase_lifetime(solver.engine()).await);
            latest.push(label);
        }

        Self { labels: latest, erased }
    }
}

#[derive(Debug)]
pub(super) struct Flow {
    cause_id: CauseID,
    lesser: FlowRow,
    greater: FlowRow,
    handlers: Handlers,

    /// Entries of the lesser row whose decision stands.
    settled: FxHashSet<EntryView<'static>>,

    status: FlowStatus,
}

impl Flow {
    /// `constraint` under the latest substitution, with the lows so far.
    pub(super) async fn new(
        constraint: FlowConstraint,
        cause_id: CauseID,
        provenance: &Provenance,
        solver: &Solver,
        lows: &LowStore,
    ) -> Self {
        let FlowConstraint { lesser, handlers, greater } = constraint;
        Self {
            cause_id,
            lesser: FlowRow::new(&lesser, provenance, solver, lows).await,
            greater: FlowRow::new(&greater, provenance, solver, lows).await,
            handlers: Handlers::new(&handlers, provenance, solver).await,
            settled: FxHashSet::default(),

            // nothing is decided before its first step
            status: FlowStatus::Active(Active { holds: false, stale: false }),
        }
    }

    pub(super) const fn cause_id(&self) -> CauseID { self.cause_id }

    pub(super) const fn is_waiting(&self) -> bool {
        match self.status {
            FlowStatus::Active(active) => !active.holds,
            FlowStatus::Done => false,
        }
    }

    pub(super) const fn is_active(&self) -> bool {
        match self.status {
            FlowStatus::Active(_) => true,
            FlowStatus::Done => false,
        }
    }

    pub(super) const fn is_stale(&self) -> bool {
        match self.status {
            FlowStatus::Active(active) => active.stale,
            FlowStatus::Done => false,
        }
    }

    pub(super) const fn mark_stale(&mut self) {
        match &mut self.status {
            FlowStatus::Active(active) => active.stale = true,
            FlowStatus::Done => {}
        }
    }

    /// Takes the flow out of solving, as it's reported.
    pub(super) fn retire(&mut self) -> WaitingFlow {
        self.status = FlowStatus::Done;

        WaitingFlow {
            cause_id: self.cause_id,
            lesser: self.lesser.present().clone(),
            handlers: self.handlers.labels.clone(),
            greater: self.greater.current().clone(),
        }
    }

    /// The row variables of the lesser row.
    pub(super) fn sources(&self) -> impl Iterator<Item = Inference> + '_ { self.lesser.variables() }

    /// The row variables of the greater row.
    pub(super) fn sinks(&self) -> impl Iterator<Item = Inference> + '_ { self.greater.variables() }

    pub(super) fn buffer(&mut self, var: Inference, terms: &[Term]) -> bool {
        let lesser = self.lesser.buffer(var, terms);
        let greater = self.greater.buffer(var, terms);
        lesser || greater
    }

    /// Rebuilds the rows and handlers under the latest substitution.
    pub(super) async fn refresh(
        &mut self,
        provenance: &Provenance,
        solver: &Solver,
        lows: &LowStore,
    ) {
        self.lesser = FlowRow::new(self.lesser.current(), provenance, solver, lows).await;
        self.greater = FlowRow::new(self.greater.current(), provenance, solver, lows).await;
        self.handlers = Handlers::new(&self.handlers.labels, provenance, solver).await;

        match &mut self.status {
            FlowStatus::Active(active) => active.stale = false,
            FlowStatus::Done => {}
        }
    }

    /// The inference variables the flow mentions, lifetimes aside.
    pub(super) fn inference_variables(&self) -> impl Iterator<Item = Inference> + '_ {
        Ty::interned_recursive_iter(self.lesser.current())
            .chain(Ty::interned_recursive_iter(self.greater.current()))
            .chain(
                self.handlers
                    .labels
                    .iter()
                    .flat_map(|label| label.arguments().interned_iter())
                    .flat_map(Ty::interned_recursive_iter),
            )
            .filter_map(|ty| ty.as_inference().copied())
            .filter(|inference| inference.kind() != TyKind::Lifetime)
    }

    pub(super) async fn step(&mut self, engine: &TrackedEngine) -> StepOutcome {
        assert!(!self.is_stale(), "must refresh before stepping a stale flow");

        self.lesser.flush(engine).await;
        self.greater.flush(engine).await;

        let mut outcome = StepOutcome { growths: Vec::new(), not_allowed: Vec::new() };

        // the first version decides nothing until the greater row and the
        // handlers are known
        let handlers_undecided =
            self.handlers.erased.iter().any(|handler| handler.contains_non_lifetime_inference());

        if handlers_undecided || self.greater.is_undecided() {
            self.status = FlowStatus::Active(Active { holds: false, stale: false });
            return outcome;
        }

        let entries = EffectRow2::view_of(self.lesser.present())
            .filter(|entry| !self.settled.contains(entry))
            .map(EntryView::into_owned_entry_view)
            .collect::<Vec<_>>();

        let mut unsettled = false;
        for entry in entries {
            if entry.contains_non_lifetime_inference() {
                unsettled = true;
                continue;
            }

            match self.through_handlers(entry.clone(), engine).await {
                Decision::Settled => {}
                Decision::Unsettled => {
                    unsettled = true;
                    continue;
                }
                Decision::Place(var, rest) => outcome.growths.push((var, rest)),
                Decision::NotAllowed => {
                    // a row with an error was reported where the error is
                    if !entry.contains_error() {
                        outcome.not_allowed.push(entry.generator().clone());
                    }
                }
            }

            self.settled.insert(entry);
        }

        let flowing =
            self.lesser.variables().next().is_some() || self.greater.variables().next().is_some();

        self.status = if unsettled {
            FlowStatus::Active(Active { holds: false, stale: false })
        } else if flowing {
            FlowStatus::Active(Active { holds: true, stale: false })
        } else {
            FlowStatus::Done
        };

        outcome
    }

    /// Takes `entry` past the handlers, then into the greater row.
    async fn through_handlers(
        &self,
        mut entry: EntryView<'static>,
        engine: &TrackedEngine,
    ) -> Decision {
        for handler in &self.handlers.erased {
            if entry.has_exclusion_in_guard(handler) {
                continue;
            }

            if let Generator::Label(label) = entry.generator() {
                match label.compare(handler, engine).await {
                    Comparison::SameShape => return Decision::Settled,
                    Comparison::Apart => continue,
                    Comparison::Blocked => {}
                    Comparison::WaitForInference => return Decision::Unsettled,
                }
            }

            // the handler takes its part, the rest goes on
            entry.add_exclusion_without_deciding(handler.clone());
        }

        match entry.is_covered_by(self.greater.present(), engine).await {
            Coverage::Covered(_) => Decision::Settled,
            Coverage::NotCovered => self.place(entry, engine).await,
        }
    }

    /// Puts `entry`, which the greater row doesn't cover, into its row
    /// variable.
    async fn place(&self, rest: EntryView<'static>, engine: &TrackedEngine) -> Decision {
        let mut variables = self.greater.variables();
        let var = match (variables.next(), variables.next()) {
            (None, _) => return Decision::NotAllowed,
            (Some(var), None) => var,

            // either variable could take it: no least row
            (Some(_), Some(_)) => return Decision::Unsettled,
        };

        // `var - guard` can't hold what its guard excludes
        for guard in self.greater.guards_of(var) {
            let mut fits = true;
            for excluded in guard.exclusions() {
                fits &= !may_have(&rest, excluded, engine).await;
            }

            if fits {
                return Decision::Place(var, rest);
            }
        }

        Decision::NotAllowed
    }
}

/// Whether `entry` may have `label`.
async fn may_have(entry: &EntryView<'_>, label: &ErasedLabel, engine: &TrackedEngine) -> bool {
    if entry.has_exclusion_in_guard(label) {
        return false;
    }

    match entry.generator() {
        Generator::Label(own) => own.compare(label, engine).await != Comparison::Apart,
        Generator::Atom(_) => true,
    }
}
