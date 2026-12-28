use bon::Builder;
use qbice::storage::intern::Interned;
use rayc_hash::FxHashSet;
use rayc_qbice::TrackedEngine;
use rayc_semantic_element::coroutine_marker::CoroutineMarker;
use rayc_solver::{
    solver::{InstanceResolutionError, LinearEffectEntailment, MarkerEntailment},
    ty_relate::{self, DerivedConstraint, Step},
};
use rayc_type::{
    constraint::{instance_trait_ref::InstanceTraitRef, ty_relate::TyRelate},
    fold::{TyFoldable, TyFolder},
    subst::Subst,
    ty::{
        InferenceConstraint, Ty, TyKind,
        inference::{GenInfer, Inference},
    },
    where_clause::{AgreementPredicate, LinearEffectPredicate, MarkerPredicate},
};
use rayc_typed_ast::{capture_plan::CapturePlanBuilder, typed_function::TypedFunctionID};

use super::{CauseID, ConstraintSolver};
use crate::tast_builder::{
    TAstBuilder,
    constraint_solver::{constraints::Constraint, flow_solver::FlowConstraint},
};

#[derive(Debug)]
pub struct ConstraintSet {
    residual_constraints: Vec<PendingConstraint>,
    errored_constraints: Vec<(ConstraintError, CauseID)>,
    coroutine_markers: Vec<CoroutineMarker>,
}

impl ConstraintSet {
    pub const fn new() -> Self {
        Self {
            residual_constraints: Vec::new(),
            errored_constraints: Vec::new(),
            coroutine_markers: Vec::new(),
        }
    }

    pub(super) fn failed_causes(&self) -> impl Iterator<Item = CauseID> + '_ {
        self.errored_constraints
            .iter()
            .map(|(_, cause_id)| *cause_id)
            .chain(self.residual_constraints.iter().map(PendingConstraint::cause_id))
    }
}

#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, qbice::StableHash, qbice::Encode, qbice::Decode,
)]
pub enum ConstraintError {
    TyRelate(ty_relate::Error),
    InstanceResolve(InstanceResolutionError),

    /// A predicate that no later binding can prove.
    Unsatisfied,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Builder)]
pub struct PendingConstraint {
    constraint: Constraint,
    cause_id: CauseID,
}

impl TyFoldable for PendingConstraint {
    async fn fold_with(&self, folder: &mut impl TyFolder, engine: &TrackedEngine) -> Option<Self> {
        self.constraint
            .fold_with(folder, engine)
            .await
            .map(|constraint| Self { constraint, cause_id: self.cause_id })
    }
}

impl PendingConstraint {
    pub const fn cause_id(&self) -> CauseID { self.cause_id }

    pub const fn constraint(&self) -> &Constraint { &self.constraint }

    pub fn interned_recursive_iter(&self) -> impl Iterator<Item = &Interned<Ty>> {
        self.constraint.interned_recursive_iter()
    }
}

impl ConstraintSolver {
    pub(super) async fn push_constraint(&mut self, constr: PendingConstraint) {
        self.push_constraints(vec![constr]).await;
    }

    /// Registers what solving `parent` derived.
    fn register_derived_constraint(
        &mut self,
        parent_cause: CauseID,
        derived_constraint: DerivedConstraint,
    ) -> PendingConstraint {
        let cause_id = self.insert_derivation_cause(derived_constraint.rule, parent_cause);
        PendingConstraint {
            constraint: Constraint::TyRelate(derived_constraint.ty_relate),
            cause_id,
        }
    }

    pub(in crate::tast_builder) async fn push_constraints(
        &mut self,
        mut queued: Vec<PendingConstraint>,
    ) {
        // make sure the new constraints are updated with the latest
        // substitution before we start processing them
        for queued in &mut queued {
            *queued = self.latest(queued).await;
        }

        while let Some(pending_constraint) = queued.pop() {
            match pending_constraint.constraint {
                Constraint::InstanceTraitRef(check) => {
                    self.step_instance_trait_ref(check, pending_constraint.cause_id, &mut queued)
                        .await;
                }
                Constraint::MarkerPredicate(predicate) => {
                    self.entail_marker_predicate(predicate, pending_constraint.cause_id).await;
                }
                Constraint::AgreementPredicate(predicate) => {
                    self.entail_agreement_predicate(predicate, pending_constraint.cause_id).await;
                }
                Constraint::LinearEffectPredicate(predicate) => {
                    self.entail_linear_effect_predicate(predicate, pending_constraint.cause_id)
                        .await;
                }
                Constraint::TyRelate(ty_relate) => {
                    self.entail_relate(ty_relate, pending_constraint.cause_id, &mut queued).await;
                }
            }
        }
    }

