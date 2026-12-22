use rayc_ir::{
    cfg::{BlockID as IRBlockID, Handle},
    ir_expr::IRExprID,
};
use rayc_mono_ir::{
    cfg::{BlockID, Terminator},
    layout::coroutine::{RowOperationID, RowOperationKey},
    operand::Operand,
    place::FieldIndex,
};

use super::poll::{PollLoop, PollSite, Resumee, continuation_frame_field};
use crate::{context::Context, emitter::Emitter};

impl Emitter<'_> {
    /// Lowers a `handle`: resumes the continuation in a poll loop, enters the
    /// clause of each operation it handles, and forwards the others. The
    /// return block receives what the coroutine returned in `result`.
    pub(super) async fn lower_handle(
        &mut self,
        source_block: IRBlockID,
        handle: &Handle,
        result: IRExprID,
        ctx: &Context<'_>,
    ) {
        // Resume the continuation with the value.
        let instance =
            self.resolver().resolve_coroutine_dictionary(handle.coroutine_instance()).await;
        let resumee = Resumee::Continuation {
            continuation: ctx.expression_place(handle.continuation()),
            continuation_type: ctx.expression_type(handle.continuation()).clone(),
            value: ctx.expression_operand(handle.value()),
            value_type: ctx.expression_type(handle.value()).clone(),
        };
        let poll = self.begin_poll(PollSite::of(source_block, ctx), instance, resumee, ctx).await;

        // A completed coroutine gives its value to the return block.
        let done = ctx.block(handle.return_block());
        let destination = ctx.expression_place(result);
        let return_arm = self.return_arm(&poll, destination, done);

        // Each clause handles its operation.
        let mut handled = Vec::with_capacity(handle.clauses().len());
        for (operation_id, block) in handle.clauses() {
            let effect = ctx.lower_handled_effect(handle, operation_id).await;
            let operation = poll.row_operation(&RowOperationKey::new(operation_id, effect));
            let arm = self.clause_arm(block, &poll, operation, ctx).await;
            handled.push((operation, arm));
        }

        self.finish_poll(&poll, return_arm, &handled, ctx);
    }

    /// Creates the arm that enters the clause `block` with the arguments of
    /// `operation` and a new continuation that waits for its result.
    async fn clause_arm(
        &mut self,
        block: IRBlockID,
        poll: &PollLoop,
        operation: RowOperationID,
        ctx: &Context<'_>,
    ) -> BlockID {
        let edge = ctx.block(block);
        let arguments = self.yielded_arguments(poll, operation);
        let (continuation, received) =
            ctx.source_block_params(block).split_last().expect("a clause receives a continuation");

        let mut stores = Vec::with_capacity(received.len() + 1);
        for (index, argument) in received.iter().enumerate() {
            let value = self.project(&arguments).tuple_field(FieldIndex::from_usize(index));
            stores.push((ctx.expression_place(*argument), Operand::Copy(value)));
        }

        // The only field of a continuation is the pointer to the resumed frame.
        let continuation_type = ctx.expression_type(*continuation);
        let (field, _) = continuation_frame_field(self.resolver(), continuation_type).await;
        let place = self.project(&ctx.expression_place(*continuation)).struct_field(field);
        stores.push((place, Operand::Copy(poll.frame_pointer().clone())));

        self.in_new_block(|emit| {
            for (destination, operand) in stores {
                emit.store_at_cursor(destination, operand);
            }

            emit.set_terminator(Terminator::Goto(edge));
        })
    }
}
