//! Lowers a `run ... with` at a suspension point of a `coroutine_resume`: one
//! whose residual effect is not empty, so its body and its clauses yield out
//! of the function.
//!
//! The body and each clause run as coroutines of their own, which this
//! function resumes in poll loops. All of them live in the child frame of the
//! suspension point, with the environment that the clauses share, and the
//! phase of the child frame tells which one runs. At most one clause runs at a
//! time, since the body waits at its operation until the clause returns.
//!
//! ```c
//! // the block that evaluates the `run ... with`: initialize_run_with, enter_body
//!     frame->child_p.handler_environment = { .capture0 = ..., ... };
//!     frame->child_p.body = { .state = NOT_STARTED, .capture3 = ..., ... };
//!     frame->child_p.phase = PHASE_BODY;
//!     body_args.unit = ();
//!     frame->state = SUSPENDED_AT_p;          // every phase shares it
//!     goto poll_body;
//!
//! resume_entry_p:                             // resume_running_loop
//!     switch (frame->child_p.phase) {
//!     case PHASE_BODY:     body_args = (body_resume_t) args; goto poll_body;
//!     case PHASE_CLAUSE_a: a_args = (a_resume_t) args;       goto poll_a;
//!     }
//!
//! poll_body:                                  // poll.rs
//!     progress = body_resume(&frame->child_p.body, body_args);
//!     switch (progress.tag) {
//!     case RETURN: goto body_return_arm;
//!     case YIELD:
//!         switch (progress.yield.tag) {
//!         case E_a: goto start_clause_a;
//!         case R_x: ...forward...;            // forward.rs
//!         }
//!     }
//!
//! body_return_arm:                            // complete_run_with
//!     drop(frame->child_p.handler_environment.capture_n); ...;
//!     result = progress.return_value;
//!     goto after_p;
//!
//! start_clause_a:                             // start_clause_arm
//!     frame->child_p.clause_a = {
//!         .state = NOT_STARTED,
//!         .environment = &frame->child_p.handler_environment,
//!         .param0 = progress.yield.E_a.elem0,
//!     };
//!     frame->child_p.phase = PHASE_CLAUSE_a;
//!     a_args.unit = ();
//!     goto poll_a;
//!
//! poll_a:
//!     a_progress = a_resume(&frame->child_p.clause_a, a_args);
//!     switch (a_progress.tag) {
//!     case RETURN: goto clause_return_arm_a;
//!     case YIELD:  ...forward...;             // a clause performs only R
//!     }
//!
//! clause_return_arm_a:                        // the result of E.a resumes the body
//!     body_args.<member of a's result type> = a_progress.return_value;
//!     frame->child_p.phase = PHASE_BODY;
//!     goto poll_body;
//! ```
//!
//! Every jump between the loops stays in one call of `coroutine_resume`, so
//! nothing but the child frame lives across a return from it.
//!
//! The clauses of a linear effect are callbacks that the body calls through a
//! handler record, so only the body has a loop, and there is no phase. The
//! record and the handlers that the clauses use only last for one resume, so
//! both the start and the resume entry install them before the first poll:
//!
//! ```c
//! install_handler:                            // install_handler
//!     frame->child_p.handler_environment.handler_F = handler_F;
//!     handler = { .a = { &frame->child_p.handler_environment, clause_a } };
//!     goto poll_body;                         // body_resume(..., &handler)
//! ```

use rayc_coroutine_frame_layout::{savable::Savable, suspension_point::SuspensionPointID};
use rayc_ir::cfg::RunWith;
use rayc_mono_ir::{
    layout::{
        coroutine::{RowOperationID, RowOperationKey},
        run_with::{
            CoroutineClause, CoroutineClauses, RunWithClauses, RunWithLayout, RunWithPhase,
        },
    },
    place::Place,
};

use super::{
    forward::Forwarding,
    next::Next,
    poll::{LoopHeader, ResumeValue},
    suspension::OpenSuspension,
};
use crate::{
    context::{Context, InstalledCallbackHandler},
    emitter::{Block, Emitter, Label, Switch},
};

