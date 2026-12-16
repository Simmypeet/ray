use std::collections::hash_set;

use bon::Builder;
use qbice::{Decode, Encode, StableHash, storage::intern::Interned};
use rayc_arena::ID;
use rayc_hash::FxHashMap;
use rayc_symbol::GlobalSymbolID;

use super::BlockID;
use crate::{
    cfg::{Block, Cfg},
    ir_expr::IRExprID,
};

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
///
/// The expression is still an expression and still defines its value. The
/// terminator only says where it is evaluated: at the point of the
/// terminator, with the value defined on the resume edge only.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
pub struct Suspend {
    expression: IRExprID,
    resume: BlockID,
    abandon: BlockID,
}

impl Suspend {
    #[must_use]
    pub const fn new(expression: IRExprID, resume: BlockID, abandon: BlockID) -> Self {
        Self { expression, resume, abandon }
    }

    /// Returns the `Call`, `Perform` or `RunWith` expression evaluated here.
    #[must_use]
    pub const fn expression(&self) -> IRExprID { self.expression }

    /// Returns the block that continues with the value of the expression.
    #[must_use]
    pub const fn resume_block(&self) -> BlockID { self.resume }

    /// Returns the block taken when the function is dropped while it is
    /// suspended here.
    #[must_use]
    pub const fn abandon_block(&self) -> BlockID { self.abandon }
}

/// One operation clause of a [`Handle`]: the block that runs when the
/// coroutine performs the operation, and the values the coroutine suspended
/// with. The [`Handle`] keys it by the operation.
#[derive(Debug, Clone, PartialEq, Eq, StableHash, Encode, Decode)]
pub struct HandleClause {
    yielded: Vec<IRExprID>,
    block: BlockID,
}

impl HandleClause {
    #[must_use]
    pub const fn new(yielded: Vec<IRExprID>, block: BlockID) -> Self { Self { yielded, block } }

    /// Returns the `Yielded` expressions the clause receives: the arguments
    /// of the operation, followed by the continuation of the rest of the
    /// coroutine.
    ///
    /// The terminator defines them, on the edge into the clause only. No
    /// instruction evaluates them.
    #[must_use]
    pub fn yielded(&self) -> &[IRExprID] { &self.yielded }

    /// Returns the block of the clause.
    #[must_use]
    pub const fn block(&self) -> BlockID { self.block }
}

/// Ends a block by resuming a coroutine, and continues in exactly one of its
/// successors: the return block when the coroutine completes, or the block of
/// the clause for the operation it performs.
///
/// The clauses are branches of the function, like the arms of a conditional.
/// None is a nested function, and there are no captures.
///
/// An operation without a clause is forwarded, and the coroutine is resumed
/// with its result. That polling loop is not written out: one `Handle` stands
/// for all of it.
#[derive(Debug, Clone, PartialEq, Eq, StableHash, Encode, Decode)]
pub struct Handle {
    expression: IRExprID,
    return_block: BlockID,
    clauses: FxHashMap<GlobalSymbolID, HandleClause>,
    abandon: Option<BlockID>,
}

impl Handle {
    #[must_use]
    pub const fn new(
        expression: IRExprID,
        return_block: BlockID,
        clauses: FxHashMap<GlobalSymbolID, HandleClause>,
        abandon: Option<BlockID>,
    ) -> Self {
        Self { expression, return_block, clauses, abandon }
    }

    /// Returns the `Handle` expression evaluated here, which holds the
    /// continuation and the value it is resumed with.
    #[must_use]
    pub const fn expression(&self) -> IRExprID { self.expression }

    /// Returns the block taken when the coroutine completes. The value it
    /// returned is the value of the expression, defined on this edge only.
    #[must_use]
    pub const fn return_block(&self) -> BlockID { self.return_block }

    /// Iterates over the operation clauses with the operation each runs for,
    /// in no particular order.
    #[must_use]
    pub fn clauses(&self) -> impl ExactSizeIterator<Item = (GlobalSymbolID, &HandleClause)> {
        self.clauses.iter().map(|(operation_id, clause)| (*operation_id, clause))
    }

