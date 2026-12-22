use rayc_ir::{
    cfg::{Call as IRCall, CallTarget},
    ir_expr::IRExprID,
};
use rayc_mono_ir::{
    MonoBodyInstance, MonoFunctionInstance, MonoGeneratedAdtDropInstance,
    instruction::Call,
    operand::Operand,
    place::{FieldIndex, Place},
    ty::FunctionSignature,
};

use crate::{
    context::Context,
    emitter::{Block, Emitter},
    lower::next::Next,
    resolver::InstanceCallable,
};

impl Emitter<'_> {
    /// Calls a generated nominal Drop function. The function itself is
    /// discovered and lowered by the backend worklist.
    pub(crate) fn lower_nominal_drop_call(
        &mut self,
        block: &mut Block,
        instance: MonoGeneratedAdtDropInstance,
        arguments: Vec<Operand>,
        destination: Place,
    ) {
        self.push_call(
            block,
            Call::builder()
                .destination(destination)
                .callee(Operand::Function(MonoFunctionInstance::NominalDrop(instance)))
                .arguments(arguments)
                .build(),
        );
    }

    /// Calls a nominal closure with its inline environment and expanded Args
    /// tuple.
    fn lower_closure_call_in_callback_style(
        &mut self,
        block: &mut Block,
        call: &IRCall,
        instance: MonoBodyInstance,
        signature: &FunctionSignature,
        result: IRExprID,
        ctx: &Context<'_>,
    ) {
        // Def.call receives the nominal value and one evaluated Args tuple.
        let [environment, tuple] = call.arguments() else {
            panic!("`Def.call` receives the closure and an argument tuple")
        };

        // The closure value is the environment that the body receives.
        let tuple_type = ctx.expression_type(*tuple);
        let tuple_type = tuple_type.assert_as_tuple();

        // Project the tuple temporary so argument expressions run once.
        let tuple = ctx.expression_place(*tuple);
        let arguments = (0..tuple_type.len())
            .map(|index| {
                Operand::Copy(self.project(&tuple).tuple_field(FieldIndex::from_usize(index)))
            })
            .collect();

        // Resolve handlers at the call site, outside the capture storage.
        let handler_records = ctx.get_handler_record_operands_for_signature(signature);
        let callee = Operand::Function(MonoFunctionInstance::Body(instance));

        self.push_call(
            block,
            Call::builder()
                .destination(ctx.expression_place(result))
                .callee(callee)
                .arguments(arguments)
                .environment(Operand::Copy(ctx.expression_place(*environment)))
                .handler_records(handler_records)
                .build(),
        );
    }

    pub(super) async fn lower_call_in_callback_style(
        &mut self,
        mut block: Block,
        call: &IRCall,
        result: IRExprID,
        ctx: &Context<'_>,
    ) -> Block {
        if self.try_lower_intrinsic_call(&mut block, call, result, ctx).await {
            return block;
        }

        let arguments = call
            .arguments()
            .iter()
            .map(|argument| ctx.expression_operand(*argument))
            .collect::<Vec<_>>();

        let resolver = self.resolver();
        match call.target() {
            CallTarget::Direct { function_id, subst } => {
                let mut substitution = subst.clone();
                ctx.apply_owner_substitution(&mut substitution).await;
                let callee = resolver.direct_callee(*function_id, substitution).await;
                self.lower_direct_call_in_callback_style(
                    &mut block,
                    callee,
                    arguments,
                    ctx.expression_place(result),
                    ctx,
                )
                .await;
                block
            }
            CallTarget::UnresolvedInstanceAssociated {
                instance,
                trait_def_id,
                trait_def_subst,
            } => {
                let callee =
                    resolver.resolve_instance_call(instance, *trait_def_id, trait_def_subst).await;

                self.lower_instance_call_in_callback_style(
                    block, call, callee, arguments, result, ctx,
                )
                .await
            }
        }
    }

    /// Calls what an instance call resolved to.
    async fn lower_instance_call_in_callback_style(
        &mut self,
        mut block: Block,
        call: &IRCall,
        callee: InstanceCallable,
        arguments: Vec<Operand>,
        result: IRExprID,
        ctx: &Context<'_>,
    ) -> Block {
        let destination = ctx.expression_place(result);
        match callee {
            InstanceCallable::Definition(callee) => {
                let callee = callee.into();
                self.lower_direct_call_in_callback_style(
                    &mut block,
                    callee,
                    arguments,
                    destination,
                    ctx,
                )
                .await;
                block
            }
            InstanceCallable::Closure(instance, signature) => {
                self.lower_closure_call_in_callback_style(
                    &mut block, call, instance, &signature, result, ctx,
                );
                block
            }
            InstanceCallable::TupleDrop(element_instances) => {
                assert_eq!(call.arguments().len(), 1);
                let tuple = ctx.expression_place(call.arguments()[0]);
                self.lower_tuple_drop(block, &tuple, &element_instances, destination).await
            }
            InstanceCallable::ClosureDrop(captures) => {
                assert_eq!(call.arguments().len(), 1);
                let closure = ctx.expression_place(call.arguments()[0]);
                self.lower_closure_drop(block, &closure, &captures, destination).await
            }
            InstanceCallable::NominalDrop(instance) => {
                assert_eq!(call.arguments().len(), 1);
                self.lower_nominal_drop_call(&mut block, instance, arguments, destination);
                block
            }
            InstanceCallable::CoroutineDrop { coroutine, upvars } => {
                assert_eq!(call.arguments().len(), 1);
                let frame = ctx.expression_place(call.arguments()[0]);
                self.lower_coroutine_drop_call(block, &frame, &coroutine, &upvars, destination)
                    .await
            }
            InstanceCallable::Continuation(instance) => {
                let done = self.new_block();
                let next = Next::new(result, done.label());
                self.lower_continuation_call(block, call, instance, None, next, ctx).await;
                done
            }
            // The arguments have already been evaluated by their own IR
            // expressions. A built-in no-op Drop call emits no instruction.
            InstanceCallable::NoOp => block,
        }
    }

    /// Calls `callee`, a definition function or an `extern def`, passing on
    /// this function's handlers.
    pub(crate) async fn lower_direct_call_in_callback_style(
        &mut self,
        block: &mut Block,
        callee: MonoFunctionInstance,
        arguments: Vec<Operand>,
        destination: Place,
        ctx: &Context<'_>,
    ) {
        let callee_signature = self.resolver().function_signature(&callee).await;
        let handler_records = ctx.get_handler_record_operands_for_signature(&callee_signature);

        self.lower_call_with_args(block, callee, arguments, handler_records, destination).await;
    }
}
