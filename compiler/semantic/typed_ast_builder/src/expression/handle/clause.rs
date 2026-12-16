//! The clauses of a `handle`.

use std::collections::hash_map::Entry;

use qbice::storage::intern::Interned;
use rayc_hash::FxHashMap;
use rayc_lexical::tree::RelativeSpan;
use rayc_resolution::path::PathResolution;
use rayc_semantic_element::parameter::get_parameter_map;
use rayc_source_file::SourceElement;
use rayc_symbol::{GlobalSymbolID, member::get_members};
use rayc_syntax::{
    Passable,
    expression::{
        Arm as ArmSyntax, Handle as HandleSyntax, HandleClause as ClauseSyntax, HandleClauses,
        HandleOperationClause as OperationClauseSyntax, HandleReturnClause as ReturnClauseSyntax,
    },
    pattern::Pattern,
};
use rayc_type::{
    signature::get_return_type,
    subst::{Subst, Substitutable},
    ty::{Ty, effect_row::EffectLabel},
};
use rayc_typed_ast::{
    name_binding::{NameBindingGroupID, Source},
    typed_expr::{
        arm::{Arm, ArmWithSpan},
        errored::ErroredChild,
        handle::{HandledEffect, OperationClause, ReturnClause},
    },
    typed_variable::{TypedVariable, TypedVariableID},
};

use crate::{
    bind::Bind,
    diagnostic::{
        Diagnostic, DuplicateHandleClause, DuplicatedHandleClause, HandleClauseNotOperation,
        MismatchedHandleClauseParameterCount, MissingHandleClause,
    },
    tast_builder::{StatementBlockKind, TAstBuilder},
};

pub(super) struct BoundHandleClauses {
    pub(super) handled_effects: FxHashMap<GlobalSymbolID, HandledEffect>,
    pub(super) handled_labels: Vec<Interned<EffectLabel>>,
    pub(super) return_clause: Option<ReturnClause>,
}

impl BoundHandleClauses {
    pub(super) fn into_errored_children(self) -> impl Iterator<Item = ErroredChild> {
        self.handled_effects
            .into_values()
            .flat_map(HandledEffect::into_clauses)
            .map(OperationClause::into_arm)
            .chain(self.return_clause.map(ReturnClause::into_arm))
            .flat_map(Arm::into_errored_children)
    }
}

struct EffectClauses {
    label: Interned<EffectLabel>,
    substitution: Subst,
    span: RelativeSpan,
    seen: FxHashMap<GlobalSymbolID, RelativeSpan>,
    clauses: Vec<OperationClause>,
}

struct BoundClauses {
    effects: FxHashMap<GlobalSymbolID, EffectClauses>,
    return_clause: Option<ReturnClause>,
}

struct ClauseContext {
    coroutine_ty: Interned<Ty>,
}

impl TAstBuilder {
    pub(super) async fn bind_clauses(
        &mut self,
        syn: &HandleSyntax,
        coroutine_ty: &Interned<Ty>,
        return_ty: &Interned<Ty>,
    ) -> BoundHandleClauses {
        let context = ClauseContext { coroutine_ty: coroutine_ty.clone() };
        let mut clauses = BoundClauses { effects: FxHashMap::default(), return_clause: None };

        let syn_clauses = syn.clauses();
        for clause in syn_clauses.iter().flat_map(HandleClauses::clauses) {
            match clause {
                ClauseSyntax::Operation(clause) => {
                    self.bind_operation_clause(&clause, &mut clauses, &context).await;
                }
                ClauseSyntax::Return(clause) => {
                    self.bind_return_clause(&clause, &mut clauses, return_ty).await;
                }
            }
        }

        let BoundClauses { effects, return_clause } = clauses;
        let handled_labels =
            effects.values().map(|effect| effect.label.clone()).collect::<Vec<_>>();
        let mut handled_effects = FxHashMap::default();
        for (effect_id, effect) in effects {
            let handled = self.finish_handled_effect(effect_id, effect).await;
            handled_effects.insert(effect_id, handled);
        }

        BoundHandleClauses { handled_effects, handled_labels, return_clause }
    }

