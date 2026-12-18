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

/// Ends a block at a suspension point: an expression from which control may
/// not come back, because the function may be suspended there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
pub struct Suspend {
    evaluating_expression: IRExprID,
    resume: BlockID,
    abandon: BlockID,
}

impl Suspend {
    #[must_use]
    pub const fn new(evaluating_expression: IRExprID, resume: BlockID, abandon: BlockID) -> Self {
        Self { evaluating_expression, resume, abandon }
    }

    #[must_use]
    pub const fn evaluating_expression(&self) -> IRExprID { self.evaluating_expression }

    #[must_use]
    pub const fn resume_block(&self) -> BlockID { self.resume }

    #[must_use]
    pub const fn abandon_block(&self) -> BlockID { self.abandon }
}

#[derive(Debug, Clone, PartialEq, Eq, StableHash, Encode, Decode)]
pub struct HandleClause {
    received_yielded_values: Vec<IRExprID>,
    block: BlockID,
}

impl HandleClause {
    #[must_use]
    pub const fn new(received_yielded_values: Vec<IRExprID>, block: BlockID) -> Self {
        Self { received_yielded_values, block }
    }

    #[must_use]
    pub fn received_yielded_values(&self) -> &[IRExprID] { &self.received_yielded_values }

    #[must_use]
    pub const fn block(&self) -> BlockID { self.block }
}

/// Represents the `handle coro(arg)` expression.
#[derive(Debug, Clone, PartialEq, Eq, StableHash, Encode, Decode)]
pub struct Handle {
    #[allow(clippy::struct_field_names)]
    handle_expression: IRExprID,
    return_block: BlockID,
    clauses: FxHashMap<GlobalSymbolID, HandleClause>,
    abandon: Option<BlockID>,
}

impl Handle {
    #[must_use]
    pub const fn new(
        handle_expression: IRExprID,
        return_block: BlockID,
        clauses: FxHashMap<GlobalSymbolID, HandleClause>,
        abandon: Option<BlockID>,
    ) -> Self {
        Self { handle_expression, return_block, clauses, abandon }
    }

    #[must_use]
    pub const fn handle_expression(&self) -> IRExprID { self.handle_expression }

    #[must_use]
    pub const fn return_block(&self) -> BlockID { self.return_block }

    #[must_use]
    pub fn clauses(&self) -> impl ExactSizeIterator<Item = (GlobalSymbolID, &HandleClause)> {
        self.clauses.iter().map(|(operation_id, clause)| (*operation_id, clause))
    }

    pub(super) fn clause_block_mut(&mut self, operation_id: GlobalSymbolID) -> &mut BlockID {
        &mut self.clauses.get_mut(&operation_id).expect("Clause edge should have a clause").block
    }

    #[must_use]
    pub const fn abandon_block(&self) -> Option<BlockID> { self.abandon }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
pub enum ControlFlowEdgeKind {
    Jump,
    ConditionalTrue,
    ConditionalFalse,
    SuspendResume,
    SuspendAbandon,
    HandleReturn,
    HandleClause(GlobalSymbolID),
    HandleAbandon,
    VariantSwitchCase(GlobalSymbolID),
    VariantSwitchOtherwise,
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
}

#[derive(Debug, Clone, PartialEq, Eq, StableHash, Encode, Decode)]
pub enum Terminator {
    Jump(Jump),
    Conditional(Conditional),
    Return(Option<IRExprID>),
    VariantSwitch(VariantSwitch),
    Suspend(Suspend),
    Handle(Handle),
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

