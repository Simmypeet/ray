use qbice::storage::intern::Interned;
use rayc_ir::{
    cfg::{
        BlockID, Handle as HandleTerminator, HandledEffect, Suspendable, Suspension, Terminator,
    },
    ir_expr::IRExprID,
    scope::ScopeID,
};
use rayc_lexical::tree::RelativeSpan;
use rayc_symbol::GlobalSymbolID;
use rayc_type::ty::Ty;
use rayc_typed_ast::{
    typed_expr::{
        arm::Arm,
        handle::{Handle, OperationClause, ReturnClause},
    },
    typed_variable::TypedVariableID,
};

use crate::{
    builder::{Builder, function_build_state::scope_tracker::ScopeKind},
    context::LoweringContext,
    expression::{Lower, LoweredExpression, TypedExprWithID},
};

/// An operation clause of a `handle` that is being lowered.
struct LoweredClause<'a> {
    clause: &'a OperationClause,
    block: BlockID,

    /// The parameters of the block, in the order of [`clause_variables`].
    received: Vec<IRExprID>,
}

impl LoweredClause<'_> {
    /// Returns the clause as the terminator has it, keyed by its operation.
    const fn to_handle_clause(&self) -> (GlobalSymbolID, BlockID) {
        (self.clause.operation(), self.block)
    }
}

/// Iterates over the variable each value `clause` receives is bound to: the
/// arguments of the operation, then the continuation, which may be unnamed.
fn clause_variables(
    clause: &OperationClause,
) -> impl Iterator<Item = Option<TypedVariableID>> + '_ {
    clause.parameters().iter().copied().map(Some).chain([clause.continuation()])
}

/// The value the coroutine completed with, which the return clause receives.
struct ReturnedValue {
    /// The parameter of the return block.
    block_param: IRExprID,
    ty: Interned<Ty>,
}

/// The type and the source of the `handle` that its clauses give a value to.
struct Answer {
    ty: Interned<Ty>,
    span: RelativeSpan,
}

impl<'a> Lower<TypedExprWithID<&'a Handle>> for Builder {
    async fn lower(
        &mut self,
        context: &LoweringContext<'_>,
        expression: TypedExprWithID<&'a Handle>,
    ) -> LoweredExpression {
        let typed_expression = context.expression(expression.id());
        let answer = Answer { ty: typed_expression.ty().clone(), span: typed_expression.span() };
        let handle = expression.node();

        // The current block ends by resuming the coroutine. The clauses are
        // branches of this function: each gets a block and a scope of its
        // own, like the arms of an `if`.
        let coro_return_ty = handle.coro_return_ty(self.engine()).await;

        // The continuation is evaluated before the value, as a callee is
        // before its arguments.
        let continuation = self.lower_rvalue_by_id(context, handle.continuation()).await;
        let value = self.lower_rvalue_by_id(context, handle.value()).await;

        let clauses = self.create_clauses(context, handle);
        let (return_block, returned) =
            self.create_block_with_param(answer.span, coro_return_ty.clone());
        let (merge_block, merged) = self.create_block_with_param(answer.span, answer.ty.clone());
        let mut arm_scopes = self.create_scope_branch(clauses.len() + 1).into_iter();

        // A `Handle` that forwards an operation suspends this function
        // while the operation is handled further out, so it may be dropped
        // there.
        let forwarded = Suspension::UnlessEmpty(handle.forwarded_effect().clone());
        let abandon_block = if self.may_suspend(forwarded).await {
            Some(self.create_abandon_block())
        } else {
            None
        };
        let handled_effects = handle
            .handled_effects()
            .map(|(effect_id, effect)| {
                (effect_id, HandledEffect::new(effect.effect_substitution().clone()))
            })
            .collect();
        self.terminate(Terminator::Suspendable(Suspendable::Handle(HandleTerminator::new(
            continuation,
            value,
            handle.coroutine_instance().clone(),
            handled_effects,
            handle.forwarded_effect().clone(),
            answer.span,
            return_block,
            clauses.iter().map(LoweredClause::to_handle_clause).collect(),
            abandon_block,
        ))));

        // Lower every successor, collecting the value each gives the
        // `handle` unless control never leaves it through its end.
        let mut reaches_merge = false;
        for clause in &clauses {
            self.select_block(clause.block);
            let scope = arm_scopes.next().expect("an operation clause scope should exist");
            let value = self.lower_operation_clause(context, clause, scope, &answer).await;
            if let Some(value) = value {
                self.jump_with(merge_block, value);
                reaches_merge = true;
            }
        }

        self.select_block(return_block);
        let scope = arm_scopes.next().expect("a return clause scope should exist");
        let value = match handle.return_clause() {
            Some(clause) => {
                let returned = ReturnedValue { block_param: returned, ty: coro_return_ty };
                self.lower_return_clause(context, clause, returned, scope, &answer).await
            }

            // Without a return clause, the returned value passes through.
            None => Some(returned),
        };
        if let Some(value) = value {
            self.jump_with(merge_block, value);
            reaches_merge = true;
        }

        // The value of the clause that ran is the value of the `handle`.
        self.select_block(merge_block);
        if reaches_merge {
            LoweredExpression::RValue(merged)
        } else {
            LoweredExpression::RValue(self.emit_unit(answer.span))
        }
    }
}

