use rayc_typed_ast::statement::Statement;

use crate::{
    builder::{BodyBuilder, function_build_state::scope_tracker::ScopeKind},
    context::LoweringContext,
    expression::LoweredExpression,
};

impl BodyBuilder<'_> {
    pub async fn lower_statements(&mut self, context: &LoweringContext<'_>) {
        self.lower_statement_list(context, context.statements()).await;
    }

    pub(crate) async fn lower_statement_list<'a>(
        &mut self,
        context: &LoweringContext<'_>,
        statements: impl IntoIterator<Item = &'a Statement>,
    ) {
        for statement in statements {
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

                    self.register_name_binding_group(
                        context,
                        let_statement.name_binding_group_id(),
                    );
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
                }
            }
            self.exit_scope();
        }
    }
}
