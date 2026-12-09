use derive_more::From;
use qbice::storage::intern::Interned;
use rayc_lexical::tree::RelativeSpan;
use rayc_qbice::TrackedEngine;
use rayc_resolution::{Obligation, PredicateConstraint};
use rayc_solver::ty_relate::DerivedConstraint;
use rayc_type::{
    constraint::{instance_trait_ref::InstanceTraitRef, ty_relate::TyRelate},
    fold::{TyFoldable, TyFolder},
    trait_ref::TraitRef,
    ty::{Ty, effect_row::EffectLabel},
    variance::Variance,
    where_clause::MarkerPredicate,
};
use rayc_typed_ast::{typed_expr::TypedExprID, typed_function::TypedFunctionID};

use crate::tast_builder::{
    TAstBuilder,
    constraint_solver::{
        flow_solver::FlowConstraint,
        provenance::{
            EffectUnificationOrigin, EffectUnificationSource, SubtypeConstraintOrigin,
            SubtypeSource,
        },
        solve::PendingConstraint,
    },
};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, From)]
pub enum Constraint {
    InstanceTraitRef(InstanceTraitRef),
    MarkerPredicate(MarkerPredicate),
    TyRelate(TyRelate),
    /// Relates the effect row of something in a function to that of what
    /// contains it, always covariantly. Unlike a [`Self::TyRelate`] of two
    /// rows, which have to match exactly, the lesser row only has to be a
    /// part of the greater row, so a closed lesser row may be opened.
    #[from(skip)]
    FunctionRowRelate(TyRelate),
    InstanceResolve {
        instance: Interned<Ty>,
        trait_ref: TraitRef,
    },
}

impl Constraint {
    /// Returns the constraint for what solving this constraint derived. It is
    /// still a function-level relation of rows only if the rule that derived it
    /// stays on those rows.
    pub(super) fn derive(&self, derived: DerivedConstraint) -> Self {
        match self {
            Self::FunctionRowRelate(_) if derived.rule.stays_on_effect_row() => {
                Self::FunctionRowRelate(derived.ty_relate)
            }
            Self::FunctionRowRelate(_)
            | Self::TyRelate(_)
            | Self::InstanceTraitRef(_)
            | Self::MarkerPredicate(_)
            | Self::InstanceResolve { .. } => Self::TyRelate(derived.ty_relate),
        }
    }
}

impl TyFoldable for Constraint {
    async fn fold_with(&self, folder: &mut impl TyFolder, engine: &TrackedEngine) -> Option<Self> {
        match self {
            Self::InstanceResolve { instance, trait_ref } => {
                match (
                    instance.fold_with(folder, engine).await,
                    trait_ref.fold_with(folder, engine).await,
                ) {
                    (None, None) => None,
                    (new_instance, new_trait_ref) => Some(Self::InstanceResolve {
                        instance: new_instance.unwrap_or_else(|| instance.clone()),
                        trait_ref: new_trait_ref.unwrap_or_else(|| trait_ref.clone()),
                    }),
                }
            }
            Self::InstanceTraitRef(check) => {
                check.fold_with(folder, engine).await.map(Self::InstanceTraitRef)
            }
            Self::TyRelate(ty_relate) => {
                ty_relate.fold_with(folder, engine).await.map(Constraint::TyRelate)
            }
            Self::FunctionRowRelate(ty_relate) => {
                ty_relate.fold_with(folder, engine).await.map(Constraint::FunctionRowRelate)
            }
            Self::MarkerPredicate(predicate) => {
                predicate.fold_with(folder, engine).await.map(Self::MarkerPredicate)
            }
        }
    }
}

impl Constraint {
    pub fn interned_recursive_iter(&self) -> impl Iterator<Item = &Interned<Ty>> + '_ {
        // One variant per shape of constraint, which avoids boxing the
        // iterator.
        enum Iter<A, B, C, D> {
            Check(A),
            Relate(B),
            Marker(C),
            Instance(D),
        }

        impl<'a, A, B, C, D> Iterator for Iter<A, B, C, D>
        where
            A: Iterator<Item = &'a Interned<Ty>>,
            B: Iterator<Item = &'a Interned<Ty>>,
            C: Iterator<Item = &'a Interned<Ty>>,
            D: Iterator<Item = &'a Interned<Ty>>,
        {
            type Item = &'a Interned<Ty>;

            fn next(&mut self) -> Option<Self::Item> {
                match self {
                    Self::Check(iter) => iter.next(),
                    Self::Relate(iter) => iter.next(),
                    Self::Marker(iter) => iter.next(),
                    Self::Instance(iter) => iter.next(),
                }
            }
        }

