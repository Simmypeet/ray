use rayc_ir::cfg::{Panic as IrPanic, Terminator};
use rayc_typed_ast::typed_expr::panic::Panic;

use crate::{
    builder::BodyBuilder,
    context::LoweringContext,
    expression::{Lower, LoweredExpression, TypedExprWithID},
};

impl<'a> Lower<TypedExprWithID<&'a Panic>> for BodyBuilder<'_> {
    async fn lower(
        &mut self,
        context: &LoweringContext<'_>,
        expression: TypedExprWithID<&'a Panic>,
    ) -> LoweredExpression {
        let typed_expression = context.expression(expression.id());
        let message = expression.node().message().cloned();

        // Aborts without unwinding, so the open scopes drop nothing.
        LoweredExpression::RValue(self.diverge(
            Terminator::Panic(IrPanic::new(message)),
            typed_expression.span(),
            typed_expression.ty().clone(),
        ))
    }
}
