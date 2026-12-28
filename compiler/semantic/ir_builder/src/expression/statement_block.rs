use rayc_ir::ir_expr::{IRExpr, IRExprKind, tuple::Tuple};
use rayc_typed_ast::typed_expr::statement_block::StatementBlock;

use crate::{
    builder::{BodyBuilder, function_build_state::scope_tracker::ScopeKind},
    context::LoweringContext,
    expression::{Lower, LoweredExpression, TypedExprWithID},
};

impl<'a> Lower<TypedExprWithID<&'a StatementBlock>> for BodyBuilder<'_> {
    async fn lower(
        &mut self,
        context: &LoweringContext<'_>,
        expression: TypedExprWithID<&'a StatementBlock>,
    ) -> LoweredExpression {
        let typed_expression = context.expression(expression.id());
        let block = expression.node();

        // The block is a lexical scope, so its variables die at its end, after
        // the tail is evaluated.
        self.enter_scope(ScopeKind::Lexical);
        self.lower_statement_list(context, block.statements()).await;
        let tail = match block.tail() {
            Some(tail) => Some(self.lower_rvalue_by_id(context, tail).await),
            None => None,
        };
        self.exit_scope();

        let value = tail.unwrap_or_else(|| {
            self.emit_expression(IRExpr::new(
                IRExprKind::Tuple(Tuple::new(Vec::new())),
                typed_expression.span(),
                typed_expression.ty().clone(),
            ))
        });

        LoweredExpression::RValue(value)
    }
}
