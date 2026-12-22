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
//! // the block that evaluates the `run ... with`
//!     frame->child_p.handler_environment = { .capture0 = ..., ... };
//!     frame->child_p.body = { .state = NOT_STARTED, .capture3 = ..., ... };
//!     frame->child_p.phase = PHASE_BODY;
//!     body_args.unit = ();
//!     frame->state = SUSPENDED_AT_p;          // every phase shares it
//!     goto poll_body;
//!
//! resume_entry_p:                             // the result of a yielded operation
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
//! body_return_arm:
//!     drop(frame->child_p.handler_environment.capture_n); ...;
//!     result = progress.return_value;
//!     goto after_p;
//!
//! start_clause_a:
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
//! install_handler:                            // create_install_handler_block
//!     frame->child_p.handler_environment.handler_F = handler_F;
//!     handler = { .a = { &frame->child_p.handler_environment, clause_a } };
//!     goto poll_body;                         // body_resume(..., &handler)
//! ```

use rayc_coroutine_frame_layout::{savable::Savable, suspension_point::SuspensionPointID};
use rayc_ir::cfg::RunWith;
use rayc_mono_ir::{
    cfg::{BlockID, Terminator},
    layout::{
        coroutine::{RowOperationID, RowOperationKey},
        run_with::{
            CoroutineClause, CoroutineClauses, RunWithClauses, RunWithLayout, RunWithPhase,
        },
    },
    operand::Operand,
    place::Place,
};

use super::poll::PollLoop;
use crate::{
    context::{Context, InstalledHandler},
    emitter::Emitter,
};

/// The poll loop of the clause of one operation.
struct ClauseLoop<'a> {
    clause: &'a CoroutineClause,
    /// The operation in the row of the body, which yields it.
    operation: RowOperationID,
    poll: PollLoop,
}

/// The block that installs the handler of a linear effect for one resume.
struct InstallHandler {
    block: BlockID,
    handler: InstalledHandler,
}

/// What the lowering of a `run ... with` at one suspension point refers to.
struct RunWithSite<'a> {
    point: SuspensionPointID,
    run_with: &'a RunWith,
    layout: &'a RunWithLayout,
    /// The child frame of the suspension point.
    frames: Place,
    /// Receives the result of the `run ... with`.
    destination: Place,
    /// Where control continues with the result.
    done: BlockID,
}

impl ClauseLoop<'_> {
    const fn phase(&self) -> RunWithPhase { RunWithPhase::Clause(self.clause.operation_id()) }
}

