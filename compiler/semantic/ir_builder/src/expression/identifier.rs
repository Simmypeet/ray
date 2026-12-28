use rayc_typed_ast::typed_expr::identifier::Identifier;

use crate::{
    builder::BodyBuilder,
    context::LoweringContext,
    expression::{Lower, LoweredExpression, TypedExprWithID},
};

impl<'a> Lower<TypedExprWithID<&'a Identifier>> for BodyBuilder<'_> {
    async fn lower(
        &mut self,
        context: &LoweringContext<'_>,
        expression: TypedExprWithID<&'a Identifier>,
    ) -> LoweredExpression {
        LoweredExpression::LValue(
            self.name_binding_to_address(context, expression.node().name_binding_id()),
        )
    }
}
