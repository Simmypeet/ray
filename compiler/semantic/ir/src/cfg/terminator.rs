use bon::Builder;
use qbice::{Decode, Encode, StableHash, storage::intern::Interned};
use rayc_arena::ID;
use rayc_hash::FxHashMap;
use rayc_lexical::tree::RelativeSpan;
use rayc_symbol::GlobalSymbolID;

use super::BlockID;
use crate::{
    address::Address,
    cfg::{Block, Cfg},
    ir_expr::IRExprID,
    ir_function::IRFunction,
    visit::{
        TypeSite, TypeVisitor, TypeVisitorMut, TypeVisitorMutAsync, VisitType, VisitTypeMut,
        VisitTypeMutAsync,
    },
};

mod suspendable;

pub use suspendable::{
    Call, CallTarget, Handle, HandledEffect, HandledFunction, Invocation, Invoke, OperationHandler,
    Perform, RunWith, Suspendable, Suspension,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
pub struct Jump {
    target: BlockID,
    argument: Option<IRExprID>,
}

impl Jump {
    #[must_use]
    pub const fn new(target: BlockID) -> Self { Self { target, argument: None } }

    #[must_use]
    pub const fn with_argument(target: BlockID, argument: IRExprID) -> Self {
        Self { target, argument: Some(argument) }
    }

    #[must_use]
    pub const fn target(&self) -> BlockID { self.target }

    #[must_use]
    pub const fn argument(&self) -> Option<IRExprID> { self.argument }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
pub struct Conditional {
    condition: IRExprID,
    true_block: BlockID,
    false_block: BlockID,
}

impl Conditional {
    #[must_use]
    pub const fn new(condition: IRExprID, true_block: BlockID, false_block: BlockID) -> Self {
        Self { condition, true_block, false_block }
    }

    #[must_use]
    pub const fn condition(&self) -> IRExprID { self.condition }

    #[must_use]
    pub const fn then_block(&self) -> BlockID { self.true_block }

    #[must_use]
    pub const fn else_block(&self) -> BlockID { self.false_block }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
pub enum ControlFlowEdgeKind {
    Jump,
    ConditionalTrue,
    ConditionalFalse,
    InvokeResume,
    InvokeAbandon,
    HandleReturn,
    HandleClause(GlobalSymbolID),
    HandleAbandon,
    VariantSwitchCase(GlobalSymbolID),
    VariantSwitchOtherwise,
}

impl ControlFlowEdgeKind {
    /// Returns whether the source's terminator gives its results to the
    /// target's parameters, which then has this edge as its only one.
    #[must_use]
    pub const fn gives_results(self) -> bool {
        match self {
            Self::InvokeResume | Self::HandleReturn | Self::HandleClause(_) => true,
            Self::Jump
            | Self::ConditionalTrue
            | Self::ConditionalFalse
            | Self::InvokeAbandon
            | Self::HandleAbandon
            | Self::VariantSwitchCase(_)
            | Self::VariantSwitchOtherwise => false,
        }
    }
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode, Builder,
)]
pub struct ControlFlowEdge {
    kind: ControlFlowEdgeKind,
    source: BlockID,
    target: BlockID,
}

impl ControlFlowEdge {
    #[must_use]
    pub const fn new(kind: ControlFlowEdgeKind, source: BlockID, target: BlockID) -> Self {
        Self { kind, source, target }
    }

    #[must_use]
    pub const fn kind(&self) -> ControlFlowEdgeKind { self.kind }

    #[must_use]
    pub const fn source(&self) -> BlockID { self.source }

    #[must_use]
    pub const fn target(&self) -> BlockID { self.target }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
pub struct Panic {
    message: Option<Interned<str>>,
}

impl Panic {
    #[must_use]
    pub const fn new(message: Option<Interned<str>>) -> Self { Self { message } }

    #[must_use]
    pub const fn message(&self) -> Option<&Interned<str>> { self.message.as_ref() }
}

#[derive(Debug, Clone, PartialEq, Eq, StableHash, Encode, Decode)]
pub struct VariantSwitch {
    address: Address,
    cases: FxHashMap<GlobalSymbolID, BlockID>,
    otherwise: Option<BlockID>,
    scrutinee_span: RelativeSpan,
}

impl VariantSwitch {
    #[must_use]
    pub const fn new(
        address: Address,
        cases: FxHashMap<GlobalSymbolID, BlockID>,
        otherwise: Option<BlockID>,
        scrutinee_span: RelativeSpan,
    ) -> Self {
        Self { address, cases, otherwise, scrutinee_span }
    }

    #[must_use]
    pub const fn scrutinee_span(&self) -> RelativeSpan { self.scrutinee_span }

    #[must_use]
    pub const fn address(&self) -> &Address { &self.address }

    #[must_use]
    pub fn cases(&self) -> impl ExactSizeIterator<Item = (GlobalSymbolID, BlockID)> {
        self.cases.iter().map(|(variant_id, block)| (*variant_id, *block))
    }

    #[must_use]
    pub const fn otherwise(&self) -> Option<BlockID> { self.otherwise }

    /// Returns whether the enum may hold `variant_id` when control leaves the
    /// switch through an edge of kind `edge`.
    #[must_use]
    pub fn may_hold(&self, edge: ControlFlowEdgeKind, variant_id: GlobalSymbolID) -> bool {
        match edge {
            ControlFlowEdgeKind::VariantSwitchCase(case) => case == variant_id,
            ControlFlowEdgeKind::VariantSwitchOtherwise => !self.cases.contains_key(&variant_id),

            ControlFlowEdgeKind::Jump
            | ControlFlowEdgeKind::ConditionalTrue
            | ControlFlowEdgeKind::ConditionalFalse
            | ControlFlowEdgeKind::InvokeResume
            | ControlFlowEdgeKind::InvokeAbandon
            | ControlFlowEdgeKind::HandleReturn
            | ControlFlowEdgeKind::HandleClause(_)
            | ControlFlowEdgeKind::HandleAbandon => {
                panic!("an edge of a switch is one of its cases or its otherwise")
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, StableHash, Encode, Decode)]
pub enum Terminator {
    Jump(Jump),
    Conditional(Conditional),
    Return(Option<IRExprID>),
    VariantSwitch(VariantSwitch),
    Suspendable(Suspendable),
    Abandon,
    // TODO: Let's rather make a `Panic` instruction instead of making this a terminator.
    Panic(Panic),
    /// Ends a block that control never reaches the end of, such as one after a
    /// call that returns `!`.
    Unreachable,
}

impl Cfg {
    /// Returns the outgoing edges from the given block.
    pub fn outgoing_edges(&self, block_id: ID<Block>) -> impl Iterator<Item = ControlFlowEdge> {
        let block = self.blocks.get(block_id).unwrap();
        block
            .terminator()
            .into_iter()
            .flat_map(move |terminator| terminator.outgoing_edges(block_id))
    }

    /// Returns the incoming edges to the given block.
    pub fn incoming_edges(&self, block_id: ID<Block>) -> impl Iterator<Item = ControlFlowEdge> {
        std::iter::from_coroutine(
            #[coroutine]
            move || {
                for &pred in &self.blocks.get(block_id).unwrap().predecessors {
                    let outgoings = self.outgoing_edges(pred);

                    for edge in outgoings.filter(move |x| x.target == block_id) {
                        yield edge;
                    }
                }
            },
        )
    }

    /// Redirects `edge` through a new empty block that unconditionally jumps
    /// to the original target, and returns the new block.
    pub(crate) fn split_edge(&mut self, edge: ControlFlowEdge) -> BlockID {
        let split_block = self.create_block();
        let argument = self.redirect_edge(edge, split_block);

        if edge.kind().gives_results() {
            let params = std::mem::take(&mut self.blocks[edge.target].params);
            self.blocks[split_block].params = params;
        }

        self.set_terminator(split_block, Terminator::Jump(Jump { target: edge.target, argument }));
        split_block
    }

    /// Points `edge` at `new_target` and returns the argument it passed.
    fn redirect_edge(&mut self, edge: ControlFlowEdge, new_target: BlockID) -> Option<IRExprID> {
        // Update the selected terminator arm and determine whether another arm
        // still connects the original source and target.
        let source = self.blocks.get_mut(edge.source()).expect("Source block should exist");
        let terminator = source.terminator.as_mut().expect("Source block should be sealed");

        let mut argument = None;
        let target = match (edge.kind, &mut *terminator) {
            (ControlFlowEdgeKind::Jump, Terminator::Jump(jump)) => {
                argument = jump.argument.take();
                &mut jump.target
            }
            (ControlFlowEdgeKind::ConditionalTrue, Terminator::Conditional(conditional)) => {
                &mut conditional.true_block
            }
            (ControlFlowEdgeKind::ConditionalFalse, Terminator::Conditional(conditional)) => {
                &mut conditional.false_block
            }
            (
                ControlFlowEdgeKind::InvokeResume,
                Terminator::Suspendable(Suspendable::Invoke(invoke)),
            ) => &mut invoke.resume,
            (
                ControlFlowEdgeKind::InvokeAbandon,
                Terminator::Suspendable(Suspendable::Invoke(invoke)),
            ) => invoke.abandon.as_mut().expect("Abandon edge should have an abandon block"),
            (
                ControlFlowEdgeKind::HandleReturn,
                Terminator::Suspendable(Suspendable::Handle(handle)),
            ) => &mut handle.return_block(),
            (
                ControlFlowEdgeKind::HandleClause(operation_id),
                Terminator::Suspendable(Suspendable::Handle(handle)),
            ) => handle.clause_block_mut(operation_id),
            (
                ControlFlowEdgeKind::HandleAbandon,
                Terminator::Suspendable(Suspendable::Handle(handle)),
            ) => handle.abandon_block_mut(),
            (
                ControlFlowEdgeKind::VariantSwitchCase(variant_id),
                Terminator::VariantSwitch(variant_switch),
            ) => {
                variant_switch.cases.get_mut(&variant_id).expect("Clause edge should have a clause")
            }
            (
                ControlFlowEdgeKind::VariantSwitchOtherwise,
                Terminator::VariantSwitch(variant_switch),
            ) => variant_switch
                .otherwise
                .as_mut()
                .expect("Otherwise edge should have an otherwise block"),

            (
                ControlFlowEdgeKind::Jump
                | ControlFlowEdgeKind::ConditionalTrue
                | ControlFlowEdgeKind::ConditionalFalse
                | ControlFlowEdgeKind::InvokeResume
                | ControlFlowEdgeKind::InvokeAbandon
                | ControlFlowEdgeKind::HandleReturn
                | ControlFlowEdgeKind::HandleClause(_)
                | ControlFlowEdgeKind::VariantSwitchCase(_)
                | ControlFlowEdgeKind::VariantSwitchOtherwise
                | ControlFlowEdgeKind::HandleAbandon,
                Terminator::Jump(_)
                | Terminator::Conditional(_)
                | Terminator::Return(_)
                | Terminator::Suspendable(_)
                | Terminator::Abandon
                | Terminator::Panic(_)
                | Terminator::VariantSwitch(_)
                | Terminator::Unreachable,
            ) => panic!("Edge kind should match its terminator"),
        };
        assert_eq!(*target, edge.target, "Edge target should match its terminator");
        *target = new_target;
        let still_targets_original = terminator.jump_targets().any(|target| target == edge.target);

        // Keep the cached predecessor sets consistent with the rewritten
        // terminator, including parallel edges between the same two blocks.
        self.blocks[new_target].predecessors.insert(edge.source);
        if !still_targets_original {
            self.blocks[edge.target].predecessors.remove(&edge.source);
        }

        argument
    }
}

impl Terminator {
    /// Returns the [`Suspendable`] this terminator suspends on, if it is a
    /// suspension point.
    #[must_use]
    pub fn suspending(&self) -> Option<&Suspendable> {
        self.as_suspendable().filter(|suspendable| suspendable.abandon_block().is_some())
    }

    #[must_use]
    pub const fn as_suspendable(&self) -> Option<&Suspendable> {
        match self {
            Self::Suspendable(suspendable) => Some(suspendable),
            Self::Jump(_)
            | Self::Conditional(_)
            | Self::Return(_)
            | Self::VariantSwitch(_)
            | Self::Abandon
            | Self::Panic(_)
            | Self::Unreachable => None,
        }
    }

    pub fn jump_targets(&self) -> impl Iterator<Item = BlockID> + '_ {
        self.direct_jump_targets().chain(self.abandon_block())
    }

    #[must_use]
    pub const fn read_address(&self) -> Option<&Address> {
        match self {
            Self::VariantSwitch(variant_switch) => Some(&variant_switch.address),
            Self::Jump(_)
            | Self::Conditional(_)
            | Self::Return(_)
            | Self::Suspendable(_)
            | Self::Abandon
            | Self::Panic(_)
            | Self::Unreachable => None,
        }
    }

    /// Iterates over the successors control can reach in direct form, where
    /// a function is never suspended: every jump target but the abandon
    /// block.
    pub fn direct_jump_targets(&self) -> impl Iterator<Item = BlockID> + '_ {
        std::iter::from_coroutine(
            #[coroutine]
            || match self {
                Self::Jump(jump) => {
                    yield jump.target;
                }
                Self::Conditional(conditional) => {
                    yield conditional.true_block;
                    yield conditional.false_block;
                }
                Self::VariantSwitch(variant_switch) => {
                    for block in variant_switch.cases.values() {
                        yield *block;
                    }

                    if let Some(otherwise) = variant_switch.otherwise {
                        yield otherwise;
                    }
                }
                Self::Suspendable(Suspendable::Invoke(invoke)) => {
                    yield invoke.resume;
                }
                Self::Suspendable(Suspendable::Handle(handle)) => {
                    yield handle.return_block();

                    for (_, block) in handle.clauses() {
                        yield block;
                    }
                }

                Self::Abandon | Self::Panic(_) | Self::Unreachable | Self::Return(_) => {}
            },
        )
    }

    /// Returns the block taken when the function is dropped while it is
    /// suspended at this terminator, if there is one.
    #[must_use]
    pub const fn abandon_block(&self) -> Option<BlockID> {
        match self {
            Self::Suspendable(suspendable) => suspendable.abandon_block(),
            Self::Jump(_)
            | Self::Conditional(_)
            | Self::Return(_)
            | Self::Abandon
            | Self::Panic(_)
            | Self::VariantSwitch(_)
            | Self::Unreachable => None,
        }
    }

    /// Returns whether this terminator ends an abandon block.
    #[must_use]
    pub const fn is_abandon(&self) -> bool { matches!(self, Self::Abandon) }

    /// Returns whether this terminator leaves the function with every scope
    /// unwound: a return, or the end of an abandon block. A panic does not.
    #[must_use]
    pub const fn is_exit_and_unwind(&self) -> bool {
        match self {
            Self::Return(_) | Self::Abandon => true,
            Self::Jump(_)
            | Self::Conditional(_)
            | Self::Suspendable(_)
            | Self::Panic(_)
            | Self::VariantSwitch(_)
            | Self::Unreachable => false,
        }
    }

    /// Returns the value this terminator returns from the function, if any.
    #[must_use]
    pub const fn returned_value(&self) -> Option<IRExprID> {
        match self {
            Self::Return(value) => *value,
            Self::Jump(_)
            | Self::Conditional(_)
            | Self::Suspendable(_)
            | Self::Abandon
            | Self::Panic(_)
            | Self::VariantSwitch(_)
            | Self::Unreachable => None,
        }
    }

    #[must_use]
    pub const fn as_variant_switch(&self) -> Option<&VariantSwitch> {
        match self {
            Self::VariantSwitch(switch) => Some(switch),
            Self::Jump(_)
            | Self::Conditional(_)
            | Self::Return(_)
            | Self::Suspendable(_)
            | Self::Abandon
            | Self::Panic(_)
            | Self::Unreachable => None,
        }
    }

    /// Returns the argument this terminator passes to the parameter of its
    /// target: none unless it is a [`Jump`].
    #[must_use]
    pub const fn jump_argument(&self) -> Option<IRExprID> {
        match self {
            Self::Jump(jump) => jump.argument,
            Self::Conditional(_)
            | Self::Return(_)
            | Self::Suspendable(_)
            | Self::Abandon
            | Self::Panic(_)
            | Self::VariantSwitch(_)
            | Self::Unreachable => None,
        }
    }

    /// Iterates over the values the terminator consumes.
    pub fn operands(&self) -> impl Iterator<Item = IRExprID> + '_ {
        let (value, suspendable) = match self {
            Self::Conditional(conditional) => (Some(conditional.condition()), None),
            Self::Return(value) => (*value, None),
            Self::Jump(jump) => (jump.argument, None),
            Self::Suspendable(suspendable) => (None, Some(suspendable)),
            Self::Abandon | Self::Panic(_) | Self::VariantSwitch(_) | Self::Unreachable => {
                (None, None)
            }
        };

        value.into_iter().chain(suspendable.into_iter().flat_map(Suspendable::operands))
    }

    /// Returns the outgoing edges of this terminator, which ends `source`.
    pub fn outgoing_edges(&self, source: BlockID) -> impl Iterator<Item = ControlFlowEdge> + '_ {
        let edge = move |kind, target| ControlFlowEdge::new(kind, source, target);

        std::iter::from_coroutine(
            #[coroutine]
            move || match self {
                Self::Jump(jump) => yield edge(ControlFlowEdgeKind::Jump, jump.target),
                Self::Conditional(conditional) => {
                    yield edge(ControlFlowEdgeKind::ConditionalTrue, conditional.true_block);
                    yield edge(ControlFlowEdgeKind::ConditionalFalse, conditional.false_block);
                }
                Self::VariantSwitch(variant_switch) => {
                    for (variant_id, target) in &variant_switch.cases {
                        yield edge(ControlFlowEdgeKind::VariantSwitchCase(*variant_id), *target);
                    }
                    if let Some(otherwise) = variant_switch.otherwise {
                        yield edge(ControlFlowEdgeKind::VariantSwitchOtherwise, otherwise);
                    }
                }
                Self::Suspendable(Suspendable::Invoke(invoke)) => {
                    yield edge(ControlFlowEdgeKind::InvokeResume, invoke.resume);
                    if let Some(abandon) = invoke.abandon {
                        yield edge(ControlFlowEdgeKind::InvokeAbandon, abandon);
                    }
                }
                Self::Suspendable(Suspendable::Handle(handle)) => {
                    yield edge(ControlFlowEdgeKind::HandleReturn, handle.return_block());
                    for (operation_id, block) in handle.clauses() {
                        yield edge(ControlFlowEdgeKind::HandleClause(operation_id), block);
                    }
                    if let Some(abandon) = handle.abandon() {
                        yield edge(ControlFlowEdgeKind::HandleAbandon, abandon);
                    }
                }
                Self::Return(_) | Self::Abandon | Self::Panic(_) | Self::Unreachable => {}
            },
        )
    }
}

impl IRFunction {
    /// Iterates over the parameters of the targets of `terminator`, which it
    /// defines.
    pub fn successor_params<'a>(
        &'a self,
        terminator: &'a Terminator,
    ) -> impl Iterator<Item = IRExprID> + 'a {
        terminator.jump_targets().flat_map(|target| self.block_params(target).iter().copied())
    }

    /// Returns the parameter that receives the result of `suspendable`.
    #[must_use]
    pub fn result_param(&self, suspendable: &Suspendable) -> IRExprID {
        *self
            .block_params(suspendable.result_block())
            .first()
            .expect("a result block has a parameter")
    }

    /// Returns the parameter `jump` passes its argument to.
    #[must_use]
    pub fn jump_param(&self, jump: &Jump) -> Option<IRExprID> {
        self.block_params(jump.target()).first().copied()
    }
}