        match self {
            Self::InstanceTraitRef(check) => Iter::Check(check.interned_recursive_iter()),
            Self::TyRelate(ty_relate) | Self::FunctionRowRelate(ty_relate) => {
                Iter::Relate(ty_relate.interned_recursive_iter())
            }
            Self::MarkerPredicate(predicate) => {
                Iter::Marker(Ty::interned_recursive_iter(predicate.implementor()))
            }
            Self::InstanceResolve { instance, trait_ref } => Iter::Instance(
                Ty::interned_recursive_iter(instance)
                    .chain(trait_ref.args().interned_iter().flat_map(Ty::interned_recursive_iter)),
            ),
        }
    }

    /// The types whose variables retrying this constraint may bind. A goal
    /// waits on its own variables, so it binds none of them.
    pub(super) fn bindable_recursive_iter(&self) -> impl Iterator<Item = &Interned<Ty>> + '_ {
        // One variant per shape, which avoids boxing the iterator.
        enum Iter<A, B, C> {
            All(A),
            Instance(B),
            None(C),
        }

        impl<'a, A, B, C> Iterator for Iter<A, B, C>
        where
            A: Iterator<Item = &'a Interned<Ty>>,
            B: Iterator<Item = &'a Interned<Ty>>,
            C: Iterator<Item = &'a Interned<Ty>>,
        {
            type Item = &'a Interned<Ty>;

            fn next(&mut self) -> Option<Self::Item> {
                match self {
                    Self::All(iter) => iter.next(),
                    Self::Instance(iter) => iter.next(),
                    Self::None(iter) => iter.next(),
                }
            }
        }

        match self {
            Self::InstanceTraitRef(_) | Self::TyRelate(_) | Self::FunctionRowRelate(_) => {
                Iter::All(self.interned_recursive_iter())
            }

            // it resolves only once its trait ref is inferred
            Self::InstanceResolve { instance, trait_ref: _ } => {
                // NOTE: Even though the resolving instance can incur
                // associated type equality constraints from where-clauses.
                // However, those associated type equality constraints can only
                // mention terms in the `trait_ref`, which must be conrete types
                // when resolving the instance. Therefore, those associated type
                // equalities will only mention concrete types
                Iter::Instance(Ty::interned_recursive_iter(instance))
            }
            Self::MarkerPredicate(_) => Iter::None(std::iter::empty()),
        }
    }
}

impl TAstBuilder {
    pub async fn push_resolution_obligations(
        &mut self,
        obligations: impl IntoIterator<Item = Obligation>,
    ) {
        for ob in obligations {
            match ob {
                Obligation::TraitRefCheck(trait_ref_check) => {
                    let root_cause_id = self.insert_root_cause(trait_ref_check.clone());
                    self.constraint_solver
                        .push_constraint(
                            PendingConstraint::builder()
                                .constraint(trait_ref_check.into_constraint().into())
                                .cause_id(root_cause_id)
                                .build(),
                        )
                        .await;
                }
                Obligation::WfCheck(check) => {
                    for predicate in check.predicate_obligations(&self.engine).await {
                        let constraint = match predicate.constraint() {
                            PredicateConstraint::TyRelate(constraint) => {
                                Constraint::TyRelate(constraint)
                            }
                            PredicateConstraint::Marker(marker) => {
                                Constraint::MarkerPredicate(marker)
                            }
                            // Type inference ignores lifetimes; the borrow
                            // checker re-checks outlives on the IR. Bodies
                            // check agreements from phase 4 on.
                            PredicateConstraint::Outlives(_)
                            | PredicateConstraint::Agreement(_) => continue,
                        };

                        let root_cause_id = self.insert_root_cause(predicate.clone());
                        self.constraint_solver
                            .push_constraint(
                                PendingConstraint::builder()
                                    .constraint(constraint)
                                    .cause_id(root_cause_id)
                                    .build(),
                            )
                            .await;
                    }
                }
                // Type inference ignores lifetimes; the borrow checker
                // re-checks reference well-formedness on the IR. Bodies
                // check agreements from phase 4 on.
                Obligation::ReferenceWf(_) | Obligation::Agreement(_) => {}
            }
        }
    }

