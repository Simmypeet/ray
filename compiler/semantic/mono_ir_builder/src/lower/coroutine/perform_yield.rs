//! ```c
//! block<S>:
//!     frame->state = CORRESPONDING_SUSPENSION_POINT<S>;
//!     progress = { YIELD, { op_tag, args } };
//!     return progress;
//!
//! resumed_<S>:
//!     result = args.member;
//!     goto done_<S>;  
//!
//! done_<S>:          // next source block after the suspension point
//!     ...
//! ```

use rayc_coroutine_frame_layout::suspension_point::SuspensionPointID;
use rayc_ir::cfg::Perform;
use rayc_mono_ir::layout::coroutine::RowOperationKey;

use super::YieldArguments;
use crate::{
    context::Context,
    emitter::{Block, Emitter},
    lower::next::Next,
};

impl Emitter<'_> {
    pub(in crate::lower) async fn yield_operation(
        &mut self,
        mut block: Block,
        point: SuspensionPointID,
        perform: &Perform,
        ctx: &Context<'_>,
    ) {
        let effect = ctx.instantiate_effect(perform.effect_id(), perform.substitution()).await;
        let key = RowOperationKey::new(perform.operation_id(), effect);
        let arguments =
            perform.arguments().iter().map(|argument| ctx.expression_operand(*argument)).collect();

        self.store_suspended_state(&mut block, point, ctx);
        self.return_yield(block, &key, YieldArguments::Elements(arguments), ctx);
    }

    pub(in crate::lower) fn receive_resume_value(
        &mut self,
        resumed: Block,
        next: Next,
        ctx: &Context<'_>,
    ) {
        let form = ctx.coroutine_form();
        let member = form.row_layout().get_resume_variant_id(ctx.expression_type(next.result()));
        let value = self.project(form.resume_args_place()).coroutine_resume_value(member);
        self.continue_with(resumed, next, value, ctx);
    }
}