    async fn bind_operation_clause(
        &mut self,
        syn: &OperationClauseSyntax,
        clauses: &mut BoundClauses,
        context: &ClauseContext,
    ) {
        let Some(path) = syn.operation() else { return };
        let span = path.span();
        let operation = match self.resolve_path(&path).await {
            Ok(PathResolution::EffectOperation(operation)) => operation,
            Ok(_) => {
                self.push_diagnostic(Diagnostic::HandleClauseNotOperation(
                    HandleClauseNotOperation::new(span),
                ));
                return;
            }

            // The path does not resolve, which was reported.
            Err(_) => return,
        };

        let effect = operation.effect();
        let effect_id = effect.symbol_id();
        let label = self.engine().intern(EffectLabel::new(effect_id, effect.args().clone()));

        let handled = match clauses.effects.entry(effect_id) {
            // Every clause of an effect is written for the same label.
            Entry::Occupied(entry) => {
                let handled = entry.into_mut();
                self.push_same_handled_effect_constraint(handled.label.clone(), label, span).await;
                handled
            }
            Entry::Vacant(entry) => entry.insert(EffectClauses {
                label,
                substitution: effect.substitution(self.engine()).await,
                span,
                seen: FxHashMap::default(),
                clauses: Vec::new(),
            }),
        };

        let operation_id = operation.symbol_id();
        match handled.seen.entry(operation_id) {
            Entry::Vacant(entry) => {
                entry.insert(span);
            }
            Entry::Occupied(entry) => {
                let original_span = *entry.get();
                self.push_diagnostic(Diagnostic::DuplicateHandleClause(
                    DuplicateHandleClause::new(
                        DuplicatedHandleClause::Operation(operation_id),
                        original_span,
                        span,
                    ),
                ));
                return;
            }
        }

        let substitution = handled.substitution.clone();
        if let Some(clause) =
            self.bind_operation_clause_body(operation_id, syn, &substitution, context).await
        {
            handled.clauses.push(clause);
        }
    }

    async fn finish_handled_effect(
        &mut self,
        effect_id: GlobalSymbolID,
        handled: EffectClauses,
    ) -> HandledEffect {
        let operations = self.engine().get_members(effect_id).await;
        let missing = operations
            .namable_members()
            .map(|operation| effect_id.target_id.make_global(operation))
            .filter(|operation| !handled.seen.contains_key(operation))
            .collect::<Vec<_>>();

        if !missing.is_empty() {
            self.push_diagnostic(Diagnostic::MissingHandleClause(MissingHandleClause::new(
                missing,
                handled.span,
            )));
        }

        HandledEffect::new(handled.substitution, handled.clauses)
    }

    async fn bind_operation_clause_body(
        &mut self,
        operation: GlobalSymbolID,
        syn: &OperationClauseSyntax,
        substitution: &Subst,
        context: &ClauseContext,
    ) -> Option<OperationClause> {
        let parameters = self.engine().get_parameter_map(operation).await;
        let patterns = syn
            .parameter_list()
            .map_or_else(Vec::new, |parameters| parameters.parameters().collect());

        if patterns.len() != parameters.len() {
            self.push_diagnostic(Diagnostic::MismatchedHandleClauseParameterCount(
                MismatchedHandleClauseParameterCount::new(
                    operation,
                    parameters.len(),
                    patterns.len(),
                    syn.parameter_list().map_or_else(|| syn.span(), |list| list.span()),
                ),
            ));
            return None;
        }

        let group = self.enter_clause_scope(syn.arm(), syn.span());

        // The arguments of the operation, as it was performed.
        let mut parameter_variables = Vec::with_capacity(parameters.len());
        for ((_, parameter), pattern) in parameters.iter().zip(&patterns) {
            let ty = parameter.ty().apply_subst_or_clone(substitution, self.engine()).await;
            parameter_variables.push(self.bind_clause_variable(group, pattern, &ty).await);
        }

        let result_ty = self
            .engine()
            .get_return_type(operation)
            .await
            .apply_subst_or_clone(substitution, self.engine())
            .await;
        let continuation_ty = self.continuation_type(&result_ty, &context.coroutine_ty).await;
        let continuation = if let Some(pattern) = syn.resume().and_then(|resume| resume.pattern()) {
            Some(self.bind_clause_variable(group, &pattern, &continuation_ty).await)
        } else {
            None
        };

        let arm = self.bind_clause_arm(syn.arm(), syn.span()).await;

        let span = syn.operation().map_or_else(|| syn.span(), |path| path.span());
        Some(OperationClause::new(
            operation,
            span,
            parameter_variables,
            continuation,
            group,
            continuation_ty,
            arm,
        ))
    }

