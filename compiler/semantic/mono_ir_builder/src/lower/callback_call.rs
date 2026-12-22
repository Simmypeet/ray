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
    lower::poll::PollSite,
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

        self.push_call_at_cursor(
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
        call: &IRCall,
        result: IRExprID,
        ctx: &Context<'_>,
    ) {
        if self.try_lower_intrinsic_call(call, result, ctx).await {
            return;
        }

        let arguments = call
            .arguments()
            .iter()
            .map(|argument| ctx.expression_operand(*argument))
            .collect::<Vec<_>>();

        let resolver = self.resolver();
        let destination = ctx.expression_place(result);
        match call.target() {
            CallTarget::Direct { function_id, subst } => {
                let mut substitution = subst.clone();
                ctx.apply_owner_substitution(&mut substitution).await;
                let callee = resolver.direct_callee(*function_id, substitution).await;
                self.lower_direct_call_in_callback_style(callee, arguments, destination, ctx).await;
            }
            CallTarget::UnresolvedInstanceAssociated {
                instance,
                trait_def_id,
                trait_def_subst,
            } => {
                let callee =
                    resolver.resolve_instance_call(instance, *trait_def_id, trait_def_subst).await;

                self.lower_instance_call_in_callback_style(
                    call,
                    callee,
                    arguments,
                    destination,
                    result,
                    ctx,
                )
                .await;
            }
        }
    }

    /// Calls what an instance call resolved to.
    async fn lower_instance_call_in_callback_style(
        &mut self,
        call: &IRCall,
        callee: InstanceCallable,
        arguments: Vec<Operand>,
        destination: Place,
        result: IRExprID,
        ctx: &Context<'_>,
    ) {
        match callee {
            InstanceCallable::Definition(callee) => {
                let callee = callee.into();
                self.lower_direct_call_in_callback_style(callee, arguments, destination, ctx).await;
            }
            InstanceCallable::Closure(instance, signature) => {
                self.lower_closure_call_in_callback_style(call, instance, &signature, result, ctx);
            }
            InstanceCallable::TupleDrop(element_instances) => {
                assert_eq!(call.arguments().len(), 1);
                let tuple = ctx.expression_place(call.arguments()[0]);
                let block = self.take_cursor();
                let block =
                    self.lower_tuple_drop(block, &tuple, &element_instances, destination).await;
                self.set_cursor(block);
            }
            InstanceCallable::ClosureDrop(captures) => {
                assert_eq!(call.arguments().len(), 1);
                let closure = ctx.expression_place(call.arguments()[0]);
                let block = self.take_cursor();
                let block = self.lower_closure_drop(block, &closure, &captures, destination).await;
                self.set_cursor(block);
            }
            InstanceCallable::NominalDrop(instance) => {
                assert_eq!(call.arguments().len(), 1);
                let mut block = self.take_cursor();
                self.lower_nominal_drop_call(&mut block, instance, arguments, destination);
                self.set_cursor(block);
            }
            // The drop switches on the state of the frame, and what follows
            // it continues in a new block.
            InstanceCallable::CoroutineDrop { coroutine, upvars } => {
                assert_eq!(call.arguments().len(), 1);
                let frame = ctx.expression_place(call.arguments()[0]);
                let block = self.take_cursor();
                let block = self
                    .lower_coroutine_drop_call(block, &frame, &coroutine, &upvars, destination)
                    .await;
                self.set_cursor(block);
            }
            // The call has blocks of its own, and what follows it continues
            // in a new one.
            InstanceCallable::Continuation(instance) => {
                let done = self.create_block();
                self.lower_continuation_call(
                    call,
                    instance,
                    PollSite::Inline,
                    destination,
                    done,
                    ctx,
                )
                .await;
                self.select_block(done);
            }
            // The arguments have already been evaluated by their own IR
            // expressions. A built-in no-op Drop call emits no instruction.
            InstanceCallable::NoOp => {}
        }
    }

    /// Calls `callee`, a definition function or an `extern def`, passing on
    /// this function's handlers.
    pub(crate) async fn lower_direct_call_in_callback_style(
        &mut self,
        callee: MonoFunctionInstance,
        arguments: Vec<Operand>,
        destination: Place,
        ctx: &Context<'_>,
    ) {
        let callee_signature = self.resolver().function_signature(&callee).await;
        let handler_records = ctx.get_handler_record_operands_for_signature(&callee_signature);

        let mut block = self.take_cursor();
        self.lower_call_with_args(&mut block, callee, arguments, handler_records, destination)
            .await;
        self.set_cursor(block);
    }
}
