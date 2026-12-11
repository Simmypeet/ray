use bon::Builder;
use qbice::storage::intern::Interned;
use rayc_hash::FxHashSet;
use rayc_qbice::TrackedEngine;
use rayc_semantic_element::deferred_marker::DeferredMarker;
use rayc_solver::{
    solver::{InstanceResolutionError, MarkerEntailment},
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
    variance::Variance,
    where_clause::{AgreementPredicate, MarkerPredicate},
};

use super::{CauseID, ConstraintSolver};
use crate::tast_builder::{
    TAstBuilder,
    constraint_solver::{constraints::Constraint, flow_solver::FlowConstraint},
};

#[derive(Debug)]
pub struct ConstraintSet {
    residual_constraints: Vec<PendingConstraint>,
    errored_constraints: Vec<(ConstraintError, CauseID)>,
    deferred_markers: Vec<DeferredMarker>,
}

impl ConstraintSet {
    pub const fn new() -> Self {
        Self {
            residual_constraints: Vec::new(),
            errored_constraints: Vec::new(),
            deferred_markers: Vec::new(),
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

/// What to do with a relation that may bind a function-level row variable.
enum RowBinding {
    /// Relate this, which may have the lesser row opened.
    Relate(TyRelate),
    /// Wait for a binding that may reduce the lesser side.
    Wait(TyRelate),
}

impl ConstraintSolver {
    pub(super) async fn push_constraint(&mut self, constr: PendingConstraint) {
        self.push_constraints(vec![constr]).await;
    }

    /// Registers what solving `parent` derived.
    fn register_derived_constraint(
        &mut self,
        parent: &Constraint,
        parent_cause: CauseID,
        derived_constraint: DerivedConstraint,
    ) -> PendingConstraint {
        let cause_id = self.insert_derivation_cause(derived_constraint.rule, parent_cause);
        PendingConstraint { constraint: parent.derive(derived_constraint), cause_id }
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
                Constraint::TyRelate(ty_relate) => {
                    self.entail_relate(ty_relate, pending_constraint.cause_id, &mut queued).await;
                }
                Constraint::FunctionRowRelate(ty_relate) => {
                    self.entail_function_row_relate(
                        ty_relate,
                        pending_constraint.cause_id,
                        &mut queued,
                    )
                    .await;
                }
            }
        }
    }

    async fn entail_marker_predicate(&mut self, predicate: MarkerPredicate, cause_id: CauseID) {
        match self.entails_marker_predicate(predicate.clone()).await {
            MarkerEntailment::Fails(_) => {
                // A later type substitution may make an unresolved marker goal
                // provable, so retain it in the common residual worklist.
                self.constraint_set.residual_constraints.push(PendingConstraint {
                    constraint: Constraint::MarkerPredicate(predicate),
                    cause_id,
                });
            }

            MarkerEntailment::Deferred => {
                let predicate_obligation = self.get_predicate_obligation_from_cause_id(cause_id);
                self.constraint_set.deferred_markers.push(DeferredMarker::new(
                    predicate.clone(),
                    predicate_obligation.span(),
                    predicate_obligation.symbol_id(),
                ));
            }

            MarkerEntailment::Holds => {}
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
            self.constraint_set.residual_constraints.push(PendingConstraint {
                constraint: Constraint::AgreementPredicate(predicate),
                cause_id,
            });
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
                queued.extend(derived.into_iter().map(|derived| {
                    self.register_derived_constraint(&constraint, cause_id, derived)
                }));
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

    /// Takes one step towards a function-level relation of effect rows, whose
    /// lesser row may be opened to be a part of the greater row.
    async fn entail_function_row_relate(
        &mut self,
        ty_relate: TyRelate,
        cause_id: CauseID,
        queued: &mut Vec<PendingConstraint>,
    ) {
        // The empty row is a part of every row; only a row variable learns
        // from it.
        if self.latest_type(ty_relate.lesser()).await.is_empty_effect_row()
            && self.latest_type(ty_relate.greater()).await.as_inference().is_none()
        {
            return;
        }

        let ty_relate = match self.prepare_row_binding(ty_relate).await {
            RowBinding::Relate(ty_relate) => ty_relate,
            RowBinding::Wait(ty_relate) => {
                self.constraint_set.residual_constraints.push(PendingConstraint {
                    constraint: Constraint::FunctionRowRelate(ty_relate),
                    cause_id,
                });
                return;
            }
        };

        let mut step = self.entail_ty_relate(&ty_relate).await;
        if matches!(step, Err(ty_relate::Error::Conflicted))
            && let Some(retried) = self.entail_opened_effect_row(&ty_relate).await
        {
            step = Ok(retried);
        }

        self.apply_relate_step(step, Constraint::FunctionRowRelate(ty_relate), cause_id, queued)
            .await;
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
                    derived
                        .into_iter()
                        .map(|x| self.register_derived_constraint(&constraint, cause_id, x)),
                );
            }

            Ok(Step::Subst(subst)) => self.apply_step_subst(&subst, queued).await,

            Ok(Step::Generalized { subst, derived }) => {
                self.apply_step_subst(&subst, queued).await;
                queued.extend(
                    derived
                        .into_iter()
                        .map(|x| self.register_derived_constraint(&constraint, cause_id, x)),
                );
            }

            // The relation was normalized, so it waits for a binding.
            Ok(Step::NoProgress) => {
                self.constraint_set
                    .residual_constraints
                    .push(PendingConstraint { constraint, cause_id });
            }

            Err(err) => self.push_errored_constraint(ConstraintError::TyRelate(err), cause_id),
        }
    }