impl VisitType for Terminator {
    fn visit_types<V: TypeVisitor>(&self, site: TypeSite, visitor: &mut V) {
        match self {
            Self::Suspendable(suspendable) => suspendable.visit_types(site, visitor),
            Self::Jump(_)
            | Self::Conditional(_)
            | Self::Return(_)
            | Self::VariantSwitch(_)
            | Self::Abandon
            | Self::Panic(_)
            | Self::Unreachable => {}
        }
    }
}

impl VisitTypeMut for Terminator {
    fn visit_types_mut<V: TypeVisitorMut>(&mut self, site: TypeSite, visitor: &mut V) {
        match self {
            Self::Suspendable(suspendable) => suspendable.visit_types_mut(site, visitor),
            Self::Jump(_)
            | Self::Conditional(_)
            | Self::Return(_)
            | Self::VariantSwitch(_)
            | Self::Abandon
            | Self::Panic(_)
            | Self::Unreachable => {}
        }
    }
}

impl VisitTypeMutAsync for Terminator {
    async fn visit_types_mut_async<V: TypeVisitorMutAsync>(
        &mut self,
        site: TypeSite,
        visitor: &mut V,
    ) {
        match self {
            Self::Suspendable(suspendable) => {
                suspendable.visit_types_mut_async(site, visitor).await;
            }
            Self::Jump(_)
            | Self::Conditional(_)
            | Self::Return(_)
            | Self::VariantSwitch(_)
            | Self::Abandon
            | Self::Panic(_)
            | Self::Unreachable => {}
        }
    }
}
