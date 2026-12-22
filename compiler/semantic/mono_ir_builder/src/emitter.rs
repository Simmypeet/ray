use qbice::storage::intern::Interned;
use rayc_coroutine_frame_layout::suspension_point::SuspensionPointID;
use rayc_ir::ir_closure::CaptureID;
use rayc_mono_ir::{
    MonoEffectInstance, MonoFunctionInstance,
    cfg::{self, BlockID, Terminator},
    function::{Local, LocalID, LocalKind, MonoFunction},
    instruction::{Assign, Call, Instruction},
    layout::HandlerRecordID,
    operand::{Constant, Operand},
    place::{Place, PlaceProjector, Projection},
    rvalue::Rvalue,
    signature::CoroutineSignature,
    ty::{AggregateType, EnvironmentSlot, MonoType},
};
use rayc_qbice::TrackedEngine;
use rayc_symbol::{
    GlobalSymbolID,
    core_item::{CoreRegistry, Intrinsic, get_core_registry},
};

use crate::{context::Context, resolver::Resolver};

mod block;

pub(crate) use block::{Block, Switch};

/// The function being emitted, and the block that instructions go to.
pub(crate) struct Emitter<'a> {
    resolver: &'a Resolver,
    output: &'a mut MonoFunction,
    block: BlockID,
    core_registry: Interned<CoreRegistry>,
}

impl<'a> Emitter<'a> {
    /// Also returns the entry block, the only way to append to it.
    pub(crate) async fn new(resolver: &'a Resolver, output: &'a mut MonoFunction) -> (Self, Block) {
        let entry = Block::entry(output);
        let block = output.entry_block();
        let core_registry = resolver.engine().get_core_registry().await;
        (Self { resolver, output, block, core_registry }, entry)
    }

    pub(crate) const fn resolver(&self) -> &'a Resolver { self.resolver }

    pub(crate) const fn engine(&self) -> &'a TrackedEngine { self.resolver.engine() }

    /// The intrinsic that `function_id` declares, if any.
    pub(crate) fn intrinsic_of(&self, function_id: GlobalSymbolID) -> Option<Intrinsic> {
        self.core_registry.get_core_item_from_symbol_id(function_id)?.into_intrinsic()
    }

    /// The local that receives the environment, if the function has an
    /// environment slot.
    pub(crate) const fn environment_parameter(&self) -> Option<LocalID> {
        self.output.environment()
    }

    /// How the function receives its environment, if it has an environment
    /// slot.
    pub(crate) const fn environment_slot(&self) -> Option<&EnvironmentSlot> {
        self.output.signature().environment_slot()
    }

