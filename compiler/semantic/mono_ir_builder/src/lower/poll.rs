use qbice::storage::intern::Interned;
use rayc_mono_ir::{
    MonoCoroutineInstance, MonoFunctionInstance,
    instruction::Call,
    layout::coroutine::{EffectRowLayout, RowOperationID, RowOperationKey},
    operand::{Constant, Operand},
    place::Place,
    rvalue::{Reinterpret, Rvalue},
    signature::CoroutineSignature,
    ty::{AggregateType, CoroutineProgress, MonoType, PointerMutability},
};
use rayc_qbice::TrackedEngine;

use super::{forward::Forwarding, suspension::OpenSuspension};
use crate::{
    context::{Context, InstalledCallbackHandler},
    emitter::{Block, Emitter, Label, Switch},
};

/// A loop that resumes a coroutine until it completes.
pub(super) struct LoopHeader {
    signature: Interned<CoroutineSignature>,
    row_layout: Interned<EffectRowLayout>,
    forwarding: Forwarding,
    /// The block that resumes the coroutine, which a forwarded operation
    /// loops back to.
    label: Label,
    /// The local that holds what the coroutine is resumed with.
    resume_args: Place,
    /// The local that holds what the resume returned.
    returned_progress: Place,
    /// The local that holds the pointer to the frame that was resumed.
    coroutine_frame_pointer: Place,
}

impl LoopHeader {
    pub(super) const fn forwarding(&self) -> Forwarding { self.forwarding }

    pub(super) const fn label(&self) -> Label { self.label }

    pub(super) const fn coroutine_frame_pointer(&self) -> &Place { &self.coroutine_frame_pointer }

    pub(super) const fn row_layout(&self) -> &Interned<EffectRowLayout> { &self.row_layout }

    pub(super) fn place_of_resume_args_of_type(
        &self,
        ty: &Interned<MonoType>,
        engine: &TrackedEngine,
    ) -> Place {
        let member = self.row_layout.get_resume_variant_id(ty);
        self.resume_args.project(engine).coroutine_resume_value(member)
    }

    /// What the coroutine returned when it completed.
    pub(super) fn return_value(&self, engine: &TrackedEngine) -> Place {
        self.returned_progress.project(engine).coroutine_progress_return_payload()
    }

    /// The arguments of `operation`, which the coroutine yielded.
    pub(super) fn yielded_arguments(
        &self,
        operation: RowOperationID,
        engine: &TrackedEngine,
    ) -> Place {
        self.returned_progress.project(engine).coroutine_progress_yield_operation(operation)
    }

    /// Whether the resumed coroutine returns a progress of the type `own`.
    pub(super) fn has_progress_type_of(&self, own: &CoroutineSignature) -> bool {
        own.progress() == self.signature.progress()
    }

    /// The operation of the resumed coroutine's row with `key`.
    pub(super) fn row_operation(&self, key: &RowOperationKey) -> RowOperationID {
        self.row_layout.get_row_operation_id(key)
    }
}

/// A value that a loop first resumes its coroutine with.
pub(super) struct ResumeValue {
    operand: Operand,
    /// Tells which member of the resume args holds the value.
    ty: Interned<MonoType>,
}

impl ResumeValue {
    pub(super) fn new(operand: impl Into<Operand>, ty: Interned<MonoType>) -> Self {
        Self { operand: operand.into(), ty }
    }

    /// What a frame that has not started is resumed with.
    pub(super) fn unit(engine: &TrackedEngine) -> Self {
        Self::new(Constant::Unit, MonoType::new_unit(engine))
    }
}

