use bon::Builder;
use qbice::storage::intern::Interned;
use rayc_resolution::{PredicateConstraint, PredicateObligation};
use rayc_semantic_element::deferred_marker::DeferredMarker;
use rayc_solver::{
    solver::{InstanceResolutionError, InstanceResolutionObligation, MarkerEntailment},
    ty_relate::{self, DerivedConstraint, Step},
};
use rayc_type::{
    constraint::{instance_trait_ref::InstanceTraitRef, ty_relate::TyRelate},
    subst::Subst,
    trait_ref::TraitRef,
    ty::{
        InferenceConstraint, Ty, TyKind,
        inference::{GenInfer, Inference},
        lifetime::Lifetime,
    },
    variance::Variance,
    where_clause::MarkerPredicate,
};

use super::{CauseID, ConstraintSolver};
use crate::tast_builder::{TAstBuilder, constraint_solver::constraints::Constraint};

#[derive(Debug)]
pub struct ConstraintSet {
    residual_constraints: Vec<PendingConstraint>,
    errored_constraints: Vec<(ConstraintError, PendingConstraint)>,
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

    pub(super) fn failed_pending_constraints(&self) -> impl Iterator<Item = &PendingConstraint> {
        self.errored_constraints
            .iter()
            .map(|(_, pending)| pending)
            .chain(self.residual_constraints.iter())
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

/// Returns whether `ty` mentions an inference variable that may still be bound.
/// A lifetime inference variable never is.
fn waits_for_inference(ty: &Interned<Ty>) -> bool {
    Ty::interned_recursive_iter(ty)
        .filter_map(|ty| ty.as_inference())
        .any(|inference| inference.kind() != TyKind::Lifetime)
}

impl TAstBuilder {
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
        let cause_id = self
            .constraint_solver
            .provenance
            .insert_derivation_cause(derived_constraint.rule, parent_cause);

        PendingConstraint { constraint: parent.derive(derived_constraint), cause_id }
    }

    pub(in crate::tast_builder) async fn push_constraints(
        &mut self,
        mut queued: Vec<PendingConstraint>,
    ) {
        // make sure the new constraints are updated with the latest
        // substitution before we start processing them
        for queued in &mut queued {
            if let Some(new) = self
                .constraint_solver
                .provenance
                .apply_subst_with_causes(queued, &self.engine)
                .await
            {
                *queued = new;
            }
        }

        while let Some(pending_constraint) = queued.pop() {
            match pending_constraint.constraint {
                Constraint::InstanceResolve { instance, trait_ref } => {
                    self.entail_instance_resolve(
                        instance,
                        trait_ref,
                        pending_constraint.cause_id,
                        &mut queued,
                    )
                    .await;
                }
                Constraint::InstanceTraitRef(check) => {
                    self.entail_instance_trait_ref(check, pending_constraint.cause_id, &mut queued)
                        .await;
                }
                Constraint::MarkerPredicate(predicate) => {
                    self.entail_marker_predicate(predicate, pending_constraint.cause_id).await;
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
                Constraint::Flow(flow) => {
                    self.constraint_solver.flow_solver.add(flow, pending_constraint.cause_id);
                }
            }
        }
    }

    async fn entail_marker_predicate(&mut self, predicate: MarkerPredicate, cause_id: CauseID) {
        match self.constraint_solver.solver.entails_marker_predicate(predicate.clone()).await {
            MarkerEntailment::Fails(_) => {
                // A later type substitution may make an unresolved marker goal
                // provable, so retain it in the common residual worklist.
                self.constraint_solver.constraint_set.residual_constraints.push(
                    PendingConstraint {
                        constraint: Constraint::MarkerPredicate(predicate),
                        cause_id,
                    },
                );
            }

            MarkerEntailment::Deferred => {
                let predicate_obligation = self
                    .constraint_solver
                    .provenance
                    .get_predicate_obligation_from_cause_id(cause_id);

                self.constraint_solver.constraint_set.deferred_markers.push(DeferredMarker::new(
                    predicate.clone(),
                    predicate_obligation.span(),
                    predicate_obligation.symbol_id(),
                ));
            }

            MarkerEntailment::Holds => {}
        }
    }

    async fn entail_instance_trait_ref(
        &mut self,
        check: InstanceTraitRef,
        cause_id: CauseID,
        queued: &mut Vec<PendingConstraint>,
    ) {
        let step = self.constraint_solver.solver.entail_instance_trait_ref(&check).await;
        let constraint = Constraint::InstanceTraitRef(check);
        match step {
            Ok(Step::Derived(derived)) => {
                queued.extend(derived.into_iter().map(|derived| {
                    self.register_derived_constraint(&constraint, cause_id, derived)
                }));
            }
            Ok(Step::NoProgress) => {
                self.constraint_solver
                    .constraint_set
                    .residual_constraints
                    .push(PendingConstraint { constraint, cause_id });
            }
            Err(error) => {
                self.constraint_solver.constraint_set.errored_constraints.push((
                    ConstraintError::TyRelate(error),
                    PendingConstraint { constraint, cause_id },
                ));
            }
            Ok(Step::Subst(_) | Step::Generalized { .. }) => {
                unreachable!("trait checks only derive type relations")
            }
        }
    }

    async fn entail_instance_resolve(
        &mut self,
        instance: Interned<Ty>,
        trait_ref: TraitRef,
        cause_id: CauseID,
        queued: &mut Vec<PendingConstraint>,
    ) {
        match self.constraint_solver.solver.resolve_instance(trait_ref.clone()).await {
            Ok(resolved) => {
                let derived_cause_id =
                    self.constraint_solver.provenance.insert_instance_resolution_cause(cause_id);

                // Type inference ignores lifetimes, so the outlives
                // constraints of the selection are dropped.
                let (result, obligations, _) = resolved.into_parts();

                // Instance search returns the predicates contributed by the
                // selected proof tree.
                self.enqueue_instance_resolution_obligations(obligations, derived_cause_id, queued);

                // Relate the requested dictionary after its predicates have
                // been queued. The worklist is LIFO, so this
                // relation is solved before those predicates.
                queued.push(PendingConstraint {
                    constraint: Constraint::TyRelate(TyRelate::new_invariant(instance, result)),
                    cause_id: derived_cause_id,
                });
            }
            Err(InstanceResolutionError::NotReady) => {
                self.constraint_solver.constraint_set.residual_constraints.push(
                    PendingConstraint {
                        constraint: Constraint::InstanceResolve { instance, trait_ref },
                        cause_id,
                    },
                );
            }
            Err(error) => {
                self.constraint_solver.constraint_set.errored_constraints.push((
                    ConstraintError::InstanceResolve(error),
                    PendingConstraint {
                        constraint: Constraint::InstanceResolve { instance, trait_ref },
                        cause_id,
                    },
                ));
            }
        }
    }

    fn enqueue_instance_resolution_obligations(
        &mut self,
        obligations: Vec<InstanceResolutionObligation>,
        cause_id: CauseID,
        queued: &mut Vec<PendingConstraint>,
    ) {
        let span = self.constraint_solver.provenance.instance_resolution_span(cause_id);

        // Give each returned predicate its own diagnostic root at the
        // implicit-use site.
        for obligation in obligations {
            let (instance_id, predicate) = obligation.into_parts();
            let obligation = PredicateObligation::new(predicate, instance_id, span);
            let constraint = match obligation.constraint() {
                PredicateConstraint::TyRelate(constraint) => Constraint::TyRelate(constraint),
                PredicateConstraint::Marker(marker) => Constraint::MarkerPredicate(marker),
                // Type inference ignores lifetimes; the borrow checker
                // re-checks outlives on the IR. Bodies check agreements from
                // phase 4 on.
                PredicateConstraint::Outlives(_) | PredicateConstraint::Agreement(_) => continue,
            };
            let predicate_cause_id =
                self.constraint_solver.provenance.insert_root_cause(obligation.clone());

            queued.push(PendingConstraint { constraint, cause_id: predicate_cause_id });
        }
    }

    async fn entail_relate(
        &mut self,
        ty_relate: TyRelate,
        cause_id: CauseID,
        queued: &mut Vec<PendingConstraint>,
    ) {
        // rows that still hold inference variables are never unified
        if let Some(flows) = FlowConstraint::of_row_equation(&ty_relate, &self.engine).await {
            queued.extend(
                flows
                    .map(|flow| PendingConstraint { constraint: Constraint::Flow(flow), cause_id }),
            );
            return;
        }

        let step = self.constraint_solver.solver.entail_ty_relate(&ty_relate).await;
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
                self.constraint_solver.constraint_set.residual_constraints.push(
                    PendingConstraint {
                        constraint: Constraint::FunctionRowRelate(ty_relate),
                        cause_id,
                    },
                );
                return;
            }
        };

        let mut step = self.constraint_solver.solver.entail_ty_relate(&ty_relate).await;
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

            Ok(Step::Subst(subst)) => self.apply_step_subst(&subst, cause_id, queued).await,

            Ok(Step::Generalized { subst, derived }) => {
                self.apply_step_subst(&subst, cause_id, queued).await;
                queued.extend(
                    derived
                        .into_iter()
                        .map(|x| self.register_derived_constraint(&constraint, cause_id, x)),
                );
            }

            // The relation was normalized, so it waits for a binding.
            Ok(Step::NoProgress) => {
                self.constraint_solver
                    .constraint_set
                    .residual_constraints
                    .push(PendingConstraint { constraint, cause_id });
            }

            Err(err) => {
                self.constraint_solver.constraint_set.errored_constraints.push((
                    ConstraintError::TyRelate(err),
                    PendingConstraint { constraint, cause_id },
                ));
            }
        }
    }

    /// Keeps a function-level row variable from being bound to something that
    /// is, or may turn out to be, a closed row.
    ///
    /// A closed row is what the variable would then be for good: it is the
    /// greater side of what comes next, and opening the lesser side of that
    /// relation cannot make room for another effect. So the variable is bound
    /// to the opened row, and to a projection only once nothing can reduce it.
    async fn prepare_row_binding(&mut self, ty_relate: TyRelate) -> RowBinding {
        let is_row_variable = ty_relate
            .greater()
            .as_inference()
            .is_some_and(|inference| inference.kind() == TyKind::EffectRow);
        if !is_row_variable || self.constraint_solver.effect_rows_settled {
            return RowBinding::Relate(ty_relate);
        }

        let lesser = self.latest_type(ty_relate.lesser()).await;
        if lesser.is_projection() && waits_for_inference(&lesser) {
            return RowBinding::Wait(ty_relate);
        }

        let opened = Ty::open_closed_row(&lesser, &mut self.constraint_solver, &self.engine);
        RowBinding::Relate(opened.map_or(ty_relate.clone(), |opened| {
            TyRelate::new(opened, ty_relate.greater().clone(), ty_relate.variance())
        }))
    }

    /// Retries a function-level relation of effect rows that conflicted, with
    /// its lesser row opened: what performs `IO` can run where the effect is
    /// `IO + Exn`. Returns `None` if there is nothing to open, or if opening
    /// it does not help either, so the error is the one of the original
    /// rows.
    async fn entail_opened_effect_row(
        &mut self,
        ty_relate: &TyRelate,
    ) -> Option<ty_relate::Entailment> {
        let lesser = self.latest_type(ty_relate.lesser()).await;
        let opened = Ty::open_closed_row(&lesser, &mut self.constraint_solver, &self.engine)?;
        let retried = TyRelate::new(opened, ty_relate.greater().clone(), Variance::Covariant);

        self.constraint_solver.solver.entail_ty_relate(&retried).await.ok()
    }

    /// Composes a substitution produced for the constraint with `cause_id`
    /// and applies it to every pending constraint.
    async fn apply_step_subst(
        &mut self,
        subst: &Subst,
        cause_id: CauseID,
        queued: &mut Vec<PendingConstraint>,
    ) {
        self.constraint_solver.provenance.compose_subst(subst, cause_id, &self.engine).await;
        self.move_constraints_from_residual(queued).await;

        for queued_constraint in queued {
            if let Some(new_constraint) = self
                .constraint_solver
                .provenance
                .apply_subst_with_causes(queued_constraint, &self.engine)
                .await
            {
                *queued_constraint = new_constraint;
            }
        }
    }

    async fn move_constraints_from_residual(&mut self, queued: &mut Vec<PendingConstraint>) {
        let mut i = 0;

        while i < self.constraint_solver.constraint_set.residual_constraints.len() {
            let new_constraint = self
                .constraint_solver
                .provenance
                .apply_subst_with_causes(
                    &self.constraint_solver.constraint_set.residual_constraints[i],
                    &self.engine,
                )
                .await;

            match new_constraint {
                Some(new_constraint) => {
                    queued.push(new_constraint);
                    self.constraint_solver.constraint_set.residual_constraints.remove(i);
                }
                None => {
                    i += 1;
                }
            }
        }
    }
}