    /// Returns the block of the clause for `operation_id`, which the
    /// [`ControlFlowEdgeKind::HandleClause`] edge of that operation targets.
    pub(super) fn clause_block_mut(&mut self, operation_id: GlobalSymbolID) -> &mut BlockID {
        &mut self.clauses.get_mut(&operation_id).expect("Clause edge should have a clause").block
    }

    /// Returns the block taken when the function is dropped while it waits
    /// for a forwarded operation, if there is one.
    #[must_use]
    pub const fn abandon_block(&self) -> Option<BlockID> { self.abandon }
}

/// Describes the kind of control-flow edge between two blocks in a control-flow
/// graph.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
pub enum ControlFlowEdgeKind {
    /// A control-flow edge that is always taken.
    Jump,
    /// A control-flow edge that is taken when a condition evaluates to true.
    ConditionalTrue,
    /// A control-flow edge that is taken when a condition evaluates to false.
    ConditionalFalse,
    /// A control-flow edge that is taken when a suspension point continues
    /// with its value.
    SuspendResume,
    /// A control-flow edge that is taken when the function is dropped while
    /// it is suspended.
    SuspendAbandon,
    /// A control-flow edge that is taken when a resumed coroutine completes.
    HandleReturn,
    /// A control-flow edge that is taken when a resumed coroutine performs
    /// this operation, which has a clause.
    HandleClause(GlobalSymbolID),
    /// A control-flow edge that is taken when the function is dropped while
    /// a resumed coroutine waits for an operation it forwarded.
    HandleAbandon,
}

/// Describes a control-flow edge between two blocks in a control-flow graph.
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
    pub const fn kind(&self) -> ControlFlowEdgeKind { self.kind }

    #[must_use]
    pub const fn source(&self) -> BlockID { self.source }

    #[must_use]
    pub const fn target(&self) -> BlockID { self.target }
}

/// Aborts the program with an optional message, without dropping anything.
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

/// The single operation that transfers control out of a sealed block.
///
/// `Return(None)` is the canonical form of a bare or implicit unit return.
#[derive(Debug, Clone, PartialEq, Eq, StableHash, Encode, Decode)]
pub enum Terminator {
    Jump(BlockID),
    Conditional(Conditional),
    Return(Option<IRExprID>),
    /// Evaluates an expression at a suspension point. See [`Suspend`].
    Suspend(Suspend),
    /// Resumes a coroutine and branches on how it stops. See [`Handle`].
    Handle(Handle),
    /// Leaves the function without a value, at the end of the abandon block
    /// of a suspension point.
    ///
    /// It is taken when the function is dropped while it is suspended. The
    /// abandon block pops the enclosing scopes first, as a `return` at the
    /// same point would.
    Abandon,
    /// Aborts the program. See [`Panic`].
    Panic(Panic),
    /// Ends a block that control never reaches the end of, such as one after a
    /// call that returns `!`.
    Unreachable,
}

/// Iterates over the outgoing edges of a block. Only the edges of a
/// [`Terminator::Handle`], which has any number of clauses, are allocated on
/// the heap.
#[derive(Debug, Clone)]
pub struct OutgoingEdges {
    cursor: OutgoingEdgeCursor,
}

#[derive(Debug, Clone)]
enum OutgoingEdgeCursor {
    Empty,
    Unconditional(Option<ControlFlowEdge>),
    Conditional {
        true_edge: Option<ControlFlowEdge>,
        false_edge: Option<ControlFlowEdge>,
    },
    Suspend {
        resume_edge: Option<ControlFlowEdge>,
        abandon_edge: Option<ControlFlowEdge>,
    },
    Handle {
        return_edge: Option<ControlFlowEdge>,
        clause_edges: std::vec::IntoIter<ControlFlowEdge>,
        abandon_edge: Option<ControlFlowEdge>,
    },
}

impl Iterator for OutgoingEdges {
    type Item = ControlFlowEdge;