/// The loop of the clause of one operation.
struct ClauseLoop<'a> {
    clause: &'a CoroutineClause,
    /// The operation in the row of the body, which yields it.
    operation: RowOperationID,
    header: LoopHeader,
    /// The block after the resume, which `finish_loop` ends.
    after_resume: Block,
}

/// What the lowering of a `run ... with` at one suspension point refers to.
struct RunWithSite<'a> {
    point: SuspensionPointID,
    run_with: &'a RunWith,
    layout: &'a RunWithLayout,
    /// The child frame of the suspension point.
    frames: Place,
    next: Next,
}

impl ClauseLoop<'_> {
    const fn phase(&self) -> RunWithPhase { RunWithPhase::Clause(self.clause.operation_id()) }
}

impl Emitter<'_> {
    /// Lowers a `run ... with` that suspends, and continues in `next` with its
    /// result.
    pub(super) async fn lower_run_with_suspension(
        &mut self,
        mut block: Block,
        suspension: OpenSuspension,
        run_with: &RunWith,
        next: Next,
        ctx: &Context<'_>,
    ) {
        let point = suspension.point();
        let resumed = suspension.into_resumed();
        let instance = ctx.run_with_instance(point.block_id());
        let layout = self.resolver().run_with_layout(&instance).await;
        let frames = ctx.child_frame_place(point);
        let site = RunWithSite { point, run_with, layout: &layout, frames, next };

        self.initialize_run_with(&mut block, &site, ctx).await;
        match layout.clauses() {
            RunWithClauses::Callbacks => {
                self.lower_callback_clauses(block, resumed, &site, ctx).await;
            }
            RunWithClauses::Coroutines(clauses) => {
                self.lower_coroutine_clauses(block, resumed, &site, clauses, ctx).await;
            }
        }
    }

    /// Lowers a `run ... with` whose body calls its clauses, so only the body
    /// has a loop. The handler only lasts for one resume, so every entry to the
    /// loop goes through the block that installs it.
    async fn lower_callback_clauses(
        &mut self,
        block: Block,
        resumed: Block,
        site: &RunWithSite<'_>,
        ctx: &Context<'_>,
    ) {
        let mut install = self.new_block();
        let entry = install.label();
        let handler = self.install_handler(&mut install, site, ctx).await;
        let (body, after_resume) = self.create_body_loop(site, Some(&handler), ctx).await;
        self.goto(install, body.label());

        self.enter_body(block, site, &body, entry, ctx);
        self.resume_loop(resumed, &body, entry, ctx);

        // The body only yields operations that this function forwards.
        let returned = self.finish_loop(after_resume, &body, &[], ctx);
        self.complete_run_with(returned, site, &body, ctx).await;
    }

    /// Lowers a `run ... with` whose body yields to its clauses.
    async fn lower_coroutine_clauses(
        &mut self,
        mut block: Block,
        resumed: Block,
        site: &RunWithSite<'_>,
        clauses: &CoroutineClauses,
        ctx: &Context<'_>,
    ) {
        // The loops are created first, since their blocks jump to each other.
        let (body, after_resume) = self.create_body_loop(site, None, ctx).await;
        let loops = self.create_clause_loops(site, clauses, &body, ctx).await;

        self.store_phase(&mut block, site, clauses, RunWithPhase::Body);
        self.enter_body(block, site, &body, body.label(), ctx);
        self.resume_running_loop(resumed, site, clauses, &body, &loops, ctx);

        // The body completes the `run ... with`, or starts the clause of an
        // operation it handles, and forwards any other operation.
        let mut handled = Vec::with_capacity(loops.len());
        for clause in &loops {
            let arm = self.start_clause_arm(site, clauses, &body, clause).await;
            handled.push((clause.operation, arm));
        }
        let returned = self.finish_loop(after_resume, &body, &handled, ctx);
        self.complete_run_with(returned, site, &body, ctx).await;

        // A clause resumes the body with its result, and forwards every
        // operation, since it performs only the residual effect.
        for ClauseLoop { operation, header, after_resume, .. } in loops {
            let mut returned = self.finish_loop(after_resume, &header, &[], ctx);

            let result_type = body.row_layout()[operation].resume_type().clone();
            let result = ResumeValue::new(header.return_value(self.engine()), result_type);
            self.store_resume_value(&mut returned, &body, result);
            self.store_phase(&mut returned, site, clauses, RunWithPhase::Body);
            self.goto(returned, body.label());
        }
    }

    /// Creates the loop of the body, which receives `installed`, if any, for
    /// the handled effect.
    async fn create_body_loop(
        &mut self,
        site: &RunWithSite<'_>,
        installed: Option<&InstalledCallbackHandler>,
        ctx: &Context<'_>,
    ) -> (LoopHeader, Block) {
        let frame = self.project(&site.frames).run_with_body();
        let instance = site.layout.body().clone();
        self.create_loop_header_and_resume(
            instance,
            frame.into_mutable_address_of(),
            Forwarding::YieldOut,
            installed,
            ctx,
        )
        .await
    }

    /// Creates the loop of each clause, whose frame is in the union of the
    /// child frame.
    async fn create_clause_loops<'a>(
        &mut self,
        site: &RunWithSite<'_>,
        clauses: &'a CoroutineClauses,
        body: &LoopHeader,
        ctx: &Context<'_>,
    ) -> Vec<ClauseLoop<'a>> {
        // The body yields the operations of the handled effect, which its row
        // names as the `run ... with` instantiates it.
        let run_with = site.run_with;
        let effect = ctx.instantiate_effect(run_with.effect_id(), run_with.substitution()).await;

        let mut loops = Vec::with_capacity(clauses.iter().len());
        for clause in clauses.iter() {
            let operation_id = clause.operation_id();
            let frame = self.project(&site.frames).run_with_clause(operation_id);
            let (header, after_resume) = self
                .create_loop_header_and_resume(
                    clause.coroutine().clone(),
                    frame.into_mutable_address_of(),
                    Forwarding::YieldOut,
                    None,
                    ctx,
                )
                .await;
            let operation = body.row_operation(&RowOperationKey::new(operation_id, effect.clone()));
            loops.push(ClauseLoop { clause, operation, header, after_resume });
        }

        loops
    }

    /// Sets what only lasts for one resume of a body whose clauses are
    /// callbacks: the handlers that the clauses perform with, which this resume
    /// received, and the handler record, which is on the stack.
    async fn install_handler(
        &mut self,
        block: &mut Block,
        site: &RunWithSite<'_>,
        ctx: &Context<'_>,
    ) -> InstalledCallbackHandler {
        let run_with = site.run_with;
        let effect = ctx.instantiate_effect(run_with.effect_id(), run_with.substitution()).await;
        let pointer = match run_with.handler_capture_map() {
            Some(capture_map) => {
                let layout = ctx.capture_environment_layout(capture_map).await;
                let environment = self.project(&site.frames).run_with_handler_environment();
                let handler_records = layout.handler_records().map(|(record_id, record)| {
                    (record_id, ctx.get_effect_instance_handler_operand(record.effect()))
                });
                self.initialize_environment(block, &environment, [], handler_records);
                self.emit_opaque_environment_pointer(block, environment, &layout)
            }
            None => self.null_environment_pointer(),
        };

        self.emit_handler_record(block, run_with, effect, &pointer, ctx)
    }

    /// Creates the environment of the clauses and the frame of the body in the
    /// child frame.
    ///
    /// A child frame that holds this coroutine's frame in turn is boxed. Its
    /// box is allocated first, and holds everything that the `run ... with`
    /// creates, so it is allocated once, however many operations the body
    /// performs.
    async fn initialize_run_with(
        &mut self,
        block: &mut Block,
        site: &RunWithSite<'_>,
        ctx: &Context<'_>,
    ) {
        let run_with = site.run_with;
        self.allocate_frame_box(block, Savable::ChildFrame(site.point), ctx);

        // The clauses only borrow their captures, so they live in the
        // child frame. The handler records of the environment stay unset: a
        // clause that is a coroutine receives its handlers on each resume, and
        // `install_handler` sets those of a callback.
        if let Some(capture_map) = run_with.handler_capture_map() {
            let layout = ctx.capture_environment_layout(capture_map).await;
            let handler_captures = run_with.handler_captures();
            let captures = layout.capture_ids().map(|capture| {
                (capture, ctx.expression_operand(handler_captures.get_operand_of(capture)))
            });
            let environment = self.project(&site.frames).run_with_handler_environment();
            self.initialize_environment(block, &environment, captures, []);
        }

        // The body owns its captures, which move into its frame.
        let frame = self.project(&site.frames).run_with_body();
        let captures = run_with.captures();
        self.initialize_run_with_body(block, &frame, site.layout.body(), captures, ctx).await;
    }

    /// Enters the loop of a body that has not started, through `entry`. The
    /// body and the clauses suspend at the same point, so the state is stored
    /// once.
    fn enter_body(
        &mut self,
        mut block: Block,
        site: &RunWithSite<'_>,
        body: &LoopHeader,
        entry: Label,
        ctx: &Context<'_>,
    ) {
        self.store_resume_value(&mut block, body, ResumeValue::unit(self.engine()));
        self.store_suspended_state(&mut block, site.point, ctx);
        self.goto(block, entry);
    }

    /// Continues the loop that the phase says was running with the result of
    /// the operation it yielded.
    fn resume_running_loop(
        &mut self,
        resumed: Block,
        site: &RunWithSite<'_>,
        clauses: &CoroutineClauses,
        body: &LoopHeader,
        clause_loops: &[ClauseLoop<'_>],
        ctx: &Context<'_>,
    ) {
        let loops = std::iter::once((RunWithPhase::Body, body))
            .chain(clause_loops.iter().map(|clause| (clause.phase(), &clause.header)));

        let mut switch = Switch::new(resumed, self.project(&site.frames).run_with_phase());
        for (phase, header) in loops {
            let running = switch.add_new_block_to_case(self, clauses.phase_tag(phase));
            self.resume_loop(running, header, header.label(), ctx);
        }
        switch.finish(self);
    }

    /// Completes the `run ... with` with the result of the body.
    ///
    /// The clauses are done with their captures by then, so they are dropped
    /// first, and a boxed child frame is freed next. The result is stored only
    /// afterwards, since it may share memory with the child frame, or with the
    /// member that points to its box.
    async fn complete_run_with(
        &mut self,
        mut returned: Block,
        site: &RunWithSite<'_>,
        body: &LoopHeader,
        ctx: &Context<'_>,
    ) {
        if site.run_with.handler_capture_map().is_some() {
            let environment = self.project(&site.frames).run_with_handler_environment();
            returned = self.drop_handler_captures(returned, site.run_with, &environment, ctx).await;
        }
        self.free_frame_box(&mut returned, Savable::ChildFrame(site.point), ctx);
        self.continue_with(returned, site.next, body.return_value(self.engine()), ctx);
    }

    /// Creates the arm that starts the clause of an operation that the body
    /// yielded, with the arguments of the operation.
    ///
    /// The clause's frame shares the union of the child frame with the frames
    /// of the other clauses, which are not running, since the body waits at
    /// its operation until the clause returns.
    async fn start_clause_arm(
        &mut self,
        site: &RunWithSite<'_>,
        clauses: &CoroutineClauses,
        body: &LoopHeader,
        clause: &ClauseLoop<'_>,
    ) -> Label {
        let mut block = self.new_block();
        let label = block.label();

        let frame = self.project(&site.frames).run_with_clause(clause.clause.operation_id());
        let environment = self.project(&site.frames).run_with_handler_environment();
        let arguments = body.yielded_arguments(clause.operation, self.engine());
        let instance = clause.clause.coroutine();
        self.initialize_run_with_clause(&mut block, &frame, instance, environment, &arguments)
            .await;

        self.store_phase(&mut block, site, clauses, clause.phase());
        self.store_resume_value(&mut block, &clause.header, ResumeValue::unit(self.engine()));
        self.goto(block, clause.header.label());

        label
    }

    /// Records in the child frame which of the body and the clauses runs.
    fn store_phase(
        &mut self,
        block: &mut Block,
        site: &RunWithSite<'_>,
        clauses: &CoroutineClauses,
        phase: RunWithPhase,
    ) {
        let place = self.project(&site.frames).run_with_phase();
        self.store(block, place, clauses.phase_tag(phase));
    }
}