impl ConstraintSolver {
    pub(super) fn error_for_root_cause(&self, root_cause_id: CauseID) -> Option<&ConstraintError> {
        self.constraint_set.errored_constraints.iter().find_map(|(error, pending)| {
            (self.provenance.primary_root_cause_id(pending.cause_id()) == root_cause_id)
                .then_some(error)
        })
    }
}

impl GenInfer for ConstraintSolver {
    fn gen_infer(&mut self, kind: TyKind, constraint: InferenceConstraint) -> Inference {
        self.solver.new_inference_with_constraint(kind, constraint)
    }
}

impl GenInfer for TAstBuilder {
    fn gen_infer(&mut self, kind: TyKind, constraint: InferenceConstraint) -> Inference {
        self.constraint_solver.gen_infer(kind, constraint)
    }
}

impl TAstBuilder {
    pub async fn finish_constraints(&mut self) {
        self.default_numerics().await;

        // Effect rows are defaulted after numerics: retrying the residuals
        // after numeric defaulting can still bind them, e.g. when a `Def`
        // requirement fixes a closure's effect.
        self.default_effect_rows().await;

        // No residual is retried from here on: whatever remains is an error,
        // except relations between two variables that wait for a binding.
        self.bind_waiting_variables().await;

        // Lifetimes are defaulted last, because retrying the residuals above
        // can generalize types and create new lifetime inference variables.
        self.default_lifetimes().await;
    }

