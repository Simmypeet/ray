use rayc_ir::ir_expr::{IRExpr, IRExprKind, ref_of::RefOf as IrRefOf};
use rayc_typed_ast::typed_expr::ref_of::RefOf;

use crate::{
    builder::BodyBuilder,
    context::LoweringContext,
    expression::{Lower, LoweredExpression, TypedExprWithID},
};

impl<'a> Lower<TypedExprWithID<&'a RefOf>> for BodyBuilder<'_> {
    async fn lower(
        &mut self,
        context: &LoweringContext<'_>,
        expression: TypedExprWithID<&'a RefOf>,
    ) -> LoweredExpression {
        let typed_expression = context.expression(expression.id());
        let span = typed_expression.span();
        let ty = typed_expression.ty().clone();
        let reference = expression.node();
        // only the receiver of a method call may borrow an rvalue, which
        // lives in a temporary
        let lowered = self.lower_by_id(context, reference.pointee()).await;
        let address = self.lower_to_address_or_temporary(context, reference.pointee(), lowered);
        LoweredExpression::RValue(self.emit_expression(IRExpr::new(
            IRExprKind::RefOf(IrRefOf::new(address)),
            span,
            ty,
        )))
    }
}