impl Emitter<'_> {
    /// Creates a loop that resumes `instance`, without entering it. Also
    /// returns the block after the resume, which [`Self::finish_loop`] ends.
    ///
    /// `frame_pointer` is evaluated on each iteration, since only the frame of
    /// this function survives a suspension.
    pub(super) async fn create_loop_header_and_resume(
        &mut self,
        instance: MonoCoroutineInstance,
        frame_pointer: Rvalue,
        forwarding: Forwarding,
        installed: Option<&InstalledCallbackHandler>,
        ctx: &Context<'_>,
    ) -> (LoopHeader, Block) {
        let resolver = self.resolver();
        let signature = resolver.coroutine_signature(&instance).await;
        let row_layout = signature.coroutine_effect_row_layout(self.engine()).await;

        let resume_signature = signature.resume_signature();
        let handler_records = installed.map_or_else(
            || ctx.get_handler_record_operands_for_signature(resume_signature),
            |installed| {
                ctx.get_handler_record_operands_for_run_with_body(resume_signature, installed)
            },
        );

        // The pointer is copied out before the resume: the values a clause
        // receives may share memory with where it was read from.
        let mut header_block = self.new_block();
        let loop_header_label = header_block.label();
        let coroutine_frame_pointer =
            self.bind_frame_pointer(&mut header_block, &instance, frame_pointer);

        let resume_args = self.new_temporary_place(signature.coroutine_resume_type(self.engine()));
        let returned_progress = self.new_progress_temporary_place(&signature);
        self.push_call(
            &mut header_block,
            Call::builder()
                .destination(returned_progress.clone())
                .callee(MonoFunctionInstance::CoroutineResume(instance).into())
                .arguments(vec![coroutine_frame_pointer.clone().into(), resume_args.clone().into()])
                .handler_records(handler_records)
                .build(),
        );

        let header = LoopHeader {
            signature,
            row_layout,
            forwarding,
            label: loop_header_label,
            resume_args,
            returned_progress,
            coroutine_frame_pointer,
        };
        (header, header_block)
    }

    /// Stores `pointer`, which points to a frame of `instance`, in a new local.
    pub(super) fn bind_frame_pointer(
        &mut self,
        block: &mut Block,
        instance: &MonoCoroutineInstance,
        pointer: Rvalue,
    ) -> Place {
        let engine = self.engine();
        let frame = AggregateType::CoroutineFrame(instance.clone());
        let frame_type = MonoType::new_aggregate(frame, engine);
        let pointer_type = MonoType::new_pointer(frame_type, PointerMutability::Mut, engine);
        self.bind(block, pointer_type, pointer)
    }

    pub(super) fn store_resume_value(
        &mut self,
        block: &mut Block,
        header: &LoopHeader,
        value: ResumeValue,
    ) {
        let place = header.place_of_resume_args_of_type(&value.ty, self.engine());
        self.store(block, place, value.operand);
    }

    /// Ends `block` by entering the loop, which first resumes with `value`.
    ///
    /// The state is stored once, so a forwarded operation needs nothing more to
    /// come back.
    pub(super) fn enter_loop(
        &mut self,
        mut block: Block,
        suspension: Option<OpenSuspension>,
        header: &LoopHeader,
        value: ResumeValue,
        ctx: &Context<'_>,
    ) {
        self.store_resume_value(&mut block, header, value);
        if let Some(suspension) = suspension {
            self.store_suspended_state(&mut block, suspension.point(), ctx);
            self.resume_loop(suspension.into_resumed(), header, header.label, ctx);
        }
        self.goto(block, header.label);
    }

    /// Ends `resumed` by entering `header` through `target` with the result of
    /// the operation that it forwarded.
    pub(super) fn resume_loop(
        &mut self,
        mut resumed: Block,
        header: &LoopHeader,
        target: Label,
        ctx: &Context<'_>,
    ) {
        let forwarded = self.forwarded_resume_args(&header.signature, ctx);
        self.assign(&mut resumed, header.resume_args.clone(), forwarded);
        self.goto(resumed, target);
    }

    fn forwarded_resume_args(
        &self,
        callee_signature: &CoroutineSignature,
        ctx: &Context<'_>,
    ) -> Rvalue {
        let engine = self.engine();
        let form = ctx.coroutine_form();
        let args = Operand::Copy(form.resume_args_place().clone());
        let own_row = form.signature();

        if own_row.need_reinterpret_on_resume_args(callee_signature) {
            Rvalue::Reinterpret(Reinterpret::new(
                args,
                own_row.coroutine_resume_type(engine),
                callee_signature.coroutine_resume_type(engine),
            ))
        } else {
            Rvalue::Use(args)
        }
    }

    /// Ends `after_resume`, the block after the resume of `header`: an
    /// operation in `handled` goes to its arm, and every other one is
    /// forwarded. Returns the block entered once the coroutine has completed.
    pub(super) fn finish_loop(
        &mut self,
        after_resume: Block,
        header: &LoopHeader,
        handled: &[(RowOperationID, Label)],
        ctx: &Context<'_>,
    ) -> Block {
        let tag = self.project(&header.returned_progress).coroutine_progress_tag();
        let mut switch = Switch::new(after_resume, tag);
        let returned = switch.add_new_block_to_case(self, CoroutineProgress::return_tag());
        let yielded = switch.add_new_block_to_case(self, CoroutineProgress::yield_tag());
        switch.finish(self);

        // Without clauses, a coroutine whose progress has the same type as the
        // resumed one's passes on the whole progress.
        if handled.is_empty() && header.forwards_whole_progress(ctx) {
            self.return_value(yielded, header.returned_progress.clone());
        } else {
            self.lower_yielded(yielded, header, handled, ctx);
        }

        returned
    }

    /// Ends `yielded` by entering the arm of the operation that was yielded.
    fn lower_yielded(
        &mut self,
        yielded: Block,
        header: &LoopHeader,
        handled: &[(RowOperationID, Label)],
        ctx: &Context<'_>,
    ) {
        let row_layout = header.row_layout();
        let tag = self.project(&header.returned_progress).coroutine_progress_yield_tag();
        let mut switch = Switch::new(yielded, tag);
        for operation in row_layout.row_operation_ids() {
            let tag = row_layout.yield_tag(operation);
            if let Some((_, arm)) = handled.iter().find(|(handled, _)| *handled == operation) {
                switch.add_jump(tag, *arm);
            } else {
                let arm = switch.add_new_block_to_case(self, tag);
                self.forward_operation(arm, header, operation, ctx);
            }
        }
        switch.finish(self);
    }
}