    async fn entail_marker_predicate(&mut self, predicate: MarkerPredicate, cause_id: CauseID) {
        match self.entails_marker_predicate(predicate.clone()).await {
            MarkerEntailment::Fails(_) => {
                self.push_errored_constraint(ConstraintError::Unsatisfied, cause_id);
            }

            MarkerEntailment::Deferred => {
                self.constraint_set.residual_constraints.push(PendingConstraint {
                    constraint: Constraint::MarkerPredicate(predicate),
                    cause_id,
                });
            }

            MarkerEntailment::CoroutineHidden => {
                let predicate_obligation = self.get_predicate_obligation_from_cause_id(cause_id);
                self.constraint_set.coroutine_markers.push(CoroutineMarker::new(
                    predicate.clone(),
                    predicate_obligation.span(),
                    predicate_obligation.symbol_id(),
                ));
            }

            MarkerEntailment::Holds(_) => {}
        }
    }

    async fn entail_agreement_predicate(
        &mut self,
        predicate: AgreementPredicate,
        cause_id: CauseID,
    ) {
        if predicate.contains_error() {
            return;
        }

        if predicate.contains_non_lifetime_inference() || !self.agreement_holds(&predicate).await {
            self.push_unproved_constraint(
                Constraint::AgreementPredicate(predicate),
                ConstraintError::Unsatisfied,
                cause_id,
            );
        }
    }

    async fn entail_linear_effect_predicate(
        &mut self,
        predicate: LinearEffectPredicate,
        cause_id: CauseID,
    ) {
        if predicate.effect().contains_error() {
            return;
        }

        match self.entails_linear_effect(&predicate).await {
            LinearEffectEntailment::Holds(_) => {}

            // retried once a binding or a closed row changes it
            LinearEffectEntailment::Deferred => {
                self.constraint_set.residual_constraints.push(PendingConstraint {
                    constraint: Constraint::LinearEffectPredicate(predicate),
                    cause_id,
                });
            }

            LinearEffectEntailment::Fails(_) => {
                self.push_errored_constraint(ConstraintError::Unsatisfied, cause_id);
            }
        }
    }

    /// Keeps `constraint` to retry while a later binding may prove it, or
    /// fails it with `error`.
    fn push_unproved_constraint(
        &mut self,
        constraint: Constraint,
        error: ConstraintError,
        cause_id: CauseID,
    ) {
        if constraint.contains_non_lifetime_inference() {
            self.constraint_set
                .residual_constraints
                .push(PendingConstraint { constraint, cause_id });
        } else {
            self.push_errored_constraint(error, cause_id);
        }
    }

    pub(super) fn push_errored_constraint(&mut self, error: ConstraintError, cause_id: CauseID) {
        self.constraint_set.errored_constraints.push((error, cause_id));
    }

    async fn step_instance_trait_ref(
        &mut self,
        check: InstanceTraitRef,
        cause_id: CauseID,
        queued: &mut Vec<PendingConstraint>,
    ) {
        let step = self.entails_instance_trait_ref(&check).await;
        let constraint = Constraint::InstanceTraitRef(check);
        match step {
            Ok(Step::Derived(derived)) => {
                queued.extend(
                    derived
                        .into_iter()
                        .map(|derived| self.register_derived_constraint(cause_id, derived)),
                );
            }
            Ok(Step::NoProgress) => {
                self.constraint_set
                    .residual_constraints
                    .push(PendingConstraint { constraint, cause_id });
            }
            Err(error) => self.push_errored_constraint(ConstraintError::TyRelate(error), cause_id),
            Ok(Step::Subst(_) | Step::Generalized { .. }) => {
                unreachable!("trait checks only derive type relations")
            }
        }
    }

    async fn entail_relate(
        &mut self,
        ty_relate: TyRelate,
        cause_id: CauseID,
        queued: &mut Vec<PendingConstraint>,
    ) {
        // rows that still hold inference variables are never unified
        if let Some(flows) = FlowConstraint::of_row_equation(&ty_relate, self.engine()).await {
            for flow in flows {
                self.flow_solver.add_flow(flow, cause_id);
            }
            return;
        }

        let step = self.entail_ty_relate(&ty_relate).await;
        self.apply_relate_step(step, Constraint::TyRelate(ty_relate), cause_id, queued).await;
    }