impl Emitter<'_> {
    /// Lowers a `run ... with` that suspends at `point`, ending the current
    /// block, and continues in `done` with its result in `destination`.
    pub(super) async fn lower_run_with_suspension(
        &mut self,
        point: SuspensionPointID,
        run_with: &RunWith,
        destination: Place,
        done: BlockID,
        ctx: &Context<'_>,
    ) {
        let instance = ctx.run_with_instance(point.block_id());
        let layout = self.resolver().run_with_layout(&instance).await;
        let site = RunWithSite {
            point,
            run_with,
            layout: &layout,
            frames: ctx.child_frame_place(point),
            destination,
            done,
        };

        match layout.clauses() {
            RunWithClauses::Callbacks => self.lower_callback_clauses(&site, ctx).await,
            RunWithClauses::Coroutines(clauses) => {
                self.lower_coroutine_clauses(&site, clauses, ctx).await;
            }
        }
    }

    /// Lowers a `run ... with` whose body calls its clauses, so only the body
    /// has a loop. The handler only lasts for one resume, so every entry to the
    /// loop goes through the block that installs it.
    ///
    /// ```c
    ///     <start the body>                    // initialize_run_with, enter_body
    ///     goto install_handler;
    /// resume_entry_p:
    ///     body_args = (body_resume_t) args;
    ///     goto install_handler;
    ///
    /// install_handler:                        // create_install_handler_block
    ///     ...
    ///     goto poll_body;
    /// ```
    async fn lower_callback_clauses(&mut self, site: &RunWithSite<'_>, ctx: &Context<'_>) {
        let install = self.create_install_handler_block(site, ctx).await;
        let body = self.create_body_loop(site, Some(&install.handler), ctx).await;
        self.in_block(install.block, |emit| {
            emit.set_terminator(Terminator::Goto(body.block()));
        });

        self.initialize_run_with(site, ctx).await;
        self.enter_body(site, &body, install.block, ctx);

        let arguments = self.forwarded_resume_args(body.yielded_row(), ctx);
        let args = body.args().clone();
        self.fill_resume_entry(site.point, ctx, |emit| {
            emit.assign_at_cursor(args, arguments);
            emit.set_terminator(Terminator::Goto(install.block));
        });

        // The body only yields operations that this function forwards.
        let return_arm = self.body_return_arm(site, &body, ctx).await;
        self.finish_poll(&body, return_arm, &[], ctx);
    }

    /// Creates the poll loop of the body, which receives `installed`, if any,
    /// for the handled effect.
    async fn create_body_loop(
        &mut self,
        site: &RunWithSite<'_>,
        installed: Option<&InstalledHandler>,
        ctx: &Context<'_>,
    ) -> PollLoop {
        let frame = self.project(&site.frames).run_with_body();
        self.create_held_frame_poll(site.point, site.layout.body().clone(), frame, installed, ctx)
            .await
    }

    /// Lowers a `run ... with` whose body yields to its clauses.
    ///
    /// It emits these blocks, each built by the helper named beside it:
    ///
    /// ```c
    ///     <start the body>                    // initialize_run_with, enter_body
    /// resume_entry_p:                         // fill_run_with_resume_entry
    ///     switch (frame->child_p.phase) { ... }
    ///
    /// poll_body:                              // create_held_frame_poll, finish_poll
    ///     progress = body_resume(&frame->child_p.body, body_args);
    ///     switch (progress.tag) {
    ///     case RETURN: goto body_return_arm;  // body_return_arm
    ///     case YIELD:
    ///         switch (progress.yield.tag) {
    ///         case E_a: goto start_clause_a;  // start_clause_arm
    ///         case R_x: ...forward...;        // forward.rs
    ///         }
    ///     }
    ///
    /// poll_a:                                 // one per clause, from create_clause_loops
    ///     a_progress = a_resume(&frame->child_p.clause_a, a_args);
    ///     switch (a_progress.tag) {
    ///     case RETURN: goto clause_return_arm_a;  // clause_return_arm
    ///     case YIELD:  ...forward...;
    ///     }
    /// ```
    async fn lower_coroutine_clauses(
        &mut self,
        site: &RunWithSite<'_>,
        clauses: &CoroutineClauses,
        ctx: &Context<'_>,
    ) {
        // The loops are created first, since their blocks jump to each other.
        let body = self.create_body_loop(site, None, ctx).await;
        let loops = self.create_clause_loops(site, clauses, &body, ctx).await;

        // Start the body, and let the resume entry continue whichever loop
        // yielded.
        self.initialize_run_with(site, ctx).await;
        self.store_phase(site, clauses, RunWithPhase::Body);
        self.enter_body(site, &body, body.block(), ctx);
        self.fill_run_with_resume_entry(site, clauses, &body, &loops, ctx);

        // The body completes the `run ... with`, or starts the clause of an
        // operation it handles, and forwards any other operation.
        let return_arm = self.body_return_arm(site, &body, ctx).await;
        let mut handled = Vec::with_capacity(loops.len());
        for clause in &loops {
            let arm = self.start_clause_arm(site, clauses, &body, clause).await;
            handled.push((clause.operation, arm));
        }
        self.finish_poll(&body, return_arm, &handled, ctx);

        // A clause resumes the body with its result, and forwards every
        // operation, since it performs only the residual effect.
        for clause in &loops {
            let return_arm = self.clause_return_arm(site, clauses, &body, clause);
            self.finish_poll(&clause.poll, return_arm, &[], ctx);
        }
    }

    /// Creates the block that every resume passes through before it polls a
    /// body whose clauses are callbacks. It sets what only lasts for one
    /// resume: the handlers that the clauses perform with, which this resume
    /// received, and the handler record, which is on the stack. The caller
    /// terminates it.
    ///
    /// ```c
    /// install_handler:
    ///     frame->child_p.handler_environment.handler_F = handler_F;   // one per effect
    ///     E_handler_t handler = {
    ///         .a = { .environment = &frame->child_p.handler_environment, .function = clause_a },
    ///     };
    ///     handler_pointer = &handler;
    /// ```
    async fn create_install_handler_block(
        &mut self,
        site: &RunWithSite<'_>,
        ctx: &Context<'_>,
    ) -> InstallHandler {
        let run_with = site.run_with;
        let effect = ctx.instantiate_effect(run_with.effect_id(), run_with.substitution()).await;
        let layout = match run_with.handler_capture_map() {
            Some(capture_map) => Some(ctx.capture_environment_layout(capture_map).await),
            None => None,
        };

        let block = self.create_block();
        let handler = self.in_block(block, |emit| {
            let pointer = match &layout {
                Some(layout) => {
                    let environment = emit.project(&site.frames).run_with_handler_environment();
                    let handler_records = layout.handler_records().map(|(record_id, record)| {
                        (record_id, ctx.get_effect_instance_handler_operand(record.effect()))
                    });
                    emit.initialize_environment_at_cursor(&environment, [], handler_records);
                    emit.emit_opaque_environment_pointer(environment, layout)
                }
                None => emit.null_environment_pointer(),
            };
            emit.emit_handler_record(run_with, effect, &pointer, ctx)
        });

        InstallHandler { block, handler }
    }

    /// Creates the poll loop of each clause, whose frame is in the union of
    /// the child frame. Nothing enters a loop yet, and its poll block has no
    /// terminator until [`Self::finish_poll`] adds the switch:
    ///
    /// ```c
    /// poll_a:                                 // one per clause
    ///     frame_pointer = &frame->child_p.clause_a;
    ///     a_progress = a_resume(frame_pointer, a_args);
    /// ```
    ///
    /// It also looks up the operation of each clause in the row of `body`,
    /// which the body yields it as.
    async fn create_clause_loops<'a>(
        &mut self,
        site: &RunWithSite<'_>,
        clauses: &'a CoroutineClauses,
        body: &PollLoop,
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
            let poll = self
                .create_held_frame_poll(site.point, clause.coroutine().clone(), frame, None, ctx)
                .await;
            let operation = body.row_operation(&RowOperationKey::new(operation_id, effect.clone()));
            loops.push(ClauseLoop { clause, operation, poll });
        }

        loops
    }

    /// Creates the environment of the clauses and the frame of the body in the
    /// child frame.
    ///
    /// A child frame that holds this coroutine's frame in turn is boxed. Its
    /// box is allocated first, and holds everything that the `run ... with`
    /// creates, so it is allocated once, however many operations the body
    /// performs.
    ///
    /// ```c
    /// // the block that evaluates the `run ... with`
    ///     frame->child_p = ray_alloc(sizeof(run_with_frames_t));          // boxed only
    ///     frame->child_p.handler_environment = { .capture0 = ..., ... };  // with captures only
    ///     frame->child_p.body = { .state = NOT_STARTED, .capture3 = ..., ... };
    /// ```
    async fn initialize_run_with(&mut self, site: &RunWithSite<'_>, ctx: &Context<'_>) {
        let run_with = site.run_with;
        let mut block = self.take_cursor();
        self.allocate_frame_box(&mut block, Savable::ChildFrame(site.point), ctx);
        self.set_cursor(block);

        // The clauses only borrow their captures, so they live in the
        // child frame. The handler records of the environment stay unset: a
        // clause that is a coroutine receives its handlers on each resume, and
        // `create_install_handler_block` sets those of a callback.
        if let Some(capture_map) = run_with.handler_capture_map() {
            let layout = ctx.capture_environment_layout(capture_map).await;
            let handler_captures = run_with.handler_captures();
            let captures = layout.capture_ids().map(|capture| {
                (capture, ctx.expression_operand(handler_captures.get_operand_of(capture)))
            });
            let environment = self.project(&site.frames).run_with_handler_environment();
            self.initialize_environment_at_cursor(&environment, captures, []);
        }

        // The body owns its captures, which move into its frame.
        let frame = self.project(&site.frames).run_with_body();
        let mut block = self.take_cursor();
        self.initialize_run_with_body(
            &mut block,
            &frame,
            site.layout.body(),
            run_with.captures(),
            ctx,
        )
        .await;
        self.set_cursor(block);
    }

    /// Ends the current block by entering the loop of a body that has not
    /// started, through `entry`. The body and the clauses suspend at the same
    /// point, so the state is stored once.
    ///
    /// ```c
    ///     body_args.unit = ();
    ///     frame->state = SUSPENDED_AT_p;
    ///     goto entry;
    /// ```
    fn enter_body(
        &mut self,
        site: &RunWithSite<'_>,
        body: &PollLoop,
        entry: BlockID,
        ctx: &Context<'_>,
    ) {
        self.store_start_resume_args(body);
        self.store_suspended_state(site.point, ctx);
        self.set_terminator(Terminator::Goto(entry));
    }

    /// Fills the resume entry of the suspension point, which continues the
    /// loop of the phase with the result of the operation it yielded.
    ///
    /// ```c
    /// resume_entry_p:
    ///     switch (frame->child_p.phase) {
    ///     case PHASE_BODY:     goto resume_body;
    ///     case PHASE_CLAUSE_a: goto resume_a;     // one per clause
    ///     }
    ///
    /// resume_body:
    ///     body_args = (body_resume_t) args;       // `args` as is, if the rows match
    ///     goto poll_body;
    ///
    /// resume_a:
    ///     a_args = (a_resume_t) args;
    ///     goto poll_a;
    /// ```
    fn fill_run_with_resume_entry(
        &mut self,
        site: &RunWithSite<'_>,
        clauses: &CoroutineClauses,
        body: &PollLoop,
        clause_loops: &[ClauseLoop<'_>],
        ctx: &Context<'_>,
    ) {
        let loops = std::iter::once((RunWithPhase::Body, body))
            .chain(clause_loops.iter().map(|clause| (clause.phase(), &clause.poll)));

        // One block per phase converts the result to the row of its loop.
        let mut targets = Vec::with_capacity(clause_loops.len() + 1);
        for (phase, poll) in loops {
            let arguments = self.forwarded_resume_args(poll.yielded_row(), ctx);
            let args = poll.args().clone();
            let block = poll.block();
            let entry = self.in_new_block(|emit| {
                emit.assign_at_cursor(args, arguments);
                emit.set_terminator(Terminator::Goto(block));
            });
            targets.push((clauses.phase_tag(phase), entry));
        }

        let phase = Operand::Copy(self.project(&site.frames).run_with_phase());
        self.fill_resume_entry(site.point, ctx, |emit| emit.set_switch_terminator(phase, targets));
    }

    /// Creates the arm taken when the body completed, which completes the
    /// `run ... with` with its result in `destination`, and continues in
    /// `done`.
    ///
    /// The clauses are done with their captures by then, so they are dropped
    /// first, and a boxed child frame is freed next. The result is stored only
    /// afterwards, since `destination` may share memory with the child frame,
    /// or with the member that points to its box.
    ///
    /// ```c
    /// body_return_arm:
    ///     drop(frame->child_p.handler_environment.capture_n); ...;  // with captures only
    ///     ray_free(frame->child_p);                                 // boxed only
    ///     destination = progress.return_value;
    ///     goto done;
    /// ```
    async fn body_return_arm(
        &mut self,
        site: &RunWithSite<'_>,
        body: &PollLoop,
        ctx: &Context<'_>,
    ) -> BlockID {
        let arm = self.create_block();
        let previous = self.selected_block();
        self.select_block(arm);

        if site.run_with.handler_capture_map().is_some() {
            let environment = self.project(&site.frames).run_with_handler_environment();
            let block = self.take_cursor();
            let block = self.drop_handler_captures(block, site.run_with, &environment, ctx).await;
            self.set_cursor(block);
        }
        let mut block = self.take_cursor();
        self.free_frame_box(&mut block, Savable::ChildFrame(site.point), ctx);
        self.set_cursor(block);
        let value = self.project(body.progress()).coroutine_progress_return_payload();
        self.store_at_cursor(site.destination.clone(), Operand::Copy(value));
        self.set_terminator(Terminator::Goto(site.done));

        self.select_block(previous);
        arm
    }

    /// Creates the arm that starts the clause of an operation that the body
    /// yielded, with the arguments of the operation.
    ///
    /// The clause's frame shares the union of the child frame with the frames
    /// of the other clauses, which are not running, since the body waits at
    /// its operation until the clause returns.
    ///
    /// ```c
    /// start_clause_a:
    ///     frame->child_p.clause_a = {
    ///         .state = NOT_STARTED,
    ///         .environment = &frame->child_p.handler_environment,
    ///         .param0 = progress.yield.E_a.elem0, ...
    ///     };
    ///     frame->child_p.phase = PHASE_CLAUSE_a;
    ///     a_args.unit = ();
    ///     goto poll_a;
    /// ```
    async fn start_clause_arm(
        &mut self,
        site: &RunWithSite<'_>,
        clauses: &CoroutineClauses,
        body: &PollLoop,
        clause: &ClauseLoop<'_>,
    ) -> BlockID {
        let arm = self.create_block();
        let previous = self.selected_block();
        self.select_block(arm);

        let frame = self.project(&site.frames).run_with_clause(clause.clause.operation_id());
        let environment = self.project(&site.frames).run_with_handler_environment();
        let arguments = self.yielded_arguments(body, clause.operation);
        let instance = clause.clause.coroutine();
        let mut block = self.take_cursor();
        self.initialize_run_with_clause(&mut block, &frame, instance, environment, &arguments)
            .await;
        self.set_cursor(block);

        self.store_phase(site, clauses, clause.phase());
        self.store_start_resume_args(&clause.poll);
        self.set_terminator(Terminator::Goto(clause.poll.block()));

        self.select_block(previous);
        arm
    }

    /// Creates the arm taken when a clause completed, which resumes the body
    /// with the result of its operation.
    ///
    /// ```c
    /// clause_return_arm_a:
    ///     body_args.<member of a's result type> = a_progress.return_value;
    ///     frame->child_p.phase = PHASE_BODY;
    ///     goto poll_body;
    /// ```
    fn clause_return_arm(
        &mut self,
        site: &RunWithSite<'_>,
        clauses: &CoroutineClauses,
        body: &PollLoop,
        clause: &ClauseLoop<'_>,
    ) -> BlockID {
        let engine = self.engine();
        let result_type = body.row_layout()[clause.operation].resume_type();
        let destination = body.resume_value_place(result_type, engine);
        let value = self.project(clause.poll.progress()).coroutine_progress_return_payload();
        let phase = self.project(&site.frames).run_with_phase();
        let body_phase = clauses.phase_tag(RunWithPhase::Body);
        let body_block = body.block();

        self.in_new_block(|emit| {
            emit.store_at_cursor(destination, Operand::Copy(value));
            emit.store_constant(phase, body_phase);
            emit.set_terminator(Terminator::Goto(body_block));
        })
    }

    /// Records in the child frame which of the body and the clauses runs, in
    /// the selected block.
    ///
    /// ```c
    ///     frame->child_p.phase = PHASE_BODY | PHASE_CLAUSE_a;
    /// ```
    fn store_phase(
        &mut self,
        site: &RunWithSite<'_>,
        clauses: &CoroutineClauses,
        phase: RunWithPhase,
    ) {
        let place = self.project(&site.frames).run_with_phase();
        self.store_constant(place, clauses.phase_tag(phase));
    }
}
