use rayc_coroutine_frame_layout::suspension_point::SuspensionPointID;
use rayc_ir::{
    cfg::{Invocation, Invoke},
    ir_expr::IRExprID,
};

use super::poll::PollSite;
use crate::{context::Context, emitter::Emitter};

impl Emitter<'_> {
    /// Lowers a suspension point of a coroutine, according to what it waits
    /// for. The resume block receives the value in `result`.
    pub(super) async fn lower_suspension(
        &mut self,
        point: SuspensionPointID,
        invoke: &Invoke,
        result: IRExprID,
        ctx: &Context<'_>,
    ) {
        let done = ctx.block(invoke.resume_block());
        let destination = ctx.expression_place(result);

        match invoke.invocation() {
            Invocation::Perform(perform) => {
                self.lower_yield_perform(point, perform, invoke, result, ctx).await;
            }
            Invocation::Call(call) => {
                assert!(self.intrinsic_callee(call).is_none(), "an intrinsic call never suspends");

                // A continuation already has its frame somewhere else, while
                // any other callee gets a new one in this coroutine's frame.
                if let Some(instance) = self.resumed_continuation(call).await {
                    let site = PollSite::Suspending(point);
                    self.lower_continuation_call(call, instance, site, destination, done, ctx)
                        .await;
                } else {
                    self.lower_new_frame_call(point, call, destination, done, ctx).await;
                }
            }
            Invocation::RunWith(run_with) => {
                self.lower_run_with_suspension(point, run_with, destination, done, ctx).await;
            }
        }
    }
}
