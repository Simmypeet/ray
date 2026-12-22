//! Lowers `perform` and `run ... with` in callback style, where an effect is
//! a record of callbacks that the function holds a pointer to, and an
//! operation is a call of one of them, which returns to the function.
//!
//! A function other than an operation handler receives the handler of each
//! effect of its row as a parameter after its source parameters. An operation
//! handler finds them in fields of its environment after its captures.
//!
//! A coroutine receives the handlers of its linear effects as parameters too,
//! so a linear `perform` is lowered here everywhere. It yields its other
//! operations, and a `run ... with` that suspends is in `run_with_yield.rs`.

use rayc_ir::{
    cfg::{Perform, RunWith},
    ir_expr::IRExprID,
};
use rayc_mono_ir::{
    MonoEffectInstance, MonoFunctionInstance,
    function::LocalID,
    instruction::Call,
    operand::Operand,
    place::{Place, Projection},
    rvalue::{AddressOf, Rvalue},
    ty::{AggregateType, EffectHandlerCallback, MonoType, PointerMutability},
};
use rayc_symbol::GlobalSymbolID;

use crate::{
    context::{Context, InstalledCallbackHandler},
    emitter::{Block, Emitter},
};

impl Emitter<'_> {
    /// Lowers a `perform` to a call of the callback of its operation in this
    /// function's handler of the effect, with the environment stored next to
    /// it:
    ///
    /// ```c
    /// // perform E.op(a, b)
    /// result = handler_E->op.function(handler_E->op.environment, a, b);
    /// ```
    pub(super) async fn lower_callback_perform(
        &mut self,
        block: &mut Block,
        perform: &Perform,
        result: IRExprID,
        ctx: &Context<'_>,
    ) {
        let instance = ctx.instantiate_effect(perform.effect_id(), perform.substitution()).await;
        let (fn_callee, environment) =
            self.handler_operation_callback(&instance, perform.operation_id(), ctx);

        let arguments =
            perform.arguments().iter().map(|argument| ctx.expression_operand(*argument)).collect();
        self.push_call(
            block,
            Call::builder()
                .destination(ctx.expression_place(result))
                .callee(fn_callee)
                .arguments(arguments)
                .environment(environment)
                .build(),
        );
    }

    /// The callback of `operation_id` in this function's handler of `effect`,
    /// with the environment that is its first argument.
    pub(super) fn handler_operation_callback(
        &self,
        effect: &MonoEffectInstance,
        operation_id: GlobalSymbolID,
        ctx: &Context<'_>,
    ) -> (Operand, Operand) {
        let handler_pointer = ctx.handler_place(effect);
        let handler = self.project(&handler_pointer).dereference();
        let projector = self.project(&handler);

        (
            Operand::Copy(projector.operation_record_function_pointer(operation_id)),
            Operand::Copy(projector.operation_record_environment(operation_id)),
        )
    }

    /// Lowers a `run ... with` to a call of its body, a thunk lowered on its
    /// own, with the handler record built in place of this function's handler
    /// of the handled effect:
    ///
    /// ```c
    /// // run { body } with E { op(x) { clause } }
    /// const E_handler_t *handler_pointer = ...;  // lower_effect_handler_pointer
    ///
    /// // The body takes its environment by value, then one handler per effect
    /// // of its row: the record for `E`, and this function's own for the
    /// // others.
    /// body_env_t body_env = { capture_0, ... };
    /// result = body_thunk(body_env, handler_pointer, handler_F);
    ///
    /// drop(handler_env.capture_n); ...;          // drop_handler_captures
    /// ```
    ///
    /// where the body is
    ///
    /// ```c
    /// R body_thunk(body_env_t env, const E_handler_t *handler_E, const F_handler_t *handler_F);
    /// ```
    pub(super) async fn lower_callback_run_with(
        &mut self,
        mut block: Block,
        run_with: &RunWith,
        result: IRExprID,
        ctx: &Context<'_>,
    ) -> Block {
        let instance = ctx.instantiate_effect(run_with.effect_id(), run_with.substitution()).await;
        let (installed, handler_environment) =
            self.lower_handler(&mut block, run_with, instance, ctx).await;

        let body_id = run_with.body().function_id();
        let body_signature = ctx.sibling_signature(body_id).await;
        let body_environment = ctx.function_environment_layout(body_id).await;
        let environment = self.emit_environment_value(
            &mut block,
            run_with.body().captures(),
            &body_environment,
            ctx,
        );

        let handler_records =
            ctx.get_handler_record_operands_for_run_with_body(&body_signature, &installed);

        let callee = Operand::Function(MonoFunctionInstance::Body(ctx.sibling_body(body_id)));
        self.push_call(
            &mut block,
            Call::builder()
                .destination(ctx.expression_place(result))
                .callee(callee)
                .arguments(Vec::new())
                .handler_records(handler_records)
                .environment(environment)
                .build(),
        );

        // The handlers only borrow their shared captures, so they are dropped
        // once the handled body has returned.
        if let Some(environment) = handler_environment {
            let environment = self.local_place(environment);
            block = self.drop_handler_captures(block, run_with, &environment, ctx).await;
        }

        block
    }

    /// Drops the captures stored in a handler environment, in reverse order,
    /// with the dictionaries memory analysis selected for them. The clauses
    /// only borrow their captures, so this runs once the body has returned:
    ///
    /// ```c
    /// drop(handler_env.capture_n); ...; drop(handler_env.capture_0);
    /// ```
    pub(super) async fn drop_handler_captures(
        &mut self,
        mut block: Block,
        run_with: &RunWith,
        environment: &Place,
        ctx: &Context<'_>,
    ) -> Block {
        let drops = run_with.handler_capture_drops();

        // `Drop.drop` returns unit, which is itself unused, so every call
        // writes to one scratch temporary.
        let destination = self.new_unit_place();

        // Drop the captures in reverse order of the capture map. The handler
        // records of the environment need no drop.
        let capture_map_id =
            run_with.handler_capture_map().expect("an environment comes from a capture map");
        let environment_layout = ctx.capture_environment_layout(capture_map_id).await;
        for capture in environment_layout.capture_ids().rev() {
            let drop_instance = drops
                .get(&capture)
                .expect("memory analysis selects a Drop dictionary for every handler capture");
            let capture = self.project(environment).environment_capture(capture);
            block = self.lower_drop(block, capture, drop_instance, destination.clone()).await;
        }

        block
    }

    /// Builds the handler record of a `run ... with` on the stack with the
    /// environment its clauses share, and returns both. An environment that
    /// holds nothing has no local.
    ///
    /// ```c
    /// // The captures of the clauses, then the handlers of the effects they
    /// // perform.
    /// handler_env_t handler_env = { capture_0, ..., handler_F };
    /// <emit_handler_record>
    /// ```
    async fn lower_handler(
        &mut self,
        block: &mut Block,
        run_with: &RunWith,
        effect: MonoEffectInstance,
        ctx: &Context<'_>,
    ) -> (InstalledCallbackHandler, Option<LocalID>) {
        let (environment, shared_environment) = match run_with.handler_capture_map() {
            Some(capture_map_id) => {
                let layout = ctx.capture_environment_layout(capture_map_id).await;
                self.emit_environment(block, run_with.handler_captures(), &layout, ctx)
            }
            None => (None, self.null_environment_pointer()),
        };
        let installed = self.emit_handler_record(block, run_with, effect, &shared_environment, ctx);

        (installed, environment)
    }

    /// Builds the handler record of a `run ... with` in a new local, whose
    /// clauses share the environment that `environment` points to:
    ///
    /// ```c
    /// // One callback per operation, each with the shared environment.
    /// E_handler_t handler = { .op = { .environment = environment, .function = op_handler } };
    /// const E_handler_t *handler_pointer = &handler;
    /// ```
    pub(super) fn emit_handler_record(
        &mut self,
        block: &mut Block,
        run_with: &RunWith,
        effect: MonoEffectInstance,
        environment: &Operand,
        ctx: &Context<'_>,
    ) -> InstalledCallbackHandler {
        let engine = self.engine();
        let aggregate =
            AggregateType::EffectHandlerCallback(EffectHandlerCallback::new(effect.clone()));
        let handler_type = MonoType::new_aggregate(aggregate, engine);
        let handler = self.new_temporary_place(handler_type.clone());

        let members = Self::handler_members(run_with, environment, ctx);
        self.initialize_aggregate(block, &handler, members);

        let pointer_type = MonoType::new_pointer(handler_type, PointerMutability::Const, engine);
        let address = AddressOf::new(handler, PointerMutability::Const);
        let pointer = self.bind(block, pointer_type, Rvalue::AddressOf(address));

        InstalledCallbackHandler::new(effect, pointer.into())
    }

    /// The members of a handler record, two per clause. Each clause is:
    ///
    /// ```c
    /// T op_handler(void *env, X x); // its handlers are in `env`, after the captures
    /// ```
    fn handler_members(
        run_with: &RunWith,
        environment: &Operand,
        ctx: &Context<'_>,
    ) -> Vec<(Projection, Operand)> {
        let mut members = Vec::with_capacity(run_with.handlers().len() * 2);
        for handler in run_with.handlers() {
            let capture_map_id =
                run_with.handler_capture_map().expect("clauses share a capture map");
            ctx.assert_function_uses_capture_environment(handler.function_id(), capture_map_id);

            let operation = handler.operation_id();
            let function = Operand::Function(MonoFunctionInstance::Body(
                ctx.sibling_body(handler.function_id()),
            ));
            members.push((
                Projection::OperationRecordEnvironmentField(operation),
                environment.clone(),
            ));
            members.push((Projection::OperationRecordFunctionPointerField(operation), function));
        }

        members
    }
}
