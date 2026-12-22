use derive_more::From;
use qbice::storage::intern::Interned;
use rayc_lexical::tree::RelativeSpan;
use rayc_qbice::TrackedEngine;
use rayc_resolution::{Obligation, PredicateConstraint};
use rayc_symbol::GlobalSymbolID;
use rayc_type::{
    constraint::{instance_trait_ref::InstanceTraitRef, ty_relate::TyRelate},
    fold::{TyFoldable, TyFolder},
    ty::{Ty, TyKind, effect_row::EffectLabel},
    variance::Variance,
    where_clause::{AgreementPredicate, LinearEffectPredicate, MarkerPredicate},
};
use rayc_typed_ast::{typed_expr::TypedExprID, typed_function::TypedFunctionID};

use crate::tast_builder::{
    TAstBuilder,
    constraint_solver::{
        flow_solver::FlowConstraint,
        provenance::{
            EffectFlowOrigin, EffectFlowSource, HandlerLinearityOrigin, SubtypeConstraintOrigin,
            SubtypeSource,
        },
        solve::PendingConstraint,
    },
};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, From)]
pub enum Constraint {
    InstanceTraitRef(InstanceTraitRef),
    MarkerPredicate(MarkerPredicate),
    AgreementPredicate(AgreementPredicate),
    LinearEffectPredicate(LinearEffectPredicate),
    TyRelate(TyRelate),
}

impl TyFoldable for Constraint {
    async fn fold_with(&self, folder: &mut impl TyFolder, engine: &TrackedEngine) -> Option<Self> {
        match self {
            Self::InstanceTraitRef(check) => {
                check.fold_with(folder, engine).await.map(Self::InstanceTraitRef)
            }
            Self::TyRelate(ty_relate) => {
                ty_relate.fold_with(folder, engine).await.map(Constraint::TyRelate)
            }
            Self::MarkerPredicate(predicate) => {
                predicate.fold_with(folder, engine).await.map(Self::MarkerPredicate)
            }
            Self::AgreementPredicate(predicate) => {
                predicate.fold_with(folder, engine).await.map(Self::AgreementPredicate)
            }
            Self::LinearEffectPredicate(predicate) => {
                predicate.fold_with(folder, engine).await.map(Self::LinearEffectPredicate)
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
            Agreement(D),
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
                    Self::Agreement(iter) => iter.next(),
                }
            }
        }

