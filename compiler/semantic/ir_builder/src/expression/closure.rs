use rayc_ir::ir_expr::{IRExpr, IRExprKind, closure::Closure as IrClosure};
use rayc_typed_ast::typed_expr::closure::Closure;

use crate::{
    builder::BodyBuilder,
    context::LoweringContext,
    expression::{Lower, LoweredExpression, TypedExprWithID},
};

impl<'a> Lower<TypedExprWithID<&'a Closure>> for BodyBuilder<'_> {
    async fn lower(
        &mut self,
        context: &LoweringContext<'_>,
        expression: TypedExprWithID<&'a Closure>,
    ) -> LoweredExpression {
        let typed_expression = context.expression(expression.id());
        let closure = expression.node();
        let closure_view = typed_expression.ty().unwrap_as_closure_view();

        assert_eq!(
            context.closure_function(closure_view.local_closure_id()),
            Some(closure.function_id())
        );

        let function_id = self.ir.lowered_function(closure.function_id());
        self.ir.register_closure(closure_view.local_closure_id(), function_id);
        let captures = self.lower_capture_operands(context, closure.function_id());

        LoweredExpression::RValue(self.emit_expression(IRExpr::new(
            IRExprKind::Closure(IrClosure::new(function_id, captures)),
            typed_expression.span(),
            typed_expression.ty().clone(),
        )))
    }
}