        std::iter::from_coroutine(
            #[coroutine]
            move || match block.terminator() {
                Some(Terminator::Jump(jump)) => {
                    yield ControlFlowEdge::new(ControlFlowEdgeKind::Jump, block_id, jump.target);
                }
                Some(Terminator::Conditional(conditional)) => {
                    yield ControlFlowEdge::new(
                        ControlFlowEdgeKind::ConditionalTrue,
                        block_id,
                        conditional.true_block,
                    );
                    yield ControlFlowEdge::new(
                        ControlFlowEdgeKind::ConditionalFalse,
                        block_id,
                        conditional.false_block,
                    );
                }

                Some(Terminator::VariantSwitch(variant_switch)) => {
                    for (variant_id, target) in &variant_switch.cases {
                        yield ControlFlowEdge::new(
                            ControlFlowEdgeKind::VariantSwitchCase(*variant_id),
                            block_id,
                            *target,
                        );
                    }

                    if let Some(otherwise) = variant_switch.otherwise {
                        yield ControlFlowEdge::new(
                            ControlFlowEdgeKind::VariantSwitchOtherwise,
                            block_id,
                            otherwise,
                        );
                    }
                }

                Some(Terminator::Suspend(suspend)) => {
                    yield ControlFlowEdge::new(
                        ControlFlowEdgeKind::SuspendResume,
                        block_id,
                        suspend.resume,
                    );
                    yield ControlFlowEdge::new(
                        ControlFlowEdgeKind::SuspendAbandon,
                        block_id,
                        suspend.abandon,
                    );
                }

                Some(Terminator::Handle(handle)) => {
                    yield ControlFlowEdge::new(
                        ControlFlowEdgeKind::HandleReturn,
                        block_id,
                        handle.return_block,
                    );

                    for (operation_id, clause) in &handle.clauses {
                        yield ControlFlowEdge::new(
                            ControlFlowEdgeKind::HandleClause(*operation_id),
                            block_id,
                            clause.block,
                        );
                    }

                    if let Some(abandon) = handle.abandon {
                        yield ControlFlowEdge::new(
                            ControlFlowEdgeKind::HandleAbandon,
                            block_id,
                            abandon,
                        );
                    }
                }
                Some(
                    Terminator::Return(_)
                    | Terminator::Abandon
                    | Terminator::Panic(_)
                    | Terminator::Unreachable,
                )
                | None => {}
            },
        )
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
            (ControlFlowEdgeKind::SuspendResume, Terminator::Suspend(suspend)) => {
                &mut suspend.resume
            }
            (ControlFlowEdgeKind::SuspendAbandon, Terminator::Suspend(suspend)) => {
                &mut suspend.abandon
            }
            (ControlFlowEdgeKind::HandleReturn, Terminator::Handle(handle)) => {
                &mut handle.return_block
            }
            (ControlFlowEdgeKind::HandleClause(operation_id), Terminator::Handle(handle)) => {
                handle.clause_block_mut(operation_id)
            }
            (ControlFlowEdgeKind::HandleAbandon, Terminator::Handle(handle)) => {
                handle.abandon.as_mut().expect("Abandon edge should have an abandon block")
            }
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
                | ControlFlowEdgeKind::SuspendResume
                | ControlFlowEdgeKind::SuspendAbandon
                | ControlFlowEdgeKind::HandleReturn
                | ControlFlowEdgeKind::HandleClause(_)
                | ControlFlowEdgeKind::VariantSwitchCase(_)
                | ControlFlowEdgeKind::VariantSwitchOtherwise
                | ControlFlowEdgeKind::HandleAbandon,
                Terminator::Jump(_)
                | Terminator::Conditional(_)
                | Terminator::Return(_)
                | Terminator::Suspend(_)
                | Terminator::Handle(_)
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
    /// Determines whether this terminator is a suspension point. And if it is,
    /// returns the expression it evaluates
    #[must_use]
    pub const fn suspending_expr(&self) -> Option<IRExprID> {
        match self {
            Self::Suspend(suspend) => Some(suspend.evaluating_expression),
            Self::Handle(handle) if handle.abandon.is_some() => Some(handle.handle_expression),

            Self::Handle(_)
            | Self::Abandon
            | Self::Panic(_)
            | Self::Unreachable
            | Self::Jump(_)
            | Self::Conditional(_)
            | Self::VariantSwitch(_)
            | Self::Return(_) => None,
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
            | Self::Suspend(_)
            | Self::Handle(_)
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
                Self::Suspend(suspend) => {
                    yield suspend.resume;
                }
                Self::Handle(handle) => {
                    yield handle.return_block;

                    for clause in handle.clauses.values() {
                        yield clause.block;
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
            Self::Suspend(suspend) => Some(suspend.abandon),
            Self::Handle(handle) => handle.abandon,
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
            | Self::Suspend(_)
            | Self::Handle(_)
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
            | Self::Suspend(_)
            | Self::Handle(_)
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
            | Self::Suspend(_)
            | Self::Handle(_)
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
            | Self::Suspend(_)
            | Self::Handle(_)
            | Self::Abandon
            | Self::Panic(_)
            | Self::VariantSwitch(_)
            | Self::Unreachable => None,
        }
    }

    /// Iterates over the values this terminator consumes: the condition of a
    /// branch, the returned value, or the argument of a jump.
    ///
    /// The operands of an [evaluated expression](Self::evaluated_expressions)
    /// are consumed by that expression, not by the terminator.
    pub fn used_values(&self) -> impl Iterator<Item = IRExprID> + '_ {
        let value = match self {
            Self::Conditional(conditional) => Some(conditional.condition()),
            Self::Return(value) => *value,
            Self::Jump(_)
            | Self::Suspend(_)
            | Self::Handle(_)
            | Self::Abandon
            | Self::Panic(_)
            | Self::VariantSwitch(_)
            | Self::Unreachable => None,
        };

        value.into_iter().chain(self.jump_argument())
    }

    /// Returns the expressions this terminator evaluates, which no
    /// instruction does. Each is defined on one of its outgoing edges only:
    ///
    /// - the expression of a suspension point, on the resume edge;
    /// - the `Handle` expression of a resumed coroutine, on the return edge,
    ///   followed by the `Yielded` expressions of each clause, on the edge into
    ///   that clause.
    pub fn evaluated_expressions(&self) -> impl Iterator<Item = IRExprID> + '_ {
        let (expression, clauses) = match self {
            Self::Suspend(suspend) => (Some(suspend.evaluating_expression), None),
            Self::Handle(handle) => (Some(handle.handle_expression), Some(&handle.clauses)),
            Self::Jump(_)
            | Self::Conditional(_)
            | Self::Return(_)
            | Self::Abandon
            | Self::Panic(_)
            | Self::VariantSwitch(_)
            | Self::Unreachable => (None, None),
        };

        expression.into_iter().chain(
            clauses
                .into_iter()
                .flat_map(FxHashMap::values)
                .flat_map(|clause| clause.received_yielded_values.iter().copied()),
        )
    }

