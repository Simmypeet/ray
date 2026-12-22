use qbice::storage::intern::Interned;
use rayc_coroutine_frame_layout::savable::Savable;
use rayc_ir::{cfg::Call as IRCall, ir_expr::IRExprID};
use rayc_mono_ir::{
    MonoCoroutineInstance,
    place::{FieldIndex, Place},
    rvalue::Rvalue,
    ty::MonoType,
};

use super::{forward::Forwarding, next::Next, poll::ResumeValue, suspension::OpenSuspension};
use crate::{
    context::Context,
    emitter::{Block, Emitter},
};

impl Emitter<'_> {
    /// The coroutine `call` resumes, if it calls a continuation.
    pub(super) async fn resumed_continuation(
        &self,
        call: &IRCall,
    ) -> Option<MonoCoroutineInstance> {
        let dictionary = call.target().dispatch_instance()?;
        self.resolver().resolve_continuation_dictionary(dictionary).await
    }

    /// The type of the frame that the callee of `call` runs in, when `call`
    /// suspends and is not a call of a continuation: the caller holds that
    /// frame while it waits.
    pub(super) async fn callee_frame_type(&self, call: &IRCall) -> Interned<MonoType> {
        let coroutine_ty = call
            .coroutine_ty(self.engine())
            .await
            .expect("a call of an `extern def` does not suspend");
        self.resolver().lower_type(&coroutine_ty).await
    }

    /// Calls a continuation: resumes it with the only element of the argument
    /// tuple of `Def.call` in a poll loop, and continues in `next` with its
    /// result.
    pub(super) async fn lower_continuation_call(
        &mut self,
        block: Block,
        call: &IRCall,
        instance: MonoCoroutineInstance,
        suspension: Option<OpenSuspension>,
        next: Next,
        ctx: &Context<'_>,
    ) {
        let [continuation, tuple] = call.arguments() else {
            panic!("`Def.call` receives the continuation and an argument tuple")
        };

        let pointer = self.continuation_frame_pointer(*continuation, ctx).await;
        let forwarding = Forwarding::of(suspension.as_ref(), ctx);
        let (header, after_resume) = self
            .create_loop_header_and_resume(
                instance,
                Rvalue::Use(pointer.into()),
                forwarding,
                None,
                ctx,
            )
            .await;

        // Resume the continuation with the only element of the tuple.
        let value_type = ctx.expression_type(*tuple).assert_as_tuple().fields()[0].clone();
        let value = self.project(&ctx.expression_place(*tuple)).tuple_field(FieldIndex::new(0));
        let value = ResumeValue::new(value, value_type);
        self.enter_loop(block, suspension, &header, value, ctx);

        // Forward every operation until it returns.
        let returned = self.finish_loop(after_resume, &header, &[], ctx);
        self.continue_with(returned, next, header.return_value(self.engine()), ctx);
    }

    /// The member of the continuation that `continuation` evaluates to that
    /// points to its frame, which is its only field.
    pub(super) async fn continuation_frame_pointer(
        &self,
        continuation: IRExprID,
        ctx: &Context<'_>,
    ) -> Place {
        let ty = ctx.expression_type(continuation);
        let layout = self.resolver().struct_layout(ty.assert_as_struct()).await;
        let mut fields = layout.fields().keys();
        let (Some(field), None) = (fields.next(), fields.next()) else {
            panic!("`core.Continuation` should only hold the frame pointer")
        };

        self.project(&ctx.expression_place(continuation)).struct_field(*field)
    }

    pub(super) async fn lower_new_frame_call(
        &mut self,
        mut block: Block,
        suspension: OpenSuspension,
        call: &IRCall,
        next: Next,
        ctx: &Context<'_>,
    ) {
        let suspension_point = suspension.point();
        let frame_type = self.callee_frame_type(call).await;
        let instance = frame_type.assert_as_coroutine_frame().clone();

        // Create the frame of the callee where this coroutine holds what it
        // waits for, in a box if it is boxed.
        self.allocate_frame_box(&mut block, Savable::ChildFrame(suspension_point), ctx);
        let frame = ctx.child_frame_place(suspension_point);
        let arguments = call.arguments().iter().map(|argument| ctx.expression_place(*argument));
        self.initialize_coroutine(&mut block, &frame, &instance, arguments).await;

        // Resume the new frame until it returns, forwarding every operation.
        let (header, after_resume) = self
            .create_loop_header_and_resume(
                instance,
                frame.into_mutable_address_of(),
                Forwarding::YieldOut,
                None,
                ctx,
            )
            .await;
        let value = ResumeValue::unit(self.engine());
        self.enter_loop(block, Some(suspension), &header, value, ctx);
        let mut returned = self.finish_loop(after_resume, &header, &[], ctx);

        // The result may share memory with the member that points to the box,
        // so the box is freed first.
        self.free_frame_box(&mut returned, Savable::ChildFrame(suspension_point), ctx);
        self.continue_with(returned, next, header.return_value(self.engine()), ctx);
    }
}
