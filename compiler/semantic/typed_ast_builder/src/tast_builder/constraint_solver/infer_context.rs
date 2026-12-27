use std::any::Any;

use qbice::storage::intern::Interned;
use rayc_lexical::tree::RelativeSpan;
use rayc_qbice::TrackedEngine;
use rayc_solver::{
    LifetimeMode, Solver,
    explain::{LinearityRequiredBy, ProofFailure, UnsatisfiedLinearEffect, UnsatisfiedPredicate},
    inference_generator::{CountingInferenceGenerator, InferenceGenerator},
    solver::{
        CoroutineSavedLocalsVisibility, InstanceResolutionError, InstanceResolutionResult,
        LinearEffectEntailment, MarkerEntailment,
    },
    ty_relate::{Entailment, Error, Step},
};
use rayc_symbol::{
    GlobalSymbolID,
    core_item::{CoreItem, get_core_item},
};
use rayc_type::{
    constraint::{instance_trait_ref::InstanceTraitRef, ty_relate::TyRelate},
    subst::{MutSubstitutable, Subst, Substitutable},
    trait_ref::TraitRef,
    ty::{
        InferenceConstraint, Ty, TyKind,
        inference::{GenInfer, Inference},
    },
    where_clause::{AgreementPredicate, LinearEffectPredicate, MarkerPredicate, PredicateKind},
};
use rayc_typed_ast::capture_plan2;

use crate::tast_builder::{TAstBuilder, constraint_solver::ConstraintSolver};

#[derive(Debug, Default)]
struct RecordingInferenceGenerator {
    counter: CountingInferenceGenerator,
    numerics: Vec<Inference>,
    effect_rows: Vec<Inference>,
}

impl RecordingInferenceGenerator {
    fn take_numerics(&mut self) -> Vec<Inference> { std::mem::take(&mut self.numerics) }

    fn take_effect_rows(&mut self) -> Vec<Inference> { std::mem::take(&mut self.effect_rows) }
}

impl InferenceGenerator for RecordingInferenceGenerator {
    fn generate(&mut self, kind: TyKind, constraint: InferenceConstraint) -> Inference {
        debug_assert_ne!(kind, TyKind::Lifetime, "type inference erases lifetimes");

        let inference = self.counter.generate(kind, constraint);
        if kind == TyKind::Star && constraint == InferenceConstraint::Numeric {
            self.numerics.push(inference);
        }
        if kind.is_effect_row() {
            self.effect_rows.push(inference);
        }
        inference
    }

    fn as_any(&self) -> &dyn Any { self }

    fn as_any_mut(&mut self) -> &mut dyn Any { self }
}

#[derive(Debug)]
pub(super) struct InferContext {
    solver: Solver,
    subst: Subst,
    bound: Vec<Inference>,
}

impl InferContext {
    pub(super) const fn engine(&self) -> &TrackedEngine { self.solver.engine() }

    pub(super) fn is_bound(&self, inference: Inference) -> bool {
        self.subst.has_inference_variable(&inference)
    }

    pub(super) async fn new(engine: TrackedEngine, site: GlobalSymbolID) -> Self {
        Self {
            solver: Solver::builder()
                .engine(engine)
                .site(site)
                .inference_generator(Box::new(RecordingInferenceGenerator::default()))
                .coroutine_visiblity(CoroutineSavedLocalsVisibility::Deferred)
                .lifetime_mode(LifetimeMode::Erased)
                .build()
                .await,
            subst: Subst::default(),
            bound: Vec::new(),
        }
    }

    /// `value` under the substitution so far, normalized.
    pub(super) async fn latest<T>(&self, value: &T) -> T
    where
        T: Substitutable + Clone + PartialEq + Send + Sync,
    {
        let value = value.apply_subst_or_clone(&self.subst, self.solver.engine()).await;
        self.solver.normalize(&value).await
    }

    pub(super) async fn try_latest<T>(&self, value: &T) -> Option<T>
    where
        T: Substitutable + Clone + PartialEq + Send + Sync,
    {
        let new = value.apply_subst(&self.subst, self.solver.engine()).await;

        match new {
            Some(new) => Some(self.solver.try_normalize(&new).await.unwrap_or(new)),
            None => self.solver.try_normalize(value).await,
        }
    }

    pub(super) fn into_subst(self) -> Subst { self.subst }

    pub(super) async fn resolve_instance(
        &mut self,
        trait_ref: TraitRef,
    ) -> InstanceResolutionResult {
        self.solver.resolve_instance(trait_ref).await
    }
}

impl GenInfer for InferContext {
    fn gen_infer(&mut self, kind: TyKind, constraint: InferenceConstraint) -> Inference {
        self.solver.gen_infer(kind, constraint)
    }
}

impl GenInfer for ConstraintSolver {
    fn gen_infer(&mut self, kind: TyKind, constraint: InferenceConstraint) -> Inference {
        self.infer_ctx.gen_infer(kind, constraint)
    }
}

impl GenInfer for TAstBuilder {
    fn gen_infer(&mut self, kind: TyKind, constraint: InferenceConstraint) -> Inference {
        self.constraint_solver.gen_infer(kind, constraint)
    }
}

impl ConstraintSolver {
    pub(super) async fn explain_instance(
        &mut self,
        trait_ref: TraitRef,
        error: &InstanceResolutionError,
    ) -> Option<ProofFailure> {
        self.infer_ctx.solver.explain_instance(trait_ref, error).await
    }

    pub(super) const fn engine(&self) -> &TrackedEngine { self.infer_ctx.engine() }

    pub(super) fn take_bound(&mut self) -> Vec<Inference> {
        std::mem::take(&mut self.infer_ctx.bound)
    }

