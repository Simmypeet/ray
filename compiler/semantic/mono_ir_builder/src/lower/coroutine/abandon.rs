use rayc_coroutine_frame_layout::{savable::Savable, suspension_point::SuspensionPointID};
use rayc_ir::cfg::{
    BlockID as IRBlockID, Call as IRCall, Invocation, RunWith, Suspendable,
    Terminator as IRTerminator,
};
use rayc_mono_ir::{
    layout::{
        coroutine::FrameState,
        run_with::{CoroutineClauses, RunWithPhase},
    },
    operand::Constant,
    place::Place,
};

use crate::{
    context::Context,
    emitter::{Block, Emitter, Switch},
};

impl Emitter<'_> {
    /// ```c
    /// void coroutine_drop(coroutine_frame_t *frame) {
    ///     switch (frame->state) {
    ///     case COMPLETED:      return;
    ///     case SUSPENDED_AT_p: goto abandon_entry_p;
    ///     default:             __builtin_unreachable();   // NOT_STARTED
    ///     }
    ///
    /// abandon_entry_p:                        // abandon what p waits for
    ///     callee_drop(&frame->child_p);
    ///     drop(frame->x); ...                 // what memory analysis put in it
    ///     return;
    /// }
    /// ```
    pub(crate) async fn lower_coroutine_drop(mut self, entry: Block, ctx: &Context<'_>) {
        let frame = ctx.frame();
        let mut switch = Switch::new(entry, frame.state_place(self.engine()));

        let completed =
            switch.add_new_block_to_case(&mut self, frame.state_tag(FrameState::Completed));
        self.return_value(completed, Constant::Unit);

        // A suspended frame drops what the function holds where it is
        // suspended.
        for point in frame.suspension_points() {
            let abandon_block = switch
                .add_new_block_to_case(&mut self, frame.state_tag(FrameState::Suspended(point)));
            self.lower_abandon_path(abandon_block, point, ctx).await;
        }

        // A frame that has not started takes the default, which never happens.
        switch.finish(&mut self);
    }

    async fn lower_abandon_path(
        &mut self,
        block: Block,
        point: SuspensionPointID,
        ctx: &Context<'_>,
    ) {
        // What the function waits for is deeper, so its scopes end first.
        let block = self.abandon_child_frame(block, point, ctx).await;
        self.lower_abandon_block(block, ctx.source_abandon_block(point), ctx).await;
    }

    async fn lower_abandon_block(
        &mut self,
        mut block: Block,
        source_block: IRBlockID,
        ctx: &Context<'_>,
    ) {
        for instruction in ctx.source_block_instructions(source_block) {
            block = self.lower_instruction(block, instruction, ctx).await;
        }

        // The IR builder ends every abandon block with `Abandon`, and memory
        // analysis never splits an edge into one, since its suspension point
        // is its only predecessor. So the path is this one block.
        assert!(
            ctx.source_block_terminator(source_block).is_some_and(IRTerminator::is_abandon),
            "an abandon block should leave the function by itself"
        );
        self.return_value(block, Constant::Unit);
    }

    async fn abandon_child_frame(
        &mut self,
        mut block: Block,
        point: SuspensionPointID,
        ctx: &Context<'_>,
    ) -> Block {
        if !ctx.frame().holds_child_frame(point) {
            return block;
        }

        let invocation = match ctx.suspending(point) {
            Suspendable::Invoke(invoke) => invoke.invocation(),
            Suspendable::Handle(_) => {
                unreachable!("a `handle` holds its continuation, not a frame")
            }
        };

        match invocation {
            Invocation::Call(call) => {
                self.abandon_callee(&mut block, point, call, ctx).await;
                block
            }
            Invocation::RunWith(run_with) => {
                self.abandon_run_with(block, point, run_with, ctx).await
            }
            Invocation::Perform(_) => unreachable!("a `perform` waits for a handler, not a frame"),
        }
    }

    /// ```c
    ///     callee_drop(&frame->child_p);
    ///     ray_free(frame->child_p);               // boxed only
    /// ```
    async fn abandon_callee(
        &mut self,
        block: &mut Block,
        point: SuspensionPointID,
        call: &IRCall,
        ctx: &Context<'_>,
    ) {
        let frame_type = self.callee_frame_type(call).await;
        let callee = frame_type.assert_as_coroutine_frame();
        let destination = self.new_unit_place();
        self.call_coroutine_drop(block, &ctx.child_frame_place(point), callee, destination).await;
        self.free_frame_box(block, Savable::ChildFrame(point), ctx);
    }

    /// ```c
    ///     switch (frame->child_p.phase) {                 // coroutine clauses only
    ///     case PHASE_BODY:     goto abandon_body;
    ///     case PHASE_CLAUSE_a: goto abandon_clause_a;     // one per clause
    ///     }
    ///
    /// abandon_clause_a:
    ///     clause_a_drop(&frame->child_p.clause_a);
    ///     goto abandon_body;
    ///
    /// abandon_body:                                       // returned
    ///     body_drop(&frame->child_p.body);
    ///     drop(frame->child_p.handler_environment.capture_n); ...
    ///     ray_free(frame->child_p);                       // boxed only
    /// ```
    async fn abandon_run_with(
        &mut self,
        mut block: Block,
        point: SuspensionPointID,
        run_with: &RunWith,
        ctx: &Context<'_>,
    ) -> Block {
        let layout =
            self.resolver().run_with_layout(&ctx.run_with_instance(point.block_id())).await;
        let frames = ctx.child_frame_place(point);
        let destination = self.new_unit_place();

        // A clause that runs is suspended, and is dropped before the body. A
        // callback never is.
        if let Some(clauses) = layout.coroutine_clauses() {
            block = self.abandon_running_clause(block, clauses, &frames, &destination).await;
        }

        // The body is suspended whichever clause runs. The clauses are done
        // with their captures once the clause that runs is dropped.
        let body = self.project(&frames).run_with_body();
        self.call_coroutine_drop(&mut block, &body, layout.body(), destination).await;
        if run_with.handler_capture_map().is_some() {
            let environment = self.project(&frames).run_with_handler_environment();
            block = self.drop_handler_captures(block, run_with, &environment, ctx).await;
        }
        self.free_frame_box(&mut block, Savable::ChildFrame(point), ctx);

        block
    }

    /// Drops the clause that runs, if any.
    async fn abandon_running_clause(
        &mut self,
        block: Block,
        clauses: &CoroutineClauses,
        frames: &Place,
        destination: &Place,
    ) -> Block {
        let done = self.new_block();

        // Only the phase tells which clause runs, if any.
        let mut switch = Switch::new(block, self.project(frames).run_with_phase());
        switch.add_jump(clauses.phase_tag(RunWithPhase::Body), done.label());
        for clause in clauses.iter() {
            let phase = RunWithPhase::Clause(clause.operation_id());
            let mut arm = switch.add_new_block_to_case(self, clauses.phase_tag(phase));
            let frame = self.project(frames).run_with_clause(clause.operation_id());
            self.call_coroutine_drop(&mut arm, &frame, clause.coroutine(), destination.clone())
                .await;
            self.goto(arm, done.label());
        }
        switch.finish(self);

        done
    }
}