    async fn prepare_row_binding(&mut self, ty_relate: TyRelate) -> RowBinding {
        let is_row_variable = ty_relate
            .greater()
            .as_inference()
            .is_some_and(|inference| inference.kind() == TyKind::EffectRow);
        if !is_row_variable || self.effect_rows_settled {
            return RowBinding::Relate(ty_relate);
        }

        let lesser = self.latest_type(ty_relate.lesser()).await;
        if lesser.is_projection() && lesser.contains_inference() {
            return RowBinding::Wait(ty_relate);
        }

        let opened = self.open_closed_rows(&lesser);
        RowBinding::Relate(opened.map_or(ty_relate.clone(), |opened| {
            TyRelate::new(opened, ty_relate.greater().clone(), ty_relate.variance())
        }))
    }

    async fn entail_opened_effect_row(
        &mut self,
        ty_relate: &TyRelate,
    ) -> Option<ty_relate::Entailment> {
        let lesser = self.latest_type(ty_relate.lesser()).await;
        let opened = self.open_closed_rows(&lesser)?;
        let retried = TyRelate::new(opened, ty_relate.greater().clone(), Variance::Covariant);

        self.entail_ty_relate(&retried).await.ok()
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
                .filter(|inference| inference.kind() == TyKind::EffectRow2)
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
    /// left.
    async fn close_remaining_rows(&mut self) {
        loop {
            self.flow_solver.retire_waiting();
            let closed = self.flow_solver.close_all(&self.infer_ctx).await;

            if closed.is_empty() {
                return;
            }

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

    // TODO(EffectRow2): This is a legacy row logic that will be removed in the
    // future.
    async fn default_effect_rows(&mut self) {
        self.effect_rows_settled = true;

        let effect_rows = self.take_recorded_effect_row_inferences();
        let excluded = self.bindable_inferences().await;
        let defaulted = self.default_unbound_effect_rows(effect_rows, &excluded).await;

        if !defaulted {
            return;
        }

        let mut queued = Vec::new();
        self.move_constraints_from_residual(&mut queued).await;
        self.push_constraints(queued).await;
    }
}

impl TAstBuilder {
    pub(in crate::tast_builder) async fn push_constraints(
        &mut self,
        constraints: Vec<PendingConstraint>,
    ) {
        self.constraint_solver.push_constraints(constraints).await;
    }

    pub async fn finish_constraints(&mut self) {
        if self.uses_flows() {
            // Unification is done, and flows never bind an instance, so
            // implicits resolve first; closing rows may ground more of them.
            loop {
                self.constraint_solver.resolve_implicit_instances().await;
                if self.constraint_solver.solve_flows().await {
                    continue;
                }
                if !self.constraint_solver.default_numerics().await {
                    break;
                }
            }

            loop {
                self.constraint_solver.close_remaining_rows().await;
                if !self.constraint_solver.resolve_implicit_instances().await {
                    break;
                }
            }
        } else {
            self.constraint_solver.resolve_implicit_instances().await;
            self.constraint_solver.default_numerics().await;
            self.constraint_solver.resolve_implicit_instances().await;

            // Effect rows are defaulted after numerics: retrying the residuals
            // after numeric defaulting can still bind them, e.g. when a `Def`
            // requirement fixes a closure's effect.
            self.constraint_solver.default_effect_rows().await;
            self.constraint_solver.resolve_implicit_instances().await;
        }
    }

    /// Returns the latest `ty` where its shape is needed now, resolving the
    /// implicit instances a projection at its head waits on.
    pub(crate) async fn force_latest(&mut self, ty: &Interned<Ty>) -> Interned<Ty> {
        self.constraint_solver.force_latest(ty).await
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
    pub(in crate::tast_builder::constraint_solver) fn into_deferred_markers(
        self,
    ) -> Vec<DeferredMarker> {
        self.deferred_markers
    }
}
