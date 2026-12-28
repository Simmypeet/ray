use rayc_ir::{
    cfg::{Call as IrCall, Perform},
    ir_expr::IRExprID,
};
use rayc_typed_ast::typed_expr::call::{Call, CallTarget};

use crate::{
    builder::BodyBuilder,
    context::LoweringContext,
    expression::{Lower, LoweredExpression, TypedExprWithID},
};

impl BodyBuilder<'_> {
    async fn lower_call_arguments(
        &mut self,
        context: &LoweringContext<'_>,
        call: &Call,
    ) -> Vec<IRExprID> {
        let mut arguments = Vec::with_capacity(call.arguments().len());
        for argument in call.arguments() {
            arguments.push(self.lower_rvalue_by_id(context, *argument).await);
        }
        arguments
    }
}

impl<'a> Lower<TypedExprWithID<&'a Call>> for BodyBuilder<'_> {
    async fn lower(
        &mut self,
        context: &LoweringContext<'_>,
        expression: TypedExprWithID<&'a Call>,
    ) -> LoweredExpression {
        let typed_expression = context.expression(expression.id());
        let span = typed_expression.span();
        let ty = typed_expression.ty().clone();
        let call = expression.node();
        // Ray evaluates the callee before call arguments, then arguments from
        // left to right.
        match call.target() {
            CallTarget::Direct { function_id, subst } => {
                let arguments = self.lower_call_arguments(context, call).await;
                let call = IrCall::new_direct(*function_id, arguments, subst.clone());
                LoweredExpression::RValue(self.emit_invocation(call.into(), span, ty).await)
            }

            CallTarget::UnresolvedInstanceAssociated {
                instance,
                trait_def_id,
                trait_def_subst,
            } => {
                let arguments = self.lower_call_arguments(context, call).await;
                let call = IrCall::new_unresolved_instance_associated(
                    instance.clone(),
                    *trait_def_id,
                    trait_def_subst.clone(),
                    arguments,
                );
                LoweredExpression::RValue(self.emit_invocation(call.into(), span, ty).await)
            }

            CallTarget::EffectOperation { effect_id, operation_id, subst } => {
                let arguments = self.lower_call_arguments(context, call).await;
                let perform = Perform::new(*effect_id, *operation_id, arguments, subst.clone());
                LoweredExpression::RValue(self.emit_invocation(perform.into(), span, ty).await)
            }
        }
    }
}