    /// Carries out the `step` taken towards the relation `constraint`.
    async fn apply_relate_step(
        &mut self,
        step: Result<ty_relate::Entailment, ty_relate::Error>,
        constraint: Constraint,
        cause_id: CauseID,
        queued: &mut Vec<PendingConstraint>,
    ) {
        // Type inference ignores lifetimes, so the outlives constraints of the
        // step are dropped; the borrow checker re-infers them on the IR.
        match step.map(|entailment| entailment.into_parts().0) {
            Ok(Step::Derived(derived)) => {
                queued.extend(
                    derived.into_iter().map(|x| self.register_derived_constraint(cause_id, x)),
                );
            }

            Ok(Step::Subst(subst)) => self.apply_step_subst(&subst, queued).await,

            Ok(Step::Generalized { subst, derived }) => {
                self.apply_step_subst(&subst, queued).await;
                queued.extend(
                    derived.into_iter().map(|x| self.register_derived_constraint(cause_id, x)),
                );
            }

            // The relation was normalized, so only a binding can change it.
            Ok(Step::NoProgress) => self.push_unproved_constraint(
                constraint,
                ConstraintError::TyRelate(ty_relate::Error::Conflicted),
                cause_id,
            ),

            Err(err) => self.push_errored_constraint(ConstraintError::TyRelate(err), cause_id),
        }
    }

    /// Composes a substitution a constraint produced and applies it to every
    /// pending constraint.
    async fn apply_step_subst(&mut self, subst: &Subst, queued: &mut Vec<PendingConstraint>) {
        self.compose_subst(subst).await;
        self.move_constraints_from_residual(queued).await;

        for queued_constraint in queued {
            if let Some(new_constraint) = self.try_latest(queued_constraint).await {
                *queued_constraint = new_constraint;
            }
        }
    }

    async fn move_constraints_from_residual(&mut self, queued: &mut Vec<PendingConstraint>) {
        let mut i = 0;

        while i < self.constraint_set.residual_constraints.len() {
            let new_constraint =
                self.try_latest(&self.constraint_set.residual_constraints[i]).await;

            match new_constraint {
                Some(new_constraint) => {
                    queued.push(new_constraint);
                    self.constraint_set.residual_constraints.remove(i);
                }

                None => {
                    i += 1;
                }
            }
        }

        self.try_take_instance_trait_ref_check(queued).await;
    }

    async fn bindable_inferences(&self) -> FxHashSet<Inference> {
        let mut inferences = FxHashSet::default();
        for pending in &self.constraint_set.residual_constraints {
            let constraint = self.latest(pending.constraint()).await;

            inferences.extend(
                constraint.bindable_recursive_iter().filter_map(|ty| ty.as_inference()).copied(),
            );
        }
        inferences
    }

    /// Solves the flows, and returns whether it closed any row.
    async fn solve_flows(&mut self) -> bool {
        let mut closed_any = false;
        loop {
            self.saturate_flows().await;

            // a residual may still bind a row
            let residual = self
                .bindable_inferences()
                .await
                .into_iter()
                .filter(|inference| inference.kind() == TyKind::EffectRow)
                .collect();

            let closed = self.flow_solver.close(residual, &self.infer_ctx).await;
            if closed.is_empty() {
                return closed_any;
            }
            closed_any = true;

            self.compose_subst(&closed).await;
            self.retry_residual_constraints().await;
        }
    }

    /// Takes the flows that still wait, to be reported, then closes every row
    /// left. Returns whether it closed any.
    async fn close_remaining_rows(&mut self) -> bool {
        let mut closed_any = false;
        loop {
            self.flow_solver.retire_waiting();
            let closed = self.flow_solver.close_all(&self.infer_ctx).await;

            if closed.is_empty() {
                return closed_any;
            }
            closed_any = true;

            self.compose_subst(&closed).await;
            self.retry_residual_constraints().await;
            self.saturate_flows().await;
        }
    }

    async fn retry_residual_constraints(&mut self) {
        let mut queued = Vec::new();
        self.move_constraints_from_residual(&mut queued).await;
        self.push_constraints(queued).await;
    }

    /// Steps the flows until none changes.
    async fn saturate_flows(&mut self) {
        let rows = self.take_recorded_effect_row_inferences();
        self.flow_solver.record_rows(rows);

        let bound = self.take_bound();
        self.flow_solver.saturate(bound, &self.infer_ctx).await;
    }

