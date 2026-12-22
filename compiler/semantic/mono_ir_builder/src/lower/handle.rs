use rayc_ir::cfg::{BlockID as IRBlockID, Handle};
use rayc_mono_ir::{
    layout::coroutine::{RowOperationID, RowOperationKey},
    place::FieldIndex,
    rvalue::Rvalue,
};

use super::{
    forward::Forwarding,
    next::Next,
    poll::{LoopHeader, ResumeValue},
    suspension::OpenSuspension,
};
use crate::{
    context::Context,
    emitter::{Block, Emitter, Label},
};

impl Emitter<'_> {
    /// Lowers a `handle`: resumes the continuation in a poll loop, enters the
    /// clause of each operation it handles, and forwards the others. Continues
    /// in `next` with what the coroutine returned.
    pub(super) async fn lower_handle(
        &mut self,
        block: Block,
        suspension: Option<OpenSuspension>,
        handle: &Handle,
        next: Next,
        ctx: &Context<'_>,
    ) {
        // Resume the continuation with the value.
        let instance =
            self.resolver().resolve_coroutine_dictionary(handle.coroutine_instance()).await;
        let pointer = self.continuation_frame_pointer(handle.continuation(), ctx).await;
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

        let value_type = ctx.expression_type(handle.value()).clone();
        let value = ResumeValue::new(ctx.expression_operand(handle.value()), value_type);
        self.enter_loop(block, suspension, &header, value, ctx);

        // Each clause handles its operation.
        let mut handled = Vec::with_capacity(handle.clauses().len());
        for (operation_id, block) in handle.clauses() {
            let effect = ctx.lower_handled_effect(handle, operation_id).await;
            let operation = header.row_operation(&RowOperationKey::new(operation_id, effect));
            let arm = self.clause_arm(block, &header, operation, ctx).await;
            handled.push((operation, arm));
        }

        let returned = self.finish_loop(after_resume, &header, &handled, ctx);
        self.continue_with(returned, next, header.return_value(self.engine()), ctx);
    }

    /// Creates the arm that enters the clause `clause` with the arguments of
    /// `operation` and a new continuation that waits for its result.
    async fn clause_arm(
        &mut self,
        clause: IRBlockID,
        header: &LoopHeader,
        operation: RowOperationID,
        ctx: &Context<'_>,
    ) -> Label {
        let mut block = self.new_block();
        let label = block.label();
        let (continuation, received) =
            ctx.source_block_params(clause).split_last().expect("a clause receives a continuation");

        let arguments = header.yielded_arguments(operation, self.engine());
        for (index, argument) in received.iter().enumerate() {
            let value = self.project(&arguments).tuple_field(FieldIndex::from_usize(index));
            self.store(&mut block, ctx.expression_place(*argument), value);
        }

        let pointer = self.continuation_frame_pointer(*continuation, ctx).await;
        self.store(&mut block, pointer, header.coroutine_frame_pointer().clone());

        self.goto(block, ctx.get_label_of_source_block(clause));
        label
    }
}
