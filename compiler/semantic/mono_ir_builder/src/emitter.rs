use qbice::storage::intern::Interned;
use rayc_mono_ir::{
    MonoEffectInstance, MonoFunctionInstance,
    function::{Local, LocalID, LocalKind, MonoFunction},
    instruction::Call,
    operand::{Constant, Operand},
    place::{Place, PlaceProjector},
    signature::CoroutineSignature,
    ty::{AggregateType, EnvironmentSlot, MonoType},
};
use rayc_qbice::TrackedEngine;
use rayc_symbol::{
    GlobalSymbolID,
    core_item::{CoreRegistry, Intrinsic, get_core_registry},
};

use crate::resolver::Resolver;

mod block;

pub(crate) use block::{Block, Label, Switch};

/// The function being emitted. Instructions go to an explicit [`Block`].
pub(crate) struct Emitter<'a> {
    resolver: &'a Resolver,
    output: &'a mut MonoFunction,
    core_registry: Interned<CoreRegistry>,
}

impl<'a> Emitter<'a> {
    /// Also returns the entry block, the only way to append to it.
    pub(crate) async fn new(resolver: &'a Resolver, output: &'a mut MonoFunction) -> (Self, Block) {
        let entry = Block::entry(output);
        let core_registry = resolver.engine().get_core_registry().await;
        (Self { resolver, output, core_registry }, entry)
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
}
