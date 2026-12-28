use rayc_hash::FxHashMap;
use rayc_ir::{
    cfg::{HandledFunction, OperationHandler, RunWith as IRRunWith},
    ir_closure::CaptureOperands,
};
use rayc_typed_ast::typed_expr::run_with::RunWith;

use crate::{
    builder::BodyBuilder,
    context::LoweringContext,
    expression::{Lower, LoweredExpression, TypedExprWithID},
};

impl<'a> Lower<TypedExprWithID<&'a RunWith>> for BodyBuilder<'_> {
    async fn lower(
        &mut self,
        context: &LoweringContext<'_>,
        expression: TypedExprWithID<&'a RunWith>,
    ) -> LoweredExpression {
        let typed_expression = context.expression(expression.id());
        let run_with = expression.node();
        let body = HandledFunction::new(
            self.ir.lowered_function(run_with.body()),
            self.lower_capture_operands(context, run_with.body()),
        );

        // The handlers share one capture layout, so one operand list serves
        // them all.
        let (handler_captures, handler_capture_drops, handler_capture_map) =
            match run_with.operation_handler_entries().next() {
                Some((_, function_id)) => {
                    assert!(
                        run_with
                            .operation_handlers()
                            .all(|handler| context.shares_capture_plan(handler, function_id)),
                        "operation handlers in one run-with expression should share a capture plan"
                    );
                    let operands = self.lower_capture_operands(context, function_id);
                    let drops = self.handler_capture_drops(context, function_id).await;

                    (operands, drops, Some(self.ir.capture_map_of(function_id)))
                }

                None => (CaptureOperands::default(), FxHashMap::default(), None),
            };

        let handlers = run_with
            .operation_handler_entries()
            .map(|(operation, typed_function_id)| {
                OperationHandler::new(
                    run_with.effect().target_id.make_global(operation),
                    self.ir.lowered_function(typed_function_id),
                    context.for_function(typed_function_id).function_effect().clone(),
                )
            })
            .collect();

        let ir_run_with = IRRunWith::new(
            run_with.effect(),
            run_with.effect_substitution().clone(),
            body,
            handler_captures,
            handler_capture_drops,
            handler_capture_map,
            handlers,
            run_with.residual_effect().clone(),
            context.for_function(run_with.body()).function_effect().clone(),
        );

        LoweredExpression::RValue(
            self.emit_invocation(
                ir_run_with.into(),
                typed_expression.span(),
                typed_expression.ty().clone(),
            )
            .await,
        )
    }
}