    /// Requires `introduced_effect`, performed by the expression, to be a part
    /// of the ambient effect.
    pub async fn push_effect_introduction(
        &mut self,
        expression_id: TypedExprID,
        introduced_effect: &Interned<Ty>,
    ) {
        let span = self.span_of_expression(expression_id);
        let source = EffectUnificationSource::EffectIntroduction {
            original_effect: introduced_effect.clone(),
        };
        if self.uses_flows() {
            let ambient = self.ambient_effect();
            self.push_flow(introduced_effect.clone(), Vec::new(), ambient, span, source);
        } else {
            // The row only has to be a part of the ambient effect, which the
            // solver sees to once it knows that the row is closed; see
            // `TAstBuilder::prepare_row_binding` and
            // `TAstBuilder::entail_opened_effect_row`.
            self.push_effect_unification_constraint(
                introduced_effect.clone(),
                self.ambient_effect(),
                span,
                source,
            )
            .await;
        }
    }

    /// Requires `lesser`, performed under `handlers` at `span`, to be a part
    /// of `greater`.
    fn push_flow(
        &mut self,
        lesser: Interned<Ty>,
        handlers: Vec<Interned<EffectLabel>>,
        greater: Interned<Ty>,
        span: RelativeSpan,
        source: EffectUnificationSource,
    ) {
        let cause_id = self.insert_root_cause(
            EffectUnificationOrigin::builder()
                .lesser(lesser.clone())
                .greater(greater.clone())
                .source(source)
                .span(span)
                .build(),
        );

        let flow = FlowConstraint::new(lesser, handlers, greater);
        self.constraint_solver.flow_solver.add_flow(flow, cause_id);
    }

    /// Bounds the ambient effect from below by the empty row, so that it
    /// defaults to `{}` when nothing is introduced into it.
    pub(crate) async fn push_empty_effect_lower_bound(&mut self, span: RelativeSpan) {
        // a row variable closes to `{}` when nothing flows into it
        if self.uses_flows() {
            return;
        }

        let empty = Ty::new_effect_row([], None, self.engine());
        self.push_effect_unification_constraint(
            empty,
            self.ambient_effect(),
            span,
            EffectUnificationSource::EffectSharing,
        )
        .await;
    }

    /// Relates the effects of the `run ... with` at `span` and returns its
    /// residual effect, a part of the ambient one.
    pub(crate) async fn compose_run_with_effect(
        &mut self,
        body_function: TypedFunctionID,
        operation_handlers: impl IntoIterator<Item = TypedFunctionID>,
        handled_effect: Interned<EffectLabel>,
        span: RelativeSpan,
    ) -> Interned<Ty> {
        let residual_effect = self.new_effect_inference();
        if self.uses_flows() {
            self.flow_run_with_effect(
                body_function,
                operation_handlers,
                handled_effect,
                residual_effect.clone(),
                span,
            );
            return residual_effect;
        }

        // TODO(EffectRow2): this below will be removed in the future

        let original_body_effect = self.function_map.effect_of(body_function).clone();

        let handled_body_effect = self.new_effect_inference();
        let body_effect_with_handled_label =
            Ty::new_effect_row([handled_effect], Some(handled_body_effect.clone()), self.engine());

        let mut constraints = vec![
            self.effect_unification_constraint(
                original_body_effect,
                body_effect_with_handled_label,
                span,
                EffectUnificationSource::EffectSharing,
            ),
            self.effect_unification_constraint(
                handled_body_effect,
                residual_effect.clone(),
                span,
                EffectUnificationSource::EffectSharing,
            ),
            self.effect_unification_constraint(
                residual_effect.clone(),
                self.ambient_effect(),
                span,
                EffectUnificationSource::EffectIntroduction {
                    original_effect: residual_effect.clone(),
                },
            ),
        ];

        for operation_handler in operation_handlers {
            let operation_body_effect = self.function_map.effect_of(operation_handler).clone();
            constraints.push(self.effect_unification_constraint(
                operation_body_effect,
                residual_effect.clone(),
                span,
                EffectUnificationSource::EffectSharing,
            ));
        }

        self.constraint_solver.push_constraints(constraints).await;
        residual_effect
    }

