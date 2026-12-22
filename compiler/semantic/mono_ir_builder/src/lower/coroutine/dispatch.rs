use rayc_mono_ir::layout::coroutine::FrameState;

use crate::{
    context::{Context, source_map::SourceBlocks},
    emitter::{Block, Emitter, Switch},
};

impl Emitter<'_> {
    /// Lowers the function in coroutine style. `entry` jumps to where the state
    /// of the frame says to continue.
    pub(crate) async fn lower_coroutine(
        mut self,
        entry: Block,
        blocks: SourceBlocks,
        ctx: &Context<'_>,
    ) {
        let frame = ctx.frame();
        let mut dispatch = Switch::new(entry, frame.state_place(self.engine()));
        let start = ctx.get_label_of_source_block(ctx.source_entry_block());
        dispatch.add_jump(frame.state_tag(FrameState::NotStarted), start);

        self.lower_blocks(blocks, Some(&mut dispatch), ctx).await;
        dispatch.finish(&mut self);
    }
}