    pub(super) fn error_for_root_cause(&self, root_cause_id: CauseID) -> Option<&ConstraintError> {
        self.constraint_set.errored_constraints.iter().find_map(|(error, cause_id)| {
            (self.primary_root_cause_id(*cause_id) == root_cause_id).then_some(error)
        })
    }

    async fn default_numerics(&mut self) -> bool {
        let numerics = self.take_recorded_numeric_inferences();

        let default = Ty::new_primitive(
            rayc_type::ty::Primitive::Integer(rayc_type::ty::Integer::Int32),
            self.engine(),
        );
        let defaulted = self.default_unbound_inferences(numerics, &default).await;

        self.retry_residual_constraints().await;
        defaulted
    }
}

impl TAstBuilder {
    pub(in crate::tast_builder) async fn push_constraints(
        &mut self,
        constraints: Vec<PendingConstraint>,
    ) {
        self.constraint_solver.push_constraints(constraints).await;
    }

    pub async fn try_progress_constraints(&mut self, capture_plan: &mut CapturePlanBuilder) {
        loop {
            let mut progressed = false;
            progressed |= self.constraint_solver.resolve_implicit_instances().await;
            progressed |= self.constraint_solver.solve_flows().await;
            progressed |= self.materialize_capture_plan(capture_plan).await;

            if !progressed {
                break;
            }
        }

        self.apply_subst_to_body().await;
    }

    /// Defaults the numeric types that solving left open. Returns whether there
    /// was any.
    pub async fn default_numerics(&mut self) -> bool {
        self.constraint_solver.default_numerics().await
    }

    /// Solves what is left by assuming that undecided types are not `Copy` and
    /// that open rows are closed.
    pub async fn solve_remaining(&mut self, capture_plan: &mut CapturePlanBuilder) {
        // Unification must be over before rows close, as a row can't grow
        // anymore after that.
        while self.force_capture_plan(capture_plan).await
            || self.default_numerics().await
            || self.constraint_solver.close_remaining_rows().await
        {
            self.try_progress_constraints(capture_plan).await;
        }
    }

    async fn force_capture_plan(&mut self, capture_plan: &mut CapturePlanBuilder) -> bool {
        let unlocked_functions =
            capture_plan.force_materialize(&self.function_map, &mut self.constraint_solver).await;
        let forced = !unlocked_functions.is_empty();

        self.assign_unlocked_captures(capture_plan, unlocked_functions).await;
        forced
    }

    async fn materialize_capture_plan(&mut self, capture_plan: &mut CapturePlanBuilder) -> bool {
        let unlocked_functions =
            capture_plan.try_materialize(&self.function_map, &mut self.constraint_solver).await;

        self.assign_unlocked_captures(capture_plan, unlocked_functions).await
    }

    async fn assign_unlocked_captures(
        &mut self,
        capture_plan: &CapturePlanBuilder,
        unlocked_functions: Vec<TypedFunctionID>,
    ) -> bool {
        let mut progressed = false;
        for unlocked_function in unlocked_functions {
            progressed |= self
                .assign_closure_capture_tuple(
                    unlocked_function,
                    capture_plan.capture_plan_of_function_id(unlocked_function),
                )
                .await;
        }

        progressed
    }

    /// Returns the latest `ty` where its shape is needed now, resolving the
    /// implicit instances a projection at its head waits on.
    pub(crate) async fn force_latest_head(&mut self, ty: &Interned<Ty>) -> Interned<Ty> {
        self.constraint_solver.force_latest_head(ty).await
    }

    pub fn new_type_inference(&mut self) -> Interned<Ty> {
        self.new_type_inference_with_kind(TyKind::Star)
    }

    pub fn new_type_inference_with_kind(&mut self, kind: TyKind) -> Interned<Ty> {
        let inference = self.gen_infer(kind, InferenceConstraint::Any);
        self.engine.intern(Ty::Inference(inference))
    }

    pub fn new_numeric_type_inference(&mut self) -> Interned<Ty> {
        let inference = self.gen_infer(TyKind::Star, InferenceConstraint::Numeric);
        self.engine.intern(Ty::Inference(inference))
    }

    pub fn new_equality_comparable_type_inference(&mut self) -> Interned<Ty> {
        let inference = self.gen_infer(TyKind::Star, InferenceConstraint::EqualityComparable);
        self.engine.intern(Ty::Inference(inference))
    }
}

impl ConstraintSet {
    pub(in crate::tast_builder::constraint_solver) fn into_coroutine_markers(
        self,
    ) -> Vec<CoroutineMarker> {
        self.coroutine_markers
    }
}
