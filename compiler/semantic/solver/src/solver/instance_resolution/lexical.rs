use qbice::storage::intern::Interned;
use rayc_type::{
    constraint::outlives::OutlivesConstraints, poly_var::get_enclosing_poly_var_maps,
    trait_ref::TraitRef, ty::Ty,
};

use super::InstanceResolutionError;
use crate::{Solver, explain::Leaf};

pub(super) enum LexicalResolution {
    NotFound,

    /// The requirement is the trait reference of a lexical dictionary, up to
    /// lifetimes, which produce `outlives` instead.
    Resolved {
        term: Interned<Ty>,
        outlives: OutlivesConstraints,
    },
}

/// Resolves the nearest exact lexical dictionary before global search begins.
pub(super) async fn resolve(
    solver: &mut Solver,
    required: &TraitRef,
) -> Result<LexicalResolution, InstanceResolutionError> {
    let lexical_scope = solver.engine().get_enclosing_poly_var_maps(solver.site()).await;
    let mut matching_scope = None;
    let mut candidates = Vec::new();

    // Compare candidates through the solver so lexical matching observes the
    // same reductions and visible predicates as every other resolution step.
    for (candidate_id, candidate) in lexical_scope.instances() {
        if matching_scope.is_some_and(|scope| scope != candidate_id.parent_id()) {
            break;
        }

        if let Some(outlives) = solver.relate_trait_refs_without_unify(candidate, required).await {
            matching_scope = Some(candidate_id.parent_id());
            candidates.push((candidate_id, outlives));
        }
    }

    match candidates.as_mut_slice() {
        [] => Ok(LexicalResolution::NotFound),
        [(candidate, outlives)] => Ok(LexicalResolution::Resolved {
            term: Ty::new_poly_var(*candidate, solver.engine()),
            outlives: std::mem::take(outlives),
        }),
        [_, _, ..] => {
            solver.record_instance(|recorder| {
                let givens = candidates.iter().map(|(candidate, _)| *candidate).collect();
                recorder.leaf(required, Leaf::AmbiguousLexical(givens));
            });
            Err(InstanceResolutionError::Failed)
        }
    }
}
