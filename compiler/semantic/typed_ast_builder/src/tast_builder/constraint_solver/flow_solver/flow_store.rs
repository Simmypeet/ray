use rayc_arena::{ID, VecArena};
use rayc_hash::{FxHashMap, FxHashSet};
use rayc_solver::Solver;
use rayc_type::ty::inference::Inference;

use crate::tast_builder::constraint_solver::{
    flow_solver::{
        Flow, FlowConstraint, LowStore, Term, WaitingFlow, flow_store::work_queue::WorkQueue,
    },
    provenance::{CauseID, Provenance},
};

mod work_queue;

#[derive(Debug, Default)]
pub struct FlowStore {
    flows: VecArena<Flow>,
    by_variable: FxHashMap<Inference, Vec<ID<Flow>>>,
    queue: WorkQueue,

    // temporary buffer of FlowConstraints before being converted to `Flow` and added to `flows`.
    new: Vec<(FlowConstraint, CauseID)>,
}
impl FlowStore {
    pub(super) fn add_flow(&mut self, flow: FlowConstraint, cause_id: CauseID) {
        self.new.push((flow, cause_id));
    }

    pub(super) fn wake_affected_flows(&mut self, var: Inference) {
        for id in self.by_variable.get(&var).into_iter().flatten().copied() {
            let flow = &mut self.flows[id];
            flow.mark_stale();
            self.queue.push(id, flow);
        }
    }

    pub(super) fn get_mut(&mut self, id: ID<Flow>) -> &mut Flow { &mut self.flows[id] }

    pub(super) async fn schedule_added_flows(
        &mut self,
        provenance: &Provenance,
        solver: &Solver,
        low_store: &LowStore,
    ) {
        for (constraint, cause_id) in std::mem::take(&mut self.new) {
            let flow = Flow::new(constraint, cause_id, provenance, solver, low_store).await;
            let id = self.flows.insert(flow);
            let flow = &self.flows[id];

            Self::add_inference_variables(&mut self.by_variable, id, flow.inference_variables());
            self.queue.push(id, flow);
        }
    }

    fn add_inference_variables(
        by_variable: &mut FxHashMap<Inference, Vec<ID<Flow>>>,
        id: ID<Flow>,
        variables: impl IntoIterator<Item = Inference>,
    ) {
        for var in variables {
            let ids = by_variable.entry(var).or_default();
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
    }

    async fn try_refresh_flow(
        &mut self,
        id: ID<Flow>,
        provenance: &Provenance,
        solver: &Solver,
        low_store: &LowStore,
    ) {
        let flow = &mut self.flows[id];
        if !flow.is_stale() {
            return;
        }

        flow.refresh(provenance, solver, low_store).await;
        Self::add_inference_variables(&mut self.by_variable, id, flow.inference_variables());
    }

    /// Retires the flows still waiting, which are never stepped again.
    pub(super) fn retire_waiting(&mut self, waiting: &mut Vec<WaitingFlow>) {
        for (_, flow) in self.flows.iter_mut() {
            if flow.is_waiting() {
                waiting.push(flow.retire());
            }
        }
    }

    pub(super) async fn pop_next_flow(
        &mut self,
        provenance: &Provenance,
        solver: &Solver,
        low_store: &LowStore,
    ) -> Option<ID<Flow>> {
        let id = self.queue.pop()?;
        self.try_refresh_flow(id, provenance, solver, low_store).await;
        Some(id)
    }

    pub(super) fn on_low_grew(&mut self, var: Inference, terms: &[Term]) {
        for id in self.by_variable.get(&var).into_iter().flatten().copied() {
            let flow = &mut self.flows[id];

            if flow.buffer(var, terms) {
                self.queue.push(id, flow);
            }
        }
    }

    /// The row variables a waiting flow may still add to, or `residual`
    /// mentions, and those they flow into.
    pub(super) fn open_rows(&self, mut open: FxHashSet<Inference>) -> FxHashSet<Inference> {
        let live = || self.flows.items().filter(|flow| flow.is_active());

        for flow in live().filter(|flow| flow.is_waiting()) {
            open.extend(flow.sinks());
        }

        loop {
            let before = open.len();
            for flow in live() {
                if flow.sources().any(|source| open.contains(&source)) {
                    open.extend(flow.sinks());
                }
            }

            if open.len() == before {
                return open;
            }
        }
    }
}
