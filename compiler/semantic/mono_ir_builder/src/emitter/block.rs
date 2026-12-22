use qbice::storage::intern::Interned;
use rayc_ir::ir_closure::CaptureID;
use rayc_mono_ir::{
    cfg::{self, BlockID, Terminator},
    function::MonoFunction,
    instruction::{Assign, Call, Instruction, SetDiscriminant},
    layout::{HandlerRecordID, VariantIndex},
    operand::{Constant, Operand},
    place::{FieldIndex, Place, Projection},
    rvalue::Rvalue,
    ty::MonoType,
};

use super::Emitter;

/// A block that other blocks can jump to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Label(BlockID);

/// The right to append to a block, which terminating it gives up.
#[derive(Debug)]
#[must_use = "a block should be terminated"]
pub(crate) struct Block(BlockID);

impl Block {
    /// The entry block of `output`, which only `Emitter::new` should take.
    pub(super) const fn entry(output: &MonoFunction) -> Self { Self(output.entry_block()) }

    pub(crate) const fn label(&self) -> Label { Label(self.0) }
}

/// A switch that ends a block, whose cases are being added.
#[derive(Debug)]
#[must_use = "a switch should be finished"]
pub(crate) struct Switch {
    block: Block,
    value: Operand,
    targets: Vec<(Constant, BlockID)>,
}

impl Switch {
    pub(crate) fn new(block: Block, value: impl Into<Operand>) -> Self {
        Self { block, value: value.into(), targets: Vec::new() }
    }

    /// Goes to `target` when the value is `constant`.
    pub(crate) fn add_jump(&mut self, constant: Constant, target: Label) {
        self.targets.push((constant, target.0));
    }

    /// Goes to the returned new block when the value is `constant`.
    pub(crate) fn add_new_block_to_case(
        &mut self,
        emit: &mut Emitter<'_>,
        constant: Constant,
    ) -> Block {
        let block = emit.new_block();
        self.add_jump(constant, block.label());
        block
    }

    /// Ends the block; any other value never happens.
    pub(crate) fn finish(self, emit: &mut Emitter<'_>) {
        let otherwise = emit.new_block();
        let label = otherwise.label();
        emit.terminate(otherwise, Terminator::Unreachable);
        self.finish_or(emit, label);
    }

    /// Ends the block; any other value goes to `otherwise`.
    pub(crate) fn finish_or(self, emit: &mut Emitter<'_>, otherwise: Label) {
        let switch = cfg::Switch::new(self.value, self.targets, otherwise.0);
        emit.terminate(self.block, Terminator::Switch(switch));
    }
}

impl Emitter<'_> {
    pub(crate) fn new_block(&mut self) -> Block { Block(self.output.create_block()) }

    pub(crate) fn assign(&mut self, block: &mut Block, destination: Place, value: Rvalue) {
        self.push(block, Instruction::Assign(Assign::new(destination, value)));
    }

    pub(crate) fn store(
        &mut self,
        block: &mut Block,
        destination: Place,
        value: impl Into<Operand>,
    ) {
        self.assign(block, destination, Rvalue::Use(value.into()));
    }

    /// Assigns `value` to a new temporary, and returns its place.
    pub(crate) fn bind(
        &mut self,
        block: &mut Block,
        ty: Interned<MonoType>,
        value: Rvalue,
    ) -> Place {
        let place = self.new_temporary_place(ty);
        self.assign(block, place.clone(), value);
        place
    }

    pub(crate) fn push_call(&mut self, block: &mut Block, call: Call) {
        self.push(block, Instruction::Call(call));
    }

    /// Frees the heap memory of `pointer`, without dropping what it holds.
    pub(crate) fn heap_free(&mut self, block: &mut Block, pointer: Place) {
        self.push(block, Instruction::HeapFree(pointer.into()));
    }

    /// Allocates uninitialized heap memory for a value of type `ty`, and stores
    /// the pointer to it in `pointer`.
    pub(crate) fn heap_allocate(
        &mut self,
        block: &mut Block,
        pointer: Place,
        ty: Interned<MonoType>,
    ) {
        self.assign(block, pointer, Rvalue::HeapAllocate(ty));
    }

    /// Makes the enum at `destination` hold `variant`, whose payload must be
    /// written already.
    pub(crate) fn set_discriminant(
        &mut self,
        block: &mut Block,
        destination: Place,
        variant: VariantIndex,
    ) {
        let instruction = SetDiscriminant::new(destination, variant);
        self.push(block, Instruction::SetDiscriminant(instruction));
    }

    /// Stores each of `members` in its projection of `destination`, which no
    /// operand may read.
    pub(crate) fn initialize_aggregate(
        &mut self,
        block: &mut Block,
        destination: &Place,
        members: impl IntoIterator<Item = (Projection, Operand)>,
    ) {
        for (projection, operand) in members {
            self.store(block, self.project(destination).with_projection(projection), operand);
        }
    }

    pub(crate) fn initialize_tuple(
        &mut self,
        block: &mut Block,
        destination: &Place,
        fields: impl IntoIterator<Item = Operand>,
    ) {
        let members = fields.into_iter().enumerate().map(|(index, operand)| {
            (Projection::TupleFieldIndex(FieldIndex::from_usize(index)), operand)
        });
        self.initialize_aggregate(block, destination, members);
    }

    pub(crate) fn initialize_environment(
        &mut self,
        block: &mut Block,
        destination: &Place,
        captures: impl IntoIterator<Item = (CaptureID, Operand)>,
        handler_records: impl IntoIterator<Item = (HandlerRecordID, Operand)>,
    ) {
        let captures = captures
            .into_iter()
            .map(|(capture, operand)| (Projection::EnvironmentCapture(capture), operand));
        let handler_records = handler_records
            .into_iter()
            .map(|(record, operand)| (Projection::EnvironmentHandlerRecord(record), operand));
        self.initialize_aggregate(block, destination, captures.chain(handler_records));
    }

    pub(crate) fn panic(&mut self, block: Block, message: Option<Interned<str>>) {
        self.terminate(block, Terminator::Panic(message));
    }

    pub(crate) fn goto(&mut self, block: Block, target: Label) {
        self.terminate(block, Terminator::Goto(target.0));
    }

    pub(crate) fn return_value(&mut self, block: Block, value: impl Into<Operand>) {
        self.terminate(block, Terminator::Return(Some(value.into())));
    }

    /// Takes the selected block, for code that still selects blocks to call
    /// code that takes them.
    #[deprecated(since = "0.1.0", note = "pass a `Block` instead")]
    pub(crate) const fn take_cursor(&self) -> Block { Block(self.block) }

    /// Selects `block`, for code that takes blocks to call code that still
    /// selects them.
    #[deprecated(since = "0.1.0", note = "pass a `Block` instead")]
    #[allow(clippy::needless_pass_by_value)]
    pub(crate) const fn set_cursor(&mut self, block: Block) { self.block = block.0; }

    #[allow(clippy::needless_pass_by_ref_mut)]
    fn push(&mut self, block: &mut Block, instruction: Instruction) {
        self.output.push_instruction(block.0, instruction);
    }

    #[allow(clippy::needless_pass_by_value)]
    fn terminate(&mut self, block: Block, terminator: Terminator) {
        self.output.set_terminator(block.0, terminator);
    }
}