    /// The body performs past `handled`, and the handlers as they are, into
    /// `residual`, which the ambient effect has.
    fn flow_run_with_effect(
        &mut self,
        body_function: TypedFunctionID,
        operation_handlers: impl IntoIterator<Item = TypedFunctionID>,
        handled_effect: Interned<EffectLabel>,
        residual: Interned<Ty>,
        span: RelativeSpan,
    ) {
        let body = self.function_map.effect_of(body_function).clone();
        let sharing = EffectUnificationSource::EffectSharing;
        self.push_flow(body, vec![handled_effect], residual.clone(), span, sharing.clone());

        for operation_handler in operation_handlers {
            let handler = self.function_map.effect_of(operation_handler).clone();
            self.push_flow(handler, Vec::new(), residual.clone(), span, sharing.clone());
        }

        let ambient = self.ambient_effect();
        let source =
            EffectUnificationSource::EffectIntroduction { original_effect: residual.clone() };
        self.push_flow(residual, Vec::new(), ambient, span, source);
    }

    /// Returns what the clauses of a `handle` at `span`, which handle
    /// `handled`, leave of `coroutine_effect` to be performed.
    pub(crate) fn forward_unhandled_effects(
        &mut self,
        coroutine_effect: Interned<Ty>,
        handled: Vec<Interned<EffectLabel>>,
        span: RelativeSpan,
    ) -> Interned<Ty> {
        // rows unify the labels out one by one instead
        if !self.uses_flows() {
            return coroutine_effect;
        }

        // TODO(EffectRow2): this below will be removed in the future

        let forwarded = self.new_effect_inference();
        let source = EffectUnificationSource::EffectSharing;
        self.push_flow(coroutine_effect, handled, forwarded.clone(), span, source);
        forwarded
    }

    /// Requires `handled` to be visible in `coroutine_effect`, the effect of
    /// the coroutine that the `handle` clauses at `span` are written for, and
    /// returns the effects that are left: `coroutine_effect ~ {handled |
    /// rest}`.
    ///
    /// The rows are unified exactly, so a row that does not show the label
    /// cannot be handled: neither one without it, nor one that is opaque
    /// here, such as a row variable or an associated type that does not
    /// reduce.
    pub(crate) async fn push_handled_effect_constraint(
        &mut self,
        coroutine_effect: Interned<Ty>,
        handled: Interned<EffectLabel>,
        span: RelativeSpan,
    ) -> Interned<Ty> {
        // the clauses' labels are taken out at once, see
        // `forward_unhandled_effects`
        if self.uses_flows() {
            return coroutine_effect;
        }

        // TODO(EffectRow2): this below will be removed in the future

        let rest = self.new_effect_inference();

        let handled_row = Ty::new_effect_row([handled.clone()], Some(rest.clone()), self.engine());

        // Blame the label alone, not the row it was put in.
        let source = EffectUnificationSource::HandledEffect {
            handled: Ty::new_effect_row([handled], None, self.engine()),
        };
        let cause_id = self.insert_root_cause(
            EffectUnificationOrigin::builder()
                .lesser(coroutine_effect.clone())
                .greater(handled_row.clone())
                .source(source)
                .span(span)
                .build(),
        );

        self.constraint_solver
            .push_constraint(
                PendingConstraint::builder()
                    .constraint(Constraint::TyRelate(TyRelate::new_invariant(
                        coroutine_effect,
                        handled_row,
                    )))
                    .cause_id(cause_id)
                    .build(),
            )
            .await;

        rest
    }

    /// Requires `handled`, the label that a clause of a `handle` names at
    /// `span`, to be `first`, the label that the first clause of the same
    /// effect names: `{first} ~ {handled}`.
    pub(crate) async fn push_same_handled_effect_constraint(
        &mut self,
        first: Interned<EffectLabel>,
        handled: Interned<EffectLabel>,
        span: RelativeSpan,
    ) {
        if self.uses_flows() {
            self.push_same_handled_label_constraint(first, handled, span).await;
            return;
        }

        let first_row = Ty::new_effect_row([first], None, self.engine());
        let handled_row = Ty::new_effect_row([handled], None, self.engine());

        let source = EffectUnificationSource::HandledEffect { handled: handled_row.clone() };
        let cause_id = self.insert_root_cause(
            EffectUnificationOrigin::builder()
                .lesser(first_row.clone())
                .greater(handled_row.clone())
                .source(source)
                .span(span)
                .build(),
        );

        self.constraint_solver
            .push_constraint(
                PendingConstraint::builder()
                    .constraint(Constraint::TyRelate(TyRelate::new_invariant(
                        first_row,
                        handled_row,
                    )))
                    .cause_id(cause_id)
                    .build(),
            )
            .await;
    }

