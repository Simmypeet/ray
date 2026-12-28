use rayc_ir::ir_expr::{IRExpr, IRExprKind, hole::Hole as IrHole};
use rayc_typed_ast::typed_expr::hole::Hole;

use crate::{
    builder::BodyBuilder,
    context::LoweringContext,
    expression::{Lower, LoweredExpression, TypedExprWithID},
};

impl<'a> Lower<TypedExprWithID<&'a Hole>> for BodyBuilder<'_> {
    async fn lower(
        &mut self,
        context: &LoweringContext<'_>,
        expression: TypedExprWithID<&'a Hole>,
    ) -> LoweredExpression {
        let typed_expression = context.expression(expression.id());

        LoweredExpression::RValue(self.emit_expression(IRExpr::new(
            IRExprKind::Hole(IrHole::new(expression.node().name().clone())),
            typed_expression.span(),
            typed_expression.ty().clone(),
        )))
    }
}
