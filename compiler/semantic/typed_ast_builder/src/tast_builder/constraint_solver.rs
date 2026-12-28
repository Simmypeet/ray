use rayc_qbice::TrackedEngine;
use rayc_symbol::GlobalSymbolID;

use crate::tast_builder::constraint_solver::{
    flow_solver::FlowSolver,
    implicit_instance::ImplicitInstances,
    infer_context::InferContext,
    provenance::{CauseID, Provenance},
    solve::ConstraintSet,
};

mod constraints;
mod diagnostics;
mod flow_solver;
mod implicit_instance;
mod infer_context;
mod provenance;
mod resolution_inference;
mod solve;

// re-exports
pub use provenance::{EffectFlowSource, SubtypeSource};
pub use resolution_inference::ResolutionInference;
pub use solve::ConstraintError;

#[derive(Debug)]
pub struct ConstraintSolver {
    provenance: Provenance,
    constraint_set: ConstraintSet,
    infer_ctx: InferContext,
    flow_solver: FlowSolver,
    implicit_instances: ImplicitInstances,
}

impl ConstraintSolver {
    pub async fn new(engine: TrackedEngine, site: GlobalSymbolID) -> Self {
        Self {
            provenance: Provenance::new(),
            constraint_set: ConstraintSet::new(),
            flow_solver: FlowSolver::default(),
            implicit_instances: ImplicitInstances::default(),
            infer_ctx: InferContext::new(engine, site).await,
        }
    }
}
