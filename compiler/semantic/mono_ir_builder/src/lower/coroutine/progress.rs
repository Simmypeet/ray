//! What a `coroutine_resume` leaves behind when it returns: the state of its
//! frame, and the `coroutine_progress_t` it returns.

use rayc_coroutine_frame_layout::suspension_point::SuspensionPointID;
use rayc_mono_ir::{
    layout::coroutine::{FrameState, RowOperationKey},
    operand::Operand,
    place::Place,
    ty::CoroutineProgress,
};

use crate::{
    context::Context,
    emitter::{Block, Emitter},
};

/// The arguments of a yielded operation.
pub(in crate::lower) enum YieldArguments {
    /// One operand per argument, as a `perform` has them.
    Elements(Vec<Operand>),
    /// The whole argument tuple, as a resumed coroutine yielded it.
    Tuple(Operand),
}

impl Emitter<'_> {
    /// Ends `block` by returning a yield of `key`, an operation of this
    /// coroutine's own row.
    pub(in crate::lower) fn return_yield(
        &mut self,
        mut block: Block,
        key: &RowOperationKey,
        arguments: YieldArguments,
        ctx: &Context<'_>,
    ) {
        let progress = self.create_own_progress_temporary(ctx);
        let row_layout = ctx.coroutine_form().row_layout();
        let operation = row_layout.get_row_operation_id(key);

        let progress_tag = self.project(&progress).coroutine_progress_tag();
        self.store(&mut block, progress_tag, CoroutineProgress::yield_tag());
        let operation_tag = self.project(&progress).coroutine_progress_yield_tag();
        self.store(&mut block, operation_tag, row_layout.yield_tag(operation));

        let payload = self.project(&progress).coroutine_progress_yield_operation(operation);
        match arguments {
            YieldArguments::Elements(elements) => {
                self.initialize_tuple(&mut block, &payload, elements);
            }
            YieldArguments::Tuple(tuple) => self.store(&mut block, payload, tuple),
        }

        self.return_value(block, progress);
    }

    /// Records in the frame that the coroutine is suspended at `point`, so
    /// that the next resume enters the resume entry of `point`.
    pub(in crate::lower) fn store_suspended_state(
        &mut self,
        block: &mut Block,
        point: SuspensionPointID,
        ctx: &Context<'_>,
    ) {
        self.store_frame_state(block, FrameState::Suspended(point), ctx);
    }

    /// Records `state` in the tag of the frame.
    ///
    /// ```c
    ///     frame->state = STATE;
    /// ```
    fn store_frame_state(&mut self, block: &mut Block, state: FrameState, ctx: &Context<'_>) {
        let frame = ctx.frame();
        self.store(block, frame.state_place(self.engine()), frame.state_tag(state));
    }

    /// A new local for the progress this coroutine returns.
    fn create_own_progress_temporary(&mut self, ctx: &Context<'_>) -> Place {
        let signature = ctx.coroutine_form().signature().clone();
        self.new_progress_temporary_place(&signature)
    }

    /// Lowers a `return` of a coroutine, which completes it.
    pub(in crate::lower) fn lower_complete_coroutine(
        &mut self,
        mut block: Block,
        value: Operand,
        ctx: &Context<'_>,
    ) {
        let progress = self.create_own_progress_temporary(ctx);

        self.store_frame_state(&mut block, FrameState::Completed, ctx);
        self.store(
            &mut block,
            self.project(&progress).coroutine_progress_tag(),
            CoroutineProgress::return_tag(),
        );
        self.store(&mut block, self.project(&progress).coroutine_progress_return_payload(), value);
        self.return_value(block, progress);
    }
}
