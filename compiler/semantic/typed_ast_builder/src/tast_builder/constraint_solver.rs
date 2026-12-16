use qbice::storage::intern::Interned;
use rayc_qbice::TrackedEngine;
use rayc_symbol::GlobalSymbolID;
use rayc_type::ty::{InferenceConstraint, Ty};
use rayc_typed_ast::capture_plan::CopyOracle;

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

/// Answers `Copy` queries under the substitution solved so far.
///
/// An undetermined numeric type is `Copy`, since it defaults to a numeric
/// primitive. Any other type which is not determined yet counts as not `Copy`.
impl CopyOracle for ConstraintSolver {
    async fn is_copy(&mut self, ty: &Interned<Ty>) -> bool {
        let ty = self.force_latest_head(ty).await;

        // any numeric type is `Copy`, even if it is undetermined.
        if let Ty::Inference(inference) = &*ty
            && inference.constraint() == InferenceConstraint::Numeric
        {
            return true;
        }

        self.is_type_copy(ty).await
    }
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