    /// Binds the pairs of inference variables whose non-invariant relation,
    /// such as `?x <: ?y`, still waits for one of them to be bound.
    ///
    /// Such a relation waits so that the variable bound second is bound to a
    /// generalization of the first one; see `Solver::entail_ty_relate`. Once
    /// the constraints reach a fixed point, nothing else binds either
    /// variable, so each pair is related invariantly instead, which binds the
    /// variables if their inference constraints allow it.
    ///
    /// This is a single pass: no other residual constraint is retried after
    /// these bindings, so every other residual constraint stays an error.
    async fn bind_waiting_variables(&mut self) {
        let residual =
            std::mem::take(&mut self.constraint_solver.constraint_set.residual_constraints);

        for pending in residual {
            let Some(unified) = pending.constraint.waiting_variable_pair() else {
                self.constraint_solver.constraint_set.residual_constraints.push(pending);
                continue;
            };

            // Type inference ignores lifetimes, so the outlives constraints of
            // the step are dropped.
            let step = self.constraint_solver.solver.entail_ty_relate(&unified).await;
            match step.map(|entailment| entailment.into_parts().0) {
                Ok(Step::Subst(subst)) => {
                    let cause_id = pending.cause_id;
                    self.constraint_solver
                        .provenance
                        .compose_subst(&subst, cause_id, &self.engine)
                        .await;
                }

                // An earlier binding already made the variables the same.
                Ok(Step::Derived(derived)) if derived.is_empty() => {}

                Ok(Step::Derived(_) | Step::Generalized { .. } | Step::NoProgress) => {
                    self.constraint_solver.constraint_set.residual_constraints.push(pending);
                }

                Err(error) => {
                    self.constraint_solver
                        .constraint_set
                        .errored_constraints
                        .push((ConstraintError::TyRelate(error), pending));
                }
            }
        }
    }