    async fn bind_return_clause(
        &mut self,
        syn: &ReturnClauseSyntax,
        clauses: &mut BoundClauses,
        return_ty: &Interned<Ty>,
    ) {
        let span = syn.return_keyword().map_or_else(|| syn.span(), |keyword| keyword.span);
        if let Some(original) = &clauses.return_clause {
            self.push_diagnostic(Diagnostic::DuplicateHandleClause(DuplicateHandleClause::new(
                DuplicatedHandleClause::Return,
                original.span(),
                span,
            )));
            return;
        }

        let group = self.enter_clause_scope(syn.arm(), syn.span());

        // A clause that does not name the returned value still receives it,
        // and drops it.
        let variable = if let Some(pattern) = syn.pattern() {
            Some(self.bind_clause_variable(group, &pattern, return_ty).await)
        } else {
            None
        };

        let arm = self.bind_clause_arm(syn.arm(), syn.span()).await;

        clauses.return_clause = Some(ReturnClause::new(variable, group, span, arm));
    }

    async fn bind_clause_variable(
        &mut self,
        group: NameBindingGroupID,
        pattern: &Pattern,
        ty: &Interned<Ty>,
    ) -> TypedVariableID {
        let variable = self.insert_variable(TypedVariable::new(ty.clone(), pattern.span(), None));
        self.insert_name_binding_to_group_from_irrefutable_pattern(
            group,
            pattern,
            ty,
            Source::Variable(variable),
            pattern.span(),
        )
        .await;
        variable
    }

    fn enter_clause_scope(
        &mut self,
        arm: Option<ArmSyntax>,
        clause_span: RelativeSpan,
    ) -> NameBindingGroupID {
        let span = arm.map_or(clause_span, |arm| arm.span());
        self.enter_statement_block(StatementBlockKind::Plain, span);
        self.push_new_name_binding_group(span.start)
    }

    async fn bind_clause_arm(
        &mut self,
        arm: Option<ArmSyntax>,
        clause_span: RelativeSpan,
    ) -> ArmWithSpan {
        let (expression, span) = match arm {
            Some(ArmSyntax::Expression(expression_arm)) => {
                let span = expression_arm.span();
                let expression = match expression_arm.expression() {
                    Some(expression) => Box::pin(self.bind(expression)).await,
                    None => self.push_syntax_error_expression(span),
                };
                (Some(expression), span)
            }
            Some(ArmSyntax::Block(block)) => {
                for statement in block.statements().filter_map(Passable::into_option) {
                    Box::pin(self.bind_statement(&statement)).await;
                }
                (None, block.span())
            }

            // The parser has already reported the missing body.
            None => (Some(self.push_syntax_error_expression(clause_span)), clause_span),
        };
        let statements = self.exit_statement_block();

        let arm = match expression {
            Some(expression) => {
                assert!(statements.is_empty(), "an expression arm should hold no statement");
                Arm::Expression(expression)
            }
            None => Arm::Block(statements),
        };

        ArmWithSpan::new(arm, span)
    }
}