    /// Relates the arguments of `first` and `handled`, two labels of one
    /// effect, as types.
    async fn push_same_handled_label_constraint(
        &mut self,
        first: Interned<EffectLabel>,
        handled: Interned<EffectLabel>,
        span: RelativeSpan,
    ) {
        let first_row = self.new_row([first.clone()], None).await;
        let handled_row = self.new_row([handled.clone()], None).await;

        let source = EffectUnificationSource::HandledEffect { handled: handled_row.clone() };
        let cause_id = self.insert_root_cause(
            EffectUnificationOrigin::builder()
                .lesser(first_row)
                .greater(handled_row)
                .source(source)
                .span(span)
                .build(),
        );

        let constraints = first
            .arguments()
            .interned_iter()
            .zip(handled.arguments().interned_iter())
            .map(|(first, handled)| {
                PendingConstraint::builder()
                    .constraint(Constraint::TyRelate(TyRelate::new_invariant(
                        first.clone(),
                        handled.clone(),
                    )))
                    .cause_id(cause_id)
                    .build()
            })
            .collect();
        self.constraint_solver.push_constraints(constraints).await;
    }

    fn effect_unification_constraint(
        &mut self,
        lesser: Interned<Ty>,
        greater: Interned<Ty>,
        span: RelativeSpan,
        source: EffectUnificationSource,
    ) -> PendingConstraint {
        let relate = TyRelate::new(lesser.clone(), greater.clone(), Variance::Covariant);
        let constraint = if source.relates_part_of_effect() {
            Constraint::FunctionRowRelate(relate)
        } else {
            Constraint::TyRelate(relate)
        };

        let cause_id = self.insert_root_cause(
            EffectUnificationOrigin::builder()
                .lesser(lesser)
                .greater(greater)
                .source(source)
                .span(span)
                .build(),
        );

        PendingConstraint::builder().constraint(constraint).cause_id(cause_id).build()
    }

    async fn push_effect_unification_constraint(
        &mut self,
        lesser: Interned<Ty>,
        greater: Interned<Ty>,
        span: RelativeSpan,
        source: EffectUnificationSource,
    ) {
        let pending_constraint = self.effect_unification_constraint(lesser, greater, span, source);
        self.constraint_solver.push_constraint(pending_constraint).await;
    }

    pub fn new_effect_inference(&mut self) -> Interned<Ty> {
        self.new_type_inference_with_kind(self.effect_row_kind)
    }

    pub async fn push_variable_assignment_constraint(
        &mut self,
        expected_ty: &Interned<Ty>,
        expression: TypedExprID,
    ) {
        self.push_subtype_constraint_with_expr(
            expression,
            expected_ty,
            SubtypeSource::VariableAssignment,
        )
        .await;
    }

    pub async fn push_return_type_constraint(&mut self, expression: TypedExprID) {
        self.push_subtype_constraint_with_expr(
            expression,
            &self.return_type_of_current_function().await,
            SubtypeSource::ReturnType,
        )
        .await;
    }

    pub async fn push_unit_return_type_constraint(&mut self, span: RelativeSpan) {
        let unit_ty = Ty::new_unit(self.engine());
        self.push_subtype_constraint(
            &unit_ty,
            &self.return_type_of_current_function().await,
            span,
            SubtypeSource::ReturnType,
        )
        .await;
    }

    pub async fn push_function_call_constraint(
        &mut self,
        expected_ty: &Interned<Ty>,
        expression: TypedExprID,
    ) {
        self.push_subtype_constraint_with_expr(
            expression,
            expected_ty,
            SubtypeSource::FunctionCall,
        )
        .await;
    }

    pub async fn push_struct_field_initialization_constraint(
        &mut self,
        expected_ty: &Interned<Ty>,
        expression: TypedExprID,
    ) {
        self.push_subtype_constraint_with_expr(
            expression,
            expected_ty,
            SubtypeSource::StructFieldInitialization,
        )
        .await;
    }

