use rayc_ir::cfg::Terminator;
use rayc_typed_ast::typed_expr::r#return::Return;

use crate::{
    builder::BodyBuilder,
    context::LoweringContext,
    expression::{Lower, LoweredExpression, TypedExprWithID},
};

impl<'a> Lower<TypedExprWithID<&'a Return>> for BodyBuilder<'_> {
    async fn lower(
        &mut self,
        context: &LoweringContext<'_>,
        expression: TypedExprWithID<&'a Return>,
    ) -> LoweredExpression {
        let value = match expression.node().value() {
            Some(value) => Some(self.lower_rvalue_by_id(context, value).await),
            None => None,
        };

        self.unwind_all_scopes();
        let typed_expression = context.expression(expression.id());
        LoweredExpression::RValue(self.diverge(
            Terminator::Return(value),
            typed_expression.span(),
            typed_expression.ty().clone(),
        ))
    }
}