impl Builder {
    fn create_clauses<'a>(
        &mut self,
        context: &LoweringContext<'_>,
        handle: &'a Handle,
    ) -> Vec<LoweredClause<'a>> {
        let mut clauses = Vec::new();

        for clause in handle.handled_effects().flat_map(|(_, effect)| effect.clauses()) {
            let block = self.create_block();
            let received = clause_variables(clause)
                .map(|variable_id| {
                    // Only the continuation may be unnamed.
                    let (ty, span) = variable_id.map_or_else(
                        || (clause.continuation_ty().clone(), clause.span()),
                        |variable_id| {
                            let variable = context.variable(variable_id);
                            (variable.ty().clone(), variable.span())
                        },
                    );

                    self.push_block_param(block, span, ty)
                })
                .collect();

            clauses.push(LoweredClause { clause, block, received });
        }

        clauses
    }

    async fn lower_operation_clause(
        &mut self,
        context: &LoweringContext<'_>,
        clause: &LoweredClause<'_>,
        scope: ScopeID,
        answer: &Answer,
    ) -> Option<IRExprID> {
        self.enter_existing_scope(scope, ScopeKind::Lexical);

        for (variable_id, value) in clause_variables(clause.clause).zip(&clause.received) {
            match variable_id {
                Some(variable_id) => self.bind_clause_variable(context, variable_id, *value),

                // Only the continuation may be unnamed.
                None => self.bind_unnamed_clause_value(
                    *value,
                    clause.clause.continuation_ty().clone(),
                    clause.clause.span(),
                ),
            }
        }

        self.register_name_binding_group(context, clause.clause.name_binding_group_id());
        self.lower_clause_body(context, clause.clause.arm(), answer).await
    }

    async fn lower_return_clause(
        &mut self,
        context: &LoweringContext<'_>,
        clause: &ReturnClause,
        returned: ReturnedValue,
        scope: ScopeID,
        answer: &Answer,
    ) -> Option<IRExprID> {
        self.enter_existing_scope(scope, ScopeKind::Lexical);
        match clause.variable() {
            Some(variable_id) => {
                self.bind_clause_variable(context, variable_id, returned.block_param);
            }
            None => {
                self.bind_unnamed_clause_value(returned.block_param, returned.ty, clause.span());
            }
        }

        self.register_name_binding_group(context, clause.name_binding_group_id());
        self.lower_clause_body(context, clause.arm(), answer).await
    }

    fn bind_clause_variable(
        &mut self,
        context: &LoweringContext<'_>,
        variable_id: TypedVariableID,
        value: IRExprID,
    ) {
        let variable = self.register_source_variable(context, variable_id);
        self.emit_store(
            self.variable_address(variable),
            value,
            context.variable(variable_id).span(),
        );
    }

    fn bind_unnamed_clause_value(&mut self, value: IRExprID, ty: Interned<Ty>, span: RelativeSpan) {
        let variable = self.create_unnamed_variable(ty, span);
        self.emit_store(self.variable_address(variable), value, span);
    }

    async fn lower_clause_body(
        &mut self,
        context: &LoweringContext<'_>,
        arm: &Arm,
        answer: &Answer,
    ) -> Option<IRExprID> {
        let value = self.lower_arm(context, arm, answer.span).await;
        self.exit_scope();

        value
    }
}
