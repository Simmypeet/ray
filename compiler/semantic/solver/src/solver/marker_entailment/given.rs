use qbice::storage::intern::Interned;
use rayc_type::{
    constraint::{outlives::OutlivesConstraints, ty_relate::TyRelate},
    ty::{Ty, TyKind},
    where_clause::{MarkerPredicate, PredicateKind},
};

use crate::{
    Solver,
    solver::{TyRelatingEnvironment, Unsolved},
};

pub(super) enum Failed {
    Deferred,
    Concluded,
}

impl Solver {
    /// Matches `goal` against the givens, without binding any variables.
    pub(super) async fn match_marker_givens(
        &mut self,
        goal: &MarkerPredicate,
    ) -> Result<OutlivesConstraints, Failed> {
        let matching_givens = self
            .givens()
            .filter_map(PredicateKind::as_marker)
            .filter(|predicate| predicate.marker_id() == goal.marker_id())
            .map(|predicate| predicate.implementor().clone())
            // we have to collect here because matching below mutably borrows `self`, which prevents
            // us from using the iterator directly
            .collect::<Vec<_>>();

        for given in matching_givens {
            match self.match_marker_given(given, goal.implementor().clone()).await {
                Ok(outlives) => {
                    return Ok(outlives);
                }
                Err(Unsolved::Stuck) => {
                    return Err(Failed::Deferred);
                }
                Err(Unsolved::Conflicted) => {}
            }
        }

        Err(Failed::Concluded)
    }

    async fn match_marker_given(
        &mut self,
        given: Interned<Ty>,
        implementor: Interned<Ty>,
    ) -> Result<OutlivesConstraints, Unsolved> {
        let relation = TyRelate::new_invariant(given, implementor);
        let (subst, outlives) = self
            .try_exhaustive_solve(vec![relation], &TyRelatingEnvironment::Normal)
            .await?
            .into_parts();

        if subst.is_empty() {
            // FIXME: We'll no longer make marker entailment emit outlives
            // constraints.
            Ok(outlives)
        } else if subst.inference_mappings().any(|(var, _)| var.kind() != TyKind::Lifetime) {
            Err(Unsolved::Stuck)
        } else {
            Err(Unsolved::Conflicted)
        }
    }
}