    fn next(&mut self) -> Option<Self::Item> {
        match &mut self.cursor {
            OutgoingEdgeCursor::Empty => None,

            OutgoingEdgeCursor::Unconditional(edge) => edge.take(),

            OutgoingEdgeCursor::Conditional { true_edge, false_edge } => {
                true_edge.take().or_else(|| false_edge.take())
            }

            OutgoingEdgeCursor::Suspend { resume_edge, abandon_edge } => {
                resume_edge.take().or_else(|| abandon_edge.take())
            }

            OutgoingEdgeCursor::Handle { return_edge, clause_edges, abandon_edge } => {
                return_edge.take().or_else(|| clause_edges.next()).or_else(|| abandon_edge.take())
            }
        }
    }
}

/// Iterates over the incoming edges of a block without heap allocation.
#[derive(Debug, Clone)]
pub struct IncomingEdges<'a> {
    graph: &'a Cfg,
    target: ID<Block>,
    predecessors: hash_set::Iter<'a, BlockID>,
    current_outgoing: Option<OutgoingEdges>,
}

impl Iterator for IncomingEdges<'_> {
    type Item = ControlFlowEdge;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            if let Some(edge) = self.current_outgoing.as_mut().and_then(Iterator::next) {
                if edge.target == self.target {
                    return Some(edge);
                }

                continue;
            }

            let predecessor = *self.predecessors.next()?;
            self.current_outgoing = self.graph.outgoing_edges(predecessor);
        }
    }
}

impl Cfg {
    /// Returns the outgoing edges from the given block.
    #[must_use]
    pub fn outgoing_edges(&self, block_id: ID<Block>) -> Option<OutgoingEdges> {
        let block = self.blocks.get(block_id)?;

        let cursor = match block.terminator() {
            None
            | Some(
                Terminator::Return(_)
                | Terminator::Abandon
                | Terminator::Panic(_)
                | Terminator::Unreachable,
            ) => OutgoingEdgeCursor::Empty,

            Some(Terminator::Jump(unconditional)) => {
                OutgoingEdgeCursor::Unconditional(Some(ControlFlowEdge {
                    source: block_id,
                    target: *unconditional,
                    kind: ControlFlowEdgeKind::Jump,
                }))
            }

            Some(Terminator::Conditional(conditional)) => OutgoingEdgeCursor::Conditional {
                true_edge: Some(ControlFlowEdge {
                    source: block_id,
                    target: conditional.true_block,
                    kind: ControlFlowEdgeKind::ConditionalTrue,
                }),
                false_edge: Some(ControlFlowEdge {
                    source: block_id,
                    target: conditional.false_block,
                    kind: ControlFlowEdgeKind::ConditionalFalse,
                }),
            },

            Some(Terminator::Suspend(suspend)) => OutgoingEdgeCursor::Suspend {
                resume_edge: Some(ControlFlowEdge {
                    source: block_id,
                    target: suspend.resume,
                    kind: ControlFlowEdgeKind::SuspendResume,
                }),
                abandon_edge: Some(ControlFlowEdge {
                    source: block_id,
                    target: suspend.abandon,
                    kind: ControlFlowEdgeKind::SuspendAbandon,
                }),
            },

            Some(Terminator::Handle(handle)) => OutgoingEdgeCursor::Handle {
                return_edge: Some(ControlFlowEdge {
                    source: block_id,
                    target: handle.return_block,
                    kind: ControlFlowEdgeKind::HandleReturn,
                }),
                clause_edges: handle
                    .clauses()
                    .map(|(operation_id, clause)| ControlFlowEdge {
                        source: block_id,
                        target: clause.block,
                        kind: ControlFlowEdgeKind::HandleClause(operation_id),
                    })
                    .collect::<Vec<_>>()
                    .into_iter(),
                abandon_edge: handle.abandon.map(|abandon| ControlFlowEdge {
                    source: block_id,
                    target: abandon,
                    kind: ControlFlowEdgeKind::HandleAbandon,
                }),
            },
        };

        Some(OutgoingEdges { cursor })
    }

    /// Returns the incoming edges to the given block.
    #[must_use]
    pub fn incoming_edges(&self, block_id: ID<Block>) -> Option<IncomingEdges<'_>> {
        let block = self.blocks.get(block_id)?;

        Some(IncomingEdges {
            graph: self,
            target: block_id,
            predecessors: block.predecessors.iter(),
            current_outgoing: None,
        })
    }
}