    pub async fn push_variant_payload_constraint(
        &mut self,
        expected_ty: &Interned<Ty>,
        expression: TypedExprID,
    ) {
        self.push_subtype_constraint_with_expr(
            expression,
            expected_ty,
            SubtypeSource::VariantPayload,
        )
        .await;
    }

    pub async fn push_binary_operator_constraint(
        &mut self,
        expected_ty: &Interned<Ty>,
        expression: TypedExprID,
    ) {
        self.push_subtype_constraint_with_expr(
            expression,
            expected_ty,
            SubtypeSource::BinaryOperator,
        )
        .await;
    }

    pub async fn push_if_condition_constraint(
        &mut self,
        expected_ty: &Interned<Ty>,
        expression: TypedExprID,
    ) {
        self.push_subtype_constraint_with_expr(expression, expected_ty, SubtypeSource::IfCondition)
            .await;
    }

    pub async fn push_while_condition_constraint(
        &mut self,
        expected_ty: &Interned<Ty>,
        expression: TypedExprID,
    ) {
        self.push_subtype_constraint_with_expr(
            expression,
            expected_ty,
            SubtypeSource::WhileCondition,
        )
        .await;
    }

    pub async fn push_if_branch_constraint(
        &mut self,
        expected_ty: &Interned<Ty>,
        expression: TypedExprID,
    ) {
        self.push_subtype_constraint_with_expr(expression, expected_ty, SubtypeSource::IfBranch)
            .await;
    }

    pub async fn push_if_unit_branch_constraint(
        &mut self,
        expected_ty: &Interned<Ty>,
        span: RelativeSpan,
    ) {
        self.push_subtype_constraint(
            &Ty::new_unit(self.engine()),
            expected_ty,
            span,
            SubtypeSource::IfBranch,
        )
        .await;
    }

    pub async fn push_handle_continuation_constraint(
        &mut self,
        expected_ty: &Interned<Ty>,
        expression: TypedExprID,
    ) {
        self.push_subtype_constraint_with_expr(
            expression,
            expected_ty,
            SubtypeSource::HandleContinuation,
        )
        .await;
    }

    pub async fn push_handle_resume_value_constraint(
        &mut self,
        expected_ty: &Interned<Ty>,
        expression: TypedExprID,
    ) {
        self.push_subtype_constraint_with_expr(
            expression,
            expected_ty,
            SubtypeSource::HandleResumeValue,
        )
        .await;
    }

    /// Requires a value of type `actual_ty`, which a clause of a `handle`
    /// gives at `span`, to fit the type `answer_ty` of the whole `handle`.
    pub async fn push_handle_clause_constraint(
        &mut self,
        actual_ty: &Interned<Ty>,
        answer_ty: &Interned<Ty>,
        span: RelativeSpan,
    ) {
        self.push_subtype_constraint(actual_ty, answer_ty, span, SubtypeSource::HandleClause).await;
    }

    async fn push_subtype_constraint_with_expr(
        &mut self,
        arg: TypedExprID,
        expected_ty: &Interned<Ty>,
        source: SubtypeSource,
    ) {
        let ty_of_expression = self.type_of_expression(arg);
        self.push_subtype_constraint(
            &ty_of_expression,
            expected_ty,
            self.span_of_expression(arg),
            source,
        )
        .await;
    }

    pub(in crate::tast_builder) async fn push_capture_constraint(
        &mut self,
        inference: &Interned<Ty>,
        tuple: &Interned<Ty>,
        span: RelativeSpan,
    ) {
        self.push_subtype_constraint(tuple, inference, span, SubtypeSource::ClosureCaptures).await;
    }

    async fn push_subtype_constraint(
        &mut self,
        actual_ty: &Interned<Ty>,
        expected_ty: &Interned<Ty>,
        span: RelativeSpan,
        source: SubtypeSource,
    ) {
        // The actual type must be a subtype of the expected one, that is,
        // `actual_ty <: expected_ty`. We represent this as a `TyRelate`
        let subtype = TyRelate::new(actual_ty.clone(), expected_ty.clone(), Variance::Covariant);

        let cause_id = self.insert_root_cause(
            SubtypeConstraintOrigin::builder()
                .original_subtype(subtype.clone())
                .source(source)
                .span(span)
                .build(),
        );

        let pending_constraint = PendingConstraint::builder()
            .constraint(Constraint::TyRelate(subtype))
            .cause_id(cause_id)
            .build();

        self.constraint_solver.push_constraint(pending_constraint).await;
    }
}