    /// The locals of the source parameters.
    pub(crate) fn parameter_ids(&self) -> impl ExactSizeIterator<Item = LocalID> + '_ {
        self.output.parameters()
    }

    /// The local that receives each handler record, with its effect.
    pub(crate) fn handler_record_parameters(
        &self,
    ) -> impl ExactSizeIterator<Item = (&MonoEffectInstance, LocalID)> + '_ {
        self.output.handler_records()
    }

    /// The place of a whole local.
    pub(crate) fn local_place(&self, local: LocalID) -> Place { Place::new(local, self.engine()) }

    /// Starts a projection of `place`.
    pub(crate) const fn project<'p>(&self, place: &'p Place) -> PlaceProjector<'p>
    where
        'a: 'p,
    {
        place.project(self.engine())
    }

    pub(crate) fn new_temporary_local(&mut self, ty: Interned<MonoType>) -> LocalID {
        self.output.insert_local(Local::new(ty, LocalKind::Temporary))
    }

    pub(crate) fn new_temporary_place(&mut self, ty: Interned<MonoType>) -> Place {
        let local = self.new_temporary_local(ty);
        self.local_place(local)
    }

    pub(crate) fn new_variable_place(&mut self, ty: Interned<MonoType>) -> Place {
        let local = self.output.insert_local(Local::new(ty, LocalKind::Variable));
        self.local_place(local)
    }

    /// A temporary for what a `coroutine_resume` with `signature` returns.
    pub(crate) fn new_progress_temporary_place(&mut self, signature: &CoroutineSignature) -> Place {
        let progress = AggregateType::CoroutineProgress(signature.progress().clone());
        self.new_temporary_place(MonoType::new_aggregate(progress, self.engine()))
    }

    /// A temporary for the unit result of calls whose result nothing reads.
    pub(crate) fn new_unit_place(&mut self) -> Place {
        self.new_temporary_place(MonoType::new_unit(self.engine()))
    }

    #[deprecated(since = "0.1.0", note = "pass a `Block` instead")]
    pub(crate) const fn entry_block(&self) -> BlockID { self.output.entry_block() }

    #[deprecated(since = "0.1.0", note = "pass a `Block` instead")]
    pub(crate) fn create_block(&mut self) -> BlockID { self.output.create_block() }

    #[deprecated(since = "0.1.0", note = "pass a `Block` instead")]
    pub(crate) const fn select_block(&mut self, block: BlockID) { self.block = block; }

    #[deprecated(since = "0.1.0", note = "pass a `Block` instead")]
    pub(crate) fn push_instruction(&mut self, instruction: Instruction) {
        self.output.push_instruction(self.block, instruction);
    }

    #[deprecated(since = "0.1.0", note = "pass a `Block` instead")]
    pub(crate) fn assign_at_cursor(&mut self, destination: Place, value: Rvalue) {
        self.push_instruction(Instruction::Assign(Assign::new(destination, value)));
    }

    /// Frees the heap memory that `pointer` points to, without dropping what
    /// it holds.
    ///
    /// ```c
    ///     ray_free(pointer);
    /// ```
    #[deprecated(since = "0.1.0", note = "pass a `Block` instead")]
    pub(crate) fn heap_free_at_cursor(&mut self, pointer: Place) {
        self.push_instruction(Instruction::HeapFree(Operand::Copy(pointer)));
    }

    /// Stores the value of `operand` in `destination`.
    #[deprecated(since = "0.1.0", note = "pass a `Block` instead")]
    pub(crate) fn store_at_cursor(&mut self, destination: Place, operand: Operand) {
        self.assign_at_cursor(destination, Rvalue::Use(operand));
    }

    #[deprecated(since = "0.1.0", note = "pass a `Block` instead")]
    pub(crate) fn store_constant(&mut self, destination: Place, constant: Constant) {
        self.store_at_cursor(destination, Operand::Constant(constant));
    }

    #[deprecated(since = "0.1.0", note = "pass a `Block` instead")]
    pub(crate) fn initialize_aggregate_at_cursor(
        &mut self,
        destination: &Place,
        members: impl IntoIterator<Item = (Projection, Operand)>,
    ) {
        let mut block = self.take_cursor();
        self.initialize_aggregate(&mut block, destination, members);
        self.set_cursor(block);
    }

    #[deprecated(since = "0.1.0", note = "pass a `Block` instead")]
    pub(crate) fn initialize_tuple_at_cursor(
        &mut self,
        destination: &Place,
        fields: impl IntoIterator<Item = Operand>,
    ) {
        let mut block = self.take_cursor();
        self.initialize_tuple(&mut block, destination, fields);
        self.set_cursor(block);
    }

    #[deprecated(since = "0.1.0", note = "pass a `Block` instead")]
    pub(crate) fn initialize_environment_at_cursor(
        &mut self,
        destination: &Place,
        captures: impl IntoIterator<Item = (CaptureID, Operand)>,
        handler_records: impl IntoIterator<Item = (HandlerRecordID, Operand)>,
    ) {
        let mut block = self.take_cursor();
        self.initialize_environment(&mut block, destination, captures, handler_records);
        self.set_cursor(block);
    }

    #[deprecated(since = "0.1.0", note = "pass a `Block` instead")]
    pub(crate) fn push_call_at_cursor(&mut self, call: Call) {
        self.push_instruction(Instruction::Call(call));
    }

    /// Calls `callee`, passing `handler_records` to its handler-record slots.
    pub(crate) async fn lower_call_with_args(
        &mut self,
        block: &mut Block,
        callee: MonoFunctionInstance,
        arguments: Vec<Operand>,
        handler_records: Vec<Operand>,
        destination: Place,
    ) {
        let callee_signature = self.resolver().function_signature(&callee).await;
        let is_void = callee_signature.return_type().is_void();
        let callee = Operand::Function(callee);

        // if the function has `void` return type, which is mostly from `extern
        // def`, we don't need to assign the return value to the
        // destination place
        let call_destination = (!is_void).then(|| destination.clone());

        self.push_call(
            block,
            Call::builder()
                .maybe_destination(call_destination)
                .callee(callee)
                .arguments(arguments)
                .handler_records(handler_records)
                .build(),
        );

        // if we are calling a `void`  function, we need to assign "fake" unit
        // value to the destination place. (Actually, we don't need to
        // assign anything, since unit type has only one value, and we
        // can just use uninitialized value)
        if is_void {
            self.store(block, destination, Constant::Unit);
        }
    }

    #[deprecated(since = "0.1.0", note = "pass a `Block` instead")]
    pub(crate) fn set_terminator(&mut self, terminator: Terminator) {
        self.output.set_terminator(self.block, terminator);
    }

    /// Ends the selected block with a switch on `value`, whose values other
    /// than those of `targets` never happen.
    #[deprecated(since = "0.1.0", note = "pass a `Block` instead")]
    pub(crate) fn set_switch_terminator(
        &mut self,
        value: Operand,
        targets: Vec<(Constant, BlockID)>,
    ) {
        let otherwise = self.in_new_block(|emit| emit.set_terminator(Terminator::Unreachable));
        self.set_terminator(Terminator::Switch(cfg::Switch::new(value, targets, otherwise)));
    }

    /// Creates a block and fills it with `emit`, which should terminate it. The
    /// current block stays selected afterwards.
    #[deprecated(since = "0.1.0", note = "pass a `Block` instead")]
    pub(crate) fn in_new_block(&mut self, emit: impl FnOnce(&mut Self)) -> BlockID {
        let block = self.create_block();
        self.in_block(block, emit);

        block
    }

    /// Fills `block` with `emit`, and returns what it returns. The current
    /// block stays selected afterwards.
    #[deprecated(since = "0.1.0", note = "pass a `Block` instead")]
    pub(crate) fn in_block<R>(&mut self, block: BlockID, emit: impl FnOnce(&mut Self) -> R) -> R {
        let previous = self.block;
        self.block = block;
        let result = emit(self);
        self.block = previous;

        result
    }

    /// The block that instructions go to.
    #[deprecated(since = "0.1.0", note = "pass a `Block` instead")]
    pub(crate) const fn selected_block(&self) -> BlockID { self.block }

    /// Fills the resume entry of `point` with `emit`, which should terminate
    /// it. The dispatch of `coroutine_resume` enters that block when the frame
    /// is suspended at `point`. The current block stays selected afterwards.
    #[deprecated(since = "0.1.0", note = "pass a `Block` instead")]
    pub(crate) fn fill_resume_entry(
        &mut self,
        point: SuspensionPointID,
        ctx: &Context<'_>,
        emit: impl FnOnce(&mut Self),
    ) {
        let block = ctx.coroutine_form().claim_resume_entry(point);
        self.in_block(block, emit);
    }
}