impl Terminator {
    /// Determines whether this terminator is a suspension point. And if it is,
    /// returns the expression it evaluates
    #[must_use]
    pub const fn suspending_expr(&self) -> Option<IRExprID> {
        match self {
            Self::Suspend(suspend) => Some(suspend.expression),
            Self::Handle(handle) if handle.abandon.is_some() => Some(handle.expression),

            Self::Handle(_)
            | Self::Abandon
            | Self::Panic(_)
            | Self::Unreachable
            | Self::Jump(_)
            | Self::Conditional(_)
            | Self::Return(_) => None,
        }
    }

    pub fn jump_targets(&self) -> impl Iterator<Item = BlockID> + '_ {
        self.direct_jump_targets().chain(self.abandon_block())
    }

    /// Iterates over the successors control can reach in direct form, where
    /// a function is never suspended: every jump target but the abandon
    /// block.
    pub fn direct_jump_targets(&self) -> impl Iterator<Item = BlockID> + '_ {
        // Only a `Handle` has more than two successors: its clauses, after
        // the return block.
        let (first, clauses, last) = match self {
            Self::Jump(block_id) => (Some(*block_id), None, None),
            Self::Conditional(conditional) => {
                (Some(conditional.true_block), None, Some(conditional.false_block))
            }
            Self::Return(_) | Self::Abandon | Self::Panic(_) | Self::Unreachable => {
                (None, None, None)
            }
            Self::Suspend(suspend) => (Some(suspend.resume), None, None),
            Self::Handle(handle) => (Some(handle.return_block), Some(&handle.clauses), None),
        };

        first
            .into_iter()
            .chain(
                clauses.into_iter().flat_map(|clauses| clauses.values().map(|clause| clause.block)),
            )
            .chain(last)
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
            | Self::Unreachable => None,
        }
    }

    /// Returns the value this terminator consumes, if any: the condition of
    /// a branch, or the returned value.
    ///
    /// The operands of an [evaluated expression](Self::evaluated_expressions)
    /// are consumed by that expression, not by the terminator.
    #[must_use]
    pub const fn used_value(&self) -> Option<IRExprID> {
        match self {
            Self::Conditional(conditional) => Some(conditional.condition()),
            Self::Return(value) => *value,
            Self::Jump(_)
            | Self::Suspend(_)
            | Self::Handle(_)
            | Self::Abandon
            | Self::Panic(_)
            | Self::Unreachable => None,
        }
    }

    /// Returns the expressions this terminator evaluates, which no
    /// instruction does. Each is defined on one of its outgoing edges only:
    ///
    /// - the expression of a suspension point, on the resume edge;
    /// - the `Handle` expression of a resumed coroutine, on the return edge,
    ///   followed by the `Yielded` expressions of each clause, on the edge into
    ///   that clause.
    ///
    /// The expression that the terminator is written for comes first.
    pub fn evaluated_expressions(&self) -> impl Iterator<Item = IRExprID> + '_ {
        let (expression, clauses) = match self {
            Self::Suspend(suspend) => (Some(suspend.expression), None),
            Self::Handle(handle) => (Some(handle.expression), Some(&handle.clauses)),
            Self::Jump(_)
            | Self::Conditional(_)
            | Self::Return(_)
            | Self::Abandon
            | Self::Panic(_)
            | Self::Unreachable => (None, None),
        };

        expression.into_iter().chain(
            clauses
                .into_iter()
                .flat_map(FxHashMap::values)
                .flat_map(|clause| clause.yielded.iter().copied()),
        )
    }

    /// Returns the [evaluated expressions](Self::evaluated_expressions) this
    /// terminator defines on its outgoing edge of `kind`.
    ///
    /// # Panics
    ///
    /// Panics if `kind` is a clause edge and this is not a `Handle` with a
    /// clause for that operation.
    pub fn expressions_defined_on(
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
                (None, clause.yielded())
            }

            ControlFlowEdgeKind::Jump
            | ControlFlowEdgeKind::ConditionalTrue
            | ControlFlowEdgeKind::ConditionalFalse
            | ControlFlowEdgeKind::SuspendAbandon
            | ControlFlowEdgeKind::HandleAbandon => (None, [].as_slice()),
        };

        expression.into_iter().chain(yielded.iter().copied())
    }
}