    /// Erases every lifetime inference variable.
    ///
    /// Lifetime inference variables are never bound. Type inference ignores
    /// lifetimes, and the borrow checker re-infers them on the IR, so they
    /// can take any lifetime. They never keep a constraint from being solved,
    /// so no residual is retried.
    async fn default_lifetimes(&mut self) {
        let lifetimes = self.constraint_solver.take_recorded_lifetime_inferences();

        let erased = Ty::new_lifetime(Lifetime::Erased, &self.engine);
        self.constraint_solver
            .provenance
            .default_unbound_inferences(lifetimes, &erased, &self.constraint_solver.solver)
            .await;
    }

    /// Defaults every numeric literal that no constraint determined to
    /// `int32`, then retries the residual constraints it may unblock.
    async fn default_numerics(&mut self) {
        let numerics = self.constraint_solver.take_recorded_numeric_inferences();

        let default = Ty::new_primitive(
            rayc_type::ty::Primitive::Integer(rayc_type::ty::Integer::Int32),
            &self.engine,
        );
        self.constraint_solver
            .provenance
            .default_unbound_inferences(numerics, &default, &self.constraint_solver.solver)
            .await;

        let mut queued = Vec::new();
        self.move_constraints_from_residual(&mut queued).await;
        self.push_constraints(queued).await;
    }

    /// Closes every effect row that no constraint determines with the empty
    /// row, e.g. the effect of a closure that is never called.
    ///
    /// Effect rows are related only by exact row unification, so after the
    /// constraints reach a fixed point, an unbound row that no residual or
    /// errored constraint mentions can take any value without affecting a
    /// solved constraint. Rows mentioned by those constraints are left alone,
    /// so their diagnostics are reported against the uninferred row.
    async fn default_effect_rows(&mut self) {
        // No effect can arrive from here on, so what is closed stays closed. A
        // row opened now would have a tail that nothing defaults.
        self.constraint_solver.effect_rows_settled = true;

        let effect_rows = self.constraint_solver.take_recorded_effect_row_inferences();
        let excluded = self
            .constraint_solver
            .provenance
            .inferences_in(
                self.constraint_solver.constraint_set.failed_pending_constraints(),
                &self.engine,
            )
            .await;

        let defaulted = self
            .constraint_solver
            .provenance
            .default_unbound_effect_rows(effect_rows, &excluded, &self.engine)
            .await;
        if !defaulted {
            return;
        }

        let mut queued = Vec::new();
        self.move_constraints_from_residual(&mut queued).await;
        self.push_constraints(queued).await;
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
