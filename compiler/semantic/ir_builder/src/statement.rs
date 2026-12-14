use rayc_ir::cfg::{BlockID, Terminator};
use rayc_typed_ast::{statement::Statement, typed_expr::TypedExprID};

use crate::{
    builder::{Builder, function_build_state::scope_tracker::ScopeKind},
    context::LoweringContext,
    expression::LoweredExpression,
};

#[derive(Clone, Copy)]
pub(crate) struct LoopTarget {
    break_target: BlockID,
    continue_target: BlockID,
    scope_depth: usize,
}

impl LoopTarget {
    pub(crate) const fn new(
        break_target: BlockID,
        continue_target: BlockID,
        scope_depth: usize,
    ) -> Self {
        Self { break_target, continue_target, scope_depth }
    }
}

impl Builder {
    pub async fn lower_statements(&mut self, context: &LoweringContext<'_>) {
        self.lower_statement_list(context, context.statements()).await;
    }

    pub(crate) async fn lower_statement_list<'a>(
        &mut self,
        context: &LoweringContext<'_>,
        statements: impl IntoIterator<Item = &'a Statement>,
    ) {
        for statement in statements {
            if self.is_terminated() {
                break;
            }

            self.enter_scope(ScopeKind::Temporary);
            match statement {
                Statement::Let(let_statement) => {
                    // NOTE: The initializer is lowered before the variable is
                    // declared, because a scope drops its variables in the
                    // reverse order of their declaration. An initializer may
                    // declare storage in the enclosing block that the
                    // variable then borrows: `let k = coro f()` declares the
                    // hidden coroutine, and `k` holds a `&mut` to it. That
                    // storage has to be declared first so that it is dropped
                    // after `k`, whose own drop still uses the borrow.
                    let value = match let_statement.expression() {
                        Some(expr_id) => Some(self.lower_rvalue_by_id(context, expr_id).await),
                        None => None,
                    };

                    let typed_id = let_statement.variable_id();
                    let ir_id = self.register_source_variable(context, typed_id);

                    if let Some(value) = value {
                        self.emit_store(self.variable_address(ir_id), value, let_statement.span());
                    }

                    if let Some(expr_id) = let_statement.expression() {
                        self.terminate_if_never(context, expr_id);
                    }

                    self.register_name_binding_group(
                        context,
                        let_statement.name_binding_group_id(),
                    );
                }
                Statement::Break(_) => {
                    if let Some(loop_target) = self.current_loop_target() {
                        self.unwind_scopes_from(loop_target.scope_depth);
                        self.jump_to(loop_target.break_target);
                    }
                }
                Statement::Continue(_) => {
                    if let Some(loop_target) = self.current_loop_target() {
                        self.unwind_scopes_from(loop_target.scope_depth);
                        self.jump_to(loop_target.continue_target);
                    }
                }
                Statement::Expression(statement) => {
                    match self.lower_by_id(context, statement.expression()).await {
                        // A computed value is unused, so it is dropped here.
                        LoweredExpression::RValue(value) => {
                            self.emit_expr_discard(value, statement.drop_instance().clone());
                        }

                        // A place is only named, not read, so its value stays
                        // where it is and nothing is loaded.
                        LoweredExpression::LValue(_) => {}
                    }

                    self.terminate_if_never(context, statement.expression());
                }
                Statement::Return(return_statement) => {
                    let value = match return_statement.value() {
                        Some(value) => Some(self.lower_rvalue_by_id(context, value).await),
                        None => None,
                    };
                    self.unwind_all_scopes();
                    self.terminate(Terminator::Return(value));
                }
            }
            self.exit_scope();
        }
    }

    fn terminate_if_never(&mut self, context: &LoweringContext<'_>, expression: TypedExprID) {
        if context.expression(expression).ty().is_never() && !self.is_terminated() {
            self.terminate(Terminator::Unreachable);
        }
    }
}
