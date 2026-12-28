use rayc_ir::cfg::Terminator;
use rayc_typed_ast::typed_expr::never_to_any::NeverToAny;

use crate::{
    builder::BodyBuilder,
    context::LoweringContext,
    expression::{Lower, LoweredExpression, TypedExprWithID},
};

impl<'a> Lower<TypedExprWithID<&'a NeverToAny>> for BodyBuilder<'_> {
    async fn lower(
        &mut self,
        context: &LoweringContext<'_>,
        expression: TypedExprWithID<&'a NeverToAny>,
    ) -> LoweredExpression {
        let typed_expression = context.expression(expression.id());

        self.lower_rvalue_by_id(context, expression.node().operand()).await;

        LoweredExpression::RValue(self.diverge(
            Terminator::Unreachable,
            typed_expression.span(),
            typed_expression.ty().clone(),
        ))
    }
}