        match self {
            Self::InstanceTraitRef(check) => Iter::Check(check.interned_recursive_iter()),
            Self::TyRelate(ty_relate) => Iter::Relate(ty_relate.interned_recursive_iter()),
            Self::MarkerPredicate(predicate) => {
                Iter::Marker(Ty::interned_recursive_iter(predicate.implementor()))
            }
            Self::LinearEffectPredicate(predicate) => {
                Iter::Marker(Ty::interned_recursive_iter(predicate.effect()))
            }
            Self::AgreementPredicate(predicate) => {
                Iter::Agreement(predicate.interned_recursive_iter())
            }
        }
    }

    /// Whether a later binding may change the answer to this constraint.
    pub(super) fn contains_non_lifetime_inference(&self) -> bool {
        self.interned_recursive_iter()
            .filter_map(|ty| ty.as_inference())
            .any(|inference| inference.kind() != TyKind::Lifetime)
    }

    /// The types whose variables retrying this constraint may bind. A goal
    /// waits on its own variables, so it binds none of them.
    pub(super) fn bindable_recursive_iter(&self) -> impl Iterator<Item = &Interned<Ty>> + '_ {
        // One variant per shape, which avoids boxing the iterator.
        enum Iter<A, B> {
            All(A),
            None(B),
        }

        impl<'a, A, B> Iterator for Iter<A, B>
        where
            A: Iterator<Item = &'a Interned<Ty>>,
            B: Iterator<Item = &'a Interned<Ty>>,
        {
            type Item = &'a Interned<Ty>;

            fn next(&mut self) -> Option<Self::Item> {
                match self {
                    Self::All(iter) => iter.next(),
                    Self::None(iter) => iter.next(),
                }
            }
        }

        match self {
            Self::InstanceTraitRef(_) | Self::TyRelate(_) => {
                Iter::All(self.interned_recursive_iter())
            }

            Self::MarkerPredicate(_)
            | Self::AgreementPredicate(_)
            | Self::LinearEffectPredicate(_) => Iter::None(std::iter::empty()),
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
                            PredicateConstraint::Agreement(predicate) => {
                                Constraint::AgreementPredicate(predicate)
                            }
                            PredicateConstraint::LinearEffect(predicate) => {
                                Constraint::LinearEffectPredicate(predicate)
                            }
                            // Type inference ignores lifetimes; the borrow
                            // checker re-checks outlives on the IR.
                            PredicateConstraint::Outlives(_) => continue,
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
                Obligation::Agreement(check) => {
                    let constraint = Constraint::AgreementPredicate(check.predicate().clone());
                    let root_cause_id = self.insert_root_cause(check);
                    self.constraint_solver
                        .push_constraint(
                            PendingConstraint::builder()
                                .constraint(constraint)
                                .cause_id(root_cause_id)
                                .build(),
                        )
                        .await;
                }
                // Type inference ignores lifetimes; the borrow checker
                // re-checks reference well-formedness on the IR.
                Obligation::ReferenceWf(_) => {}
            }
        }
    }

    /// Requires `introduced_effect`, performed by the expression, to be a part
    /// of the ambient effect.
    pub fn push_effect_introduction(
        &mut self,
        expression_id: TypedExprID,
        introduced_effect: &Interned<Ty>,
    ) {
        let span = self.span_of_expression(expression_id);
        let source =
            EffectFlowSource::EffectIntroduction { original_effect: introduced_effect.clone() };
        let ambient = self.ambient_effect();
        self.push_flow(introduced_effect.clone(), Vec::new(), ambient, span, source);
    }

    /// Requires `lesser`, performed under `handlers` at `span`, to be a part
    /// of `greater`.
    fn push_flow(
        &mut self,
        lesser: Interned<Ty>,
        handlers: Vec<Interned<EffectLabel>>,
        greater: Interned<Ty>,
        span: RelativeSpan,
        source: EffectFlowSource,
    ) {
        let cause_id = self.insert_root_cause(
            EffectFlowOrigin::builder()
                .lesser(lesser.clone())
                .greater(greater.clone())
                .source(source)
                .span(span)
                .build(),
        );

        let flow = FlowConstraint::new(lesser, handlers, greater);
        self.constraint_solver.flow_solver.add_flow(flow, cause_id);
    }

    /// Relates the effects of the `run ... with` at `span` and returns its
    /// residual effect, a part of the ambient one.
    pub(crate) fn compose_run_with_effect(
        &mut self,
        body_function: TypedFunctionID,
        operation_handlers: impl IntoIterator<Item = TypedFunctionID>,
        handled_effect: Interned<EffectLabel>,
        span: RelativeSpan,
    ) -> Interned<Ty> {
        let residual = self.new_effect_inference();

        let body = self.function_map.effect_of(body_function).clone();
        let sharing = EffectFlowSource::EffectSharing;
        self.push_flow(body, vec![handled_effect], residual.clone(), span, sharing.clone());

        for operation_handler in operation_handlers {
            let handler = self.function_map.effect_of(operation_handler).clone();
            self.push_flow(handler, Vec::new(), residual.clone(), span, sharing.clone());
        }

        let ambient = self.ambient_effect();
        let source = EffectFlowSource::EffectIntroduction { original_effect: residual.clone() };
        self.push_flow(residual.clone(), Vec::new(), ambient, span, source);

        residual
    }

    /// Requires every effect `handler` performs to be linear.
    pub(crate) async fn push_handler_linearity_constraint(
        &mut self,
        handler: TypedFunctionID,
        operation: GlobalSymbolID,
        span: RelativeSpan,
    ) {
        let effect = self.function_map.effect_of(handler).clone();
        let predicate = LinearEffectPredicate::new(effect);
        let cause_id = self.insert_root_cause(
            HandlerLinearityOrigin::builder()
                .predicate(predicate.clone())
                .operation(operation)
                .span(span)
                .build(),
        );

        self.constraint_solver
            .push_constraint(
                PendingConstraint::builder()
                    .constraint(Constraint::LinearEffectPredicate(predicate))
                    .cause_id(cause_id)
                    .build(),
            )
            .await;
    }

    pub(crate) fn forward_unhandled_effects(
        &mut self,
        coroutine_effect: Interned<Ty>,
        handled: Vec<Interned<EffectLabel>>,
        span: RelativeSpan,
    ) -> Interned<Ty> {
        let forwarded = self.new_effect_inference();
        let source = EffectFlowSource::EffectSharing;
        self.push_flow(coroutine_effect, handled, forwarded.clone(), span, source);
        forwarded
    }

    pub(crate) async fn push_same_handled_effect_constraint(
        &mut self,
        first: Interned<EffectLabel>,
        handled: Interned<EffectLabel>,
        span: RelativeSpan,
    ) {
        let first_row = self.new_row([first.clone()], None).await;
        let handled_row = self.new_row([handled.clone()], None).await;

        let source = EffectFlowSource::HandledEffect { handled: handled_row.clone() };

        // TODO: This is a very hacky way to force two effect labels to be the
        // same. Using effect-flow constraints to do this is very overblown.
        let cause_id = self.insert_root_cause(
            EffectFlowOrigin::builder()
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

    pub fn new_effect_inference(&mut self) -> Interned<Ty> {
        self.new_type_inference_with_kind(TyKind::EffectRow)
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

    pub async fn push_handle_clause_constraint(
        &mut self,
        actual_ty: &Interned<Ty>,
        answer_ty: &Interned<Ty>,
        span: RelativeSpan,
    ) {
        self.push_subtype_constraint(actual_ty, answer_ty, span, SubtypeSource::HandleClause).await;
    }

    pub async fn push_match_arm_constraint(
        &mut self,
        actual_ty: &Interned<Ty>,
        match_ty: &Interned<Ty>,
        span: RelativeSpan,
    ) {
        self.push_subtype_constraint(actual_ty, match_ty, span, SubtypeSource::MatchArm).await;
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
