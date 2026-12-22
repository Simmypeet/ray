//! Passes on an operation that a resumed coroutine performed and the function
//! being lowered has no clause for.
//!
//! A `coroutine_resume` at a suspension point yields it as one of its own, so
//! it is re-entered at the resume entry with the result, and polls again. Any
//! other function has the handler of the operation at hand, so it calls it
//! and polls again with its result.

use rayc_mono_ir::{instruction::Call, layout::coroutine::RowOperationID, place::FieldIndex};

use super::{coroutine::YieldArguments, poll::LoopHeader, suspension::OpenSuspension};
use crate::{
    context::Context,
    emitter::{Block, Emitter},
};

/// How a poll loop passes on an operation that it has no clause for.
#[derive(Debug, Clone, Copy)]
pub(super) enum Forwarding {
    /// Returns it from `coroutine_resume` as a yield of its own row.
    YieldOut,
    /// Calls its handler, and polls again with the result.
    CallHandler,
    /// Never has one: the loop is in a coroutine, but not at a suspension
    /// point.
    Never,
}

impl Forwarding {
    /// How a loop that waits at `suspension` in the function of `ctx` forwards.
    pub(super) const fn of(suspension: Option<&OpenSuspension>, ctx: &Context<'_>) -> Self {
        if suspension.is_some() {
            Self::YieldOut
        } else if ctx.is_coroutine() {
            Self::Never
        } else {
            Self::CallHandler
        }
    }
}

impl LoopHeader {
    /// Whether the function of `ctx` forwards every operation by returning
    /// the progress of the resumed coroutine as it is, which it can when the
    /// two progress types are the same.
    pub(super) fn forwards_whole_progress(&self, ctx: &Context<'_>) -> bool {
        match self.forwarding() {
            Forwarding::YieldOut => self.has_progress_type_of(ctx.coroutine_form().signature()),
            Forwarding::CallHandler | Forwarding::Never => false,
        }
    }
}

impl Emitter<'_> {
    /// Ends `block` by forwarding `operation`, which the resumed coroutine
    /// performed.
    pub(super) fn forward_operation(
        &mut self,
        block: Block,
        header: &LoopHeader,
        operation: RowOperationID,
        ctx: &Context<'_>,
    ) {
        match header.forwarding() {
            Forwarding::YieldOut => self.yield_out(block, header, operation, ctx),
            Forwarding::CallHandler => self.call_handler(block, header, operation, ctx),
            Forwarding::Never => panic!(
                "a coroutine forwards an operation only from a suspension point: the frame layout \
                 suspends wherever an operation escapes"
            ),
        }
    }

    fn yield_out(
        &mut self,
        block: Block,
        header: &LoopHeader,
        operation: RowOperationID,
        ctx: &Context<'_>,
    ) {
        let key = header.row_layout()[operation].key();
        let arguments = header.yielded_arguments(operation, self.engine());
        self.return_yield(block, key, YieldArguments::Tuple(arguments.into()), ctx);
    }

    fn call_handler(
        &mut self,
        mut block: Block,
        header: &LoopHeader,
        operation: RowOperationID,
        ctx: &Context<'_>,
    ) {
        let row_operation = &header.row_layout()[operation];
        let key = row_operation.key();
        let (callee, environment) =
            self.handler_operation_callback(key.effect(), key.operation_id(), ctx);

        // The handler ABI takes the environment, then the expanded arguments.
        let tuple = header.yielded_arguments(operation, self.engine());
        let arguments = (0..row_operation.arguments().assert_as_tuple().len())
            .map(|index| self.project(&tuple).tuple_field(FieldIndex::from_usize(index)).into())
            .collect();

        let call = Call::builder()
            .destination(
                header.place_of_resume_args_of_type(row_operation.resume_type(), self.engine()),
            )
            .callee(callee)
            .arguments(arguments)
            .environment(environment)
            .build();
        self.push_call(&mut block, call);
        self.goto(block, header.label());
    }
}