    fn expressions_defined_on_source(
        &self,
        kind: ControlFlowEdgeKind,
    ) -> impl Iterator<Item = IRExprID> + '_ {
        let (expression, yielded) = match kind {
            // The value of the expression the terminator is written for.
            ControlFlowEdgeKind::SuspendResume | ControlFlowEdgeKind::HandleReturn => {
                (self.evaluated_expressions().next(), [].as_slice())
            }

            // What the coroutine suspended with.
            ControlFlowEdgeKind::HandleClause(operation_id) => {
                let Self::Handle(handle) = self else {
                    panic!("only a `Handle` has clause edges");
                };
                let clause =
                    handle.clauses.get(&operation_id).expect("clause edge should have a clause");
                (None, clause.received_yielded_values())
            }

            ControlFlowEdgeKind::Jump
            | ControlFlowEdgeKind::ConditionalTrue
            | ControlFlowEdgeKind::ConditionalFalse
            | ControlFlowEdgeKind::SuspendAbandon
            | ControlFlowEdgeKind::VariantSwitchOtherwise
            | ControlFlowEdgeKind::VariantSwitchCase(_)
            | ControlFlowEdgeKind::HandleAbandon => (None, [].as_slice()),
        };

        expression.into_iter().chain(yielded.iter().copied())
    }
}

impl IRFunction {
    /// Returns the values defined when control flows along `edge`: those the
    /// terminator of its source defines on that edge only, such as the value
    /// a suspension point resumes with, and the parameter of its target.
    pub fn edge_definitions(&self, edge: ControlFlowEdge) -> impl Iterator<Item = IRExprID> + '_ {
        self.block_terminator(edge.source())
            .into_iter()
            .flat_map(move |terminator| terminator.expressions_defined_on_source(edge.kind()))
            .chain(self.block_param(edge.target()))
    }
}
