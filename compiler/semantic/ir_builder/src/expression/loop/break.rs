use rayc_typed_ast::typed_expr::r#break::Break;

use super::LoopTarget;
use crate::{
    builder::BodyBuilder,
    context::LoweringContext,
    expression::{Lower, LoweredExpression, TypedExprWithID},
};

impl<'a> Lower<TypedExprWithID<&'a Break>> for BodyBuilder<'_> {
    async fn lower(
        &mut self,
        context: &LoweringContext<'_>,
        expression: TypedExprWithID<&'a Break>,
    ) -> LoweredExpression {
        let terminator = self.exit_loop(LoopTarget::break_target);
        let typed_expression = context.expression(expression.id());
        LoweredExpression::RValue(self.diverge(
            terminator,
            typed_expression.span(),
            typed_expression.ty().clone(),
        ))
    }
}