    pub(super) async fn explain_unsatisfied_predicate(
        &mut self,
        predicate: PredicateKind,
        symbol_id: GlobalSymbolID,
        span: RelativeSpan,
    ) -> UnsatisfiedPredicate {
        self.infer_ctx.solver.explain_unsatisfied_predicate(predicate, symbol_id, span).await
    }

    pub(super) async fn explain_linear_effect(
        &self,
        predicate: LinearEffectPredicate,
        required_by: LinearityRequiredBy,
        span: RelativeSpan,
    ) -> Option<UnsatisfiedLinearEffect> {
        self.infer_ctx.solver.explain_linear_effect(predicate, required_by, span).await
    }

    pub(super) async fn is_type_copy(&mut self, ty: Interned<Ty>) -> bool {
        let copy = self.infer_ctx.solver.engine().get_core_item(CoreItem::Copy).await;
        self.infer_ctx.solver.entails_marker_predicate(MarkerPredicate::new(copy, ty)).await.holds()
    }

    /// Takes every numeric literal inference generated for this definition so
    /// far.
    pub(super) fn take_recorded_numeric_inferences(&mut self) -> Vec<Inference> {
        self.recorded_mut().take_numerics()
    }

    /// Takes every effect row generated for this definition so far, including
    /// those the solver created internally.
    pub(super) fn take_recorded_effect_row_inferences(&mut self) -> Vec<Inference> {
        self.recorded_mut().take_effect_rows()
    }

    fn recorded_mut(&mut self) -> &mut RecordingInferenceGenerator {
        self.infer_ctx
            .solver
            .inference_generator_mut()
            .as_any_mut()
            .downcast_mut::<RecordingInferenceGenerator>()
            .expect("the constraint solver installs a recording inference generator")
    }

    /// Returns whether any inference was defaulted.
    pub(super) async fn default_unbound_inferences(
        &mut self,
        inferences: impl IntoIterator<Item = Inference>,
        default: &Interned<Ty>,
    ) -> bool {
        let mut defaults = Subst::default();
        for inference in inferences {
            // can we do this without interning?
            let latest = self.latest(&self.engine().intern(Ty::Inference(inference))).await;

            if let Ty::Inference(infer) = &*latest {
                defaults.insert(*infer, default.clone());
            }
        }

        let defaulted = !defaults.is_empty();
        self.compose_subst(&defaults).await;
        defaulted
    }
}

impl ConstraintSolver {
    pub(super) async fn latest<T>(&self, value: &T) -> T
    where
        T: Substitutable + Clone + PartialEq + Send + Sync,
    {
        self.infer_ctx.latest(value).await
    }

    pub(super) async fn try_latest<T>(&self, value: &T) -> Option<T>
    where
        T: Substitutable + Clone + PartialEq + Send + Sync,
    {
        self.infer_ctx.try_latest(value).await
    }

    pub(super) async fn latest_type(&self, ty: &Interned<Ty>) -> Interned<Ty> {
        self.infer_ctx.latest(ty).await
    }

    pub(super) async fn agreement_holds(&self, predicate: &AgreementPredicate) -> bool {
        self.infer_ctx.solver.agreement_outlives(predicate).await.is_some()
    }

    pub(super) async fn entails_linear_effect(
        &self,
        predicate: &LinearEffectPredicate,
    ) -> LinearEffectEntailment {
        self.infer_ctx.solver.entails_linear_effect(predicate).await
    }

    pub(super) async fn entails_marker_predicate(
        &mut self,
        predicate: MarkerPredicate,
    ) -> MarkerEntailment {
        self.infer_ctx.solver.entails_marker_predicate(predicate).await
    }

    pub(super) async fn entails_instance_trait_ref(
        &mut self,
        check: &InstanceTraitRef,
    ) -> Result<Step, Error> {
        self.infer_ctx.solver.entail_instance_trait_ref(check).await
    }

    pub(super) async fn entail_ty_relate(
        &mut self,
        ty_relate: &TyRelate,
    ) -> Result<Entailment, Error> {
        self.infer_ctx.solver.entail_ty_relate(ty_relate).await
    }

    pub(super) async fn compose_subst(&mut self, subst: &Subst) {
        self.infer_ctx.bound.extend(subst.inference_mappings().map(|(inference, _)| inference));
        self.infer_ctx.subst.compose(subst, self.infer_ctx.solver.engine()).await;
    }

    pub(in crate::tast_builder) async fn apply_mut_subst<T: MutSubstitutable>(
        &self,
        value: &mut T,
    ) {
        value.apply_mut_subst(&self.infer_ctx.subst, self.infer_ctx.solver.engine()).await;
    }
}

impl TAstBuilder {
    pub(crate) async fn latest_type(&self, ty: &Interned<Ty>) -> Interned<Ty> {
        self.constraint_solver.latest_type(ty).await
    }
}

impl capture_plan2::CopyOracle for ConstraintSolver {
    async fn is_copy(&mut self, ty: &Interned<Ty>) -> Option<bool> {
        let ty = self.latest_type(ty).await;
        let copy_marker = self.engine().get_core_item(CoreItem::Copy).await;
        let marker_predicate = MarkerPredicate::new(copy_marker, ty);
        let contains_non_lifetime =
            marker_predicate.implementor().contains_non_lifetime_inference();

        match self.entails_marker_predicate(marker_predicate).await {
            MarkerEntailment::Holds(_) => Some(true),
            MarkerEntailment::Deferred => Some(false),
            MarkerEntailment::Fails(_) => {
                if contains_non_lifetime {
                    None
                } else {
                    Some(false)
                }
            }
        }
    }
}
