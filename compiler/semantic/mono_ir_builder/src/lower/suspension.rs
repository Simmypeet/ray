use rayc_coroutine_frame_layout::suspension_point::SuspensionPointID;
use rayc_ir::cfg::Invocation;

use super::next::Next;
use crate::{
    context::Context,
    emitter::{Block, Emitter},
};

/// A suspension point being lowered, whose resumed block is yet to be filled.
pub(super) struct OpenSuspension {
    point: SuspensionPointID,
    /// The block that the dispatch enters once the function is resumed.
    resumed: Block,
}

impl OpenSuspension {
    pub(super) const fn new(point: SuspensionPointID, resumed: Block) -> Self {
        Self { point, resumed }
    }

    pub(super) const fn point(&self) -> SuspensionPointID { self.point }

    pub(super) const fn into_resumed(self) -> Block { self.resumed }
}

impl Emitter<'_> {
    /// Lowers a suspension point of a coroutine, according to what it waits
    /// for, and continues in `next` with the result.
    pub(super) async fn lower_suspension(
        &mut self,
        block: Block,
        suspension: OpenSuspension,
        invocation: &Invocation,
        next: Next,
        ctx: &Context<'_>,
    ) {
        match invocation {
            Invocation::Perform(perform) => {
                self.yield_operation(block, suspension.point(), perform, ctx).await;
                self.receive_resume_value(suspension.into_resumed(), next, ctx);
            }
            Invocation::Call(call) => {
                assert!(self.intrinsic_callee(call).is_none(), "an intrinsic call never suspends");

                // A continuation already has its frame somewhere else, while
                // any other callee gets a new one in this coroutine's frame.
                if let Some(instance) = self.resumed_continuation(call).await {
                    self.lower_continuation_call(
                        block,
                        call,
                        instance,
                        Some(suspension),
                        next,
                        ctx,
                    )
                    .await;
                } else {
                    self.lower_new_frame_call(block, suspension, call, next, ctx).await;
                }
            }
            Invocation::RunWith(run_with) => {
                self.lower_run_with_suspension(block, suspension, run_with, next, ctx).await;
            }
        }
    }
}
