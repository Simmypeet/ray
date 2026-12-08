use qbice::storage::intern::Interned;
use rayc_lexical::tree::RelativeSpan;
use rayc_resolution::GenInferWithSpan;
use rayc_type::{
    constraint::ty_relate::TyRelate,
    trait_ref::TraitRef,
    ty::{
        InferenceConstraint, Ty, TyKind,
        inference::{GenInfer, Inference},
        lifetime::Lifetime,
    },
    variance::Variance,
};

use super::ConstraintSolver;
use crate::tast_builder::constraint_solver::{
    constraints::Constraint,
    provenance::{RootCauseOrigin, SubtypeConstraintOrigin, SubtypeSource},
    solve::PendingConstraint,
};

/// Collects obligations for one syntactic resolution before asynchronous
/// solving.
#[derive(Debug)]
pub struct ResolutionInference<'a> {
    solver: &'a mut ConstraintSolver,
    constraints: Vec<PendingConstraint>,
}

impl<'a> ResolutionInference<'a> {
    pub(in crate::tast_builder) const fn new(solver: &'a mut ConstraintSolver) -> Self {
        Self { solver, constraints: Vec::new() }
    }

    #[must_use]
    pub fn into_constraints(self) -> Vec<PendingConstraint> { self.constraints }
}

impl GenInferWithSpan for ResolutionInference<'_> {
    fn gen_infer(
        &mut self,
        kind: TyKind,
        constraint: InferenceConstraint,
        _span: RelativeSpan,
    ) -> Interned<Ty> {
        // the borrow checker re-infers lifetimes
        if kind == TyKind::Lifetime {
            return Ty::new_lifetime(Lifetime::Erased, self.solver.solver.engine());
        }

        let inference = self.solver.gen_infer(kind, constraint);
        self.solver.solver.engine().intern(Ty::Inference(inference))
    }

    fn gen_instance_infer(
        &mut self,
        expected_trait_ref: &TraitRef,
        span: RelativeSpan,
    ) -> Inference {
        let inference = self.solver.gen_infer(TyKind::Instance, InferenceConstraint::Any);
        let cause_id = self.solver.provenance.insert_root_cause(RootCauseOrigin::InstanceResolve {
            trait_ref: expected_trait_ref.clone(),
            span,
        });

        // The caller submits these obligations after releasing the resolver's borrow.
        self.constraints.push(
            PendingConstraint::builder()
                .constraint(Constraint::InstanceResolve {
                    instance: self.solver.solver.engine().intern(Ty::Inference(inference)),
                    trait_ref: expected_trait_ref.clone(),
                })
                .cause_id(cause_id)
                .build(),
        );
        inference
    }

    fn require_impl_self_type(
        &mut self,
        ty: Interned<Ty>,
        impl_self_ty: Interned<Ty>,
        span: RelativeSpan,
    ) {
        let subtype = TyRelate::new(ty, impl_self_ty, Variance::Covariant);
        let cause_id = self.solver.provenance.insert_root_cause(
            SubtypeConstraintOrigin::builder()
                .original_subtype(subtype.clone())
                .source(SubtypeSource::ImplSelfType)
                .span(span)
                .build(),
        );

        self.constraints.push(
            PendingConstraint::builder()
                .constraint(Constraint::TyRelate(subtype))
                .cause_id(cause_id)
                .build(),
        );
    }
}
