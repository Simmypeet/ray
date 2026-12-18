use std::ops::Index;

use derive_more::From;
use qbice::{Decode, Encode, StableHash, storage::intern::Interned};
use rayc_arena::{Arena, ID};
use rayc_hash::FxHashSet;
use rayc_lexical::tree::RelativeSpan;
use rayc_type::ty::Ty;

use crate::{
    address::Address,
    ir_expr::IRExprID,
    scope::ScopeID,
    visit::{
        TypeSite, TypeVisitor, TypeVisitorMut, TypeVisitorMutAsync, VisitType, VisitTypeMut,
        VisitTypeMutAsync,
    },
};

mod instruction;
mod terminator;
mod traversal;

pub use instruction::{
    AddressDrop, EnumDrop, ExprDiscard, Instruction, InstructionInsertion, PayloadDrop, Store,
};
pub use terminator::{
    Call, CallTarget, Conditional, ControlFlowEdge, ControlFlowEdgeKind, Handle, HandledEffect,
    HandledFunction, Invocation, Invoke, Jump, OperationHandler, Panic, Perform, RunWith,
    Suspendable, Suspension, Terminator, VariantSwitch,
};
pub use traversal::{BoundaryBlocks, Reachables, Traverser};

/// Identifies a basic block stored in a function's control-flow graph.
pub type BlockID = ID<Block>;

/// Identifies a specific instruction in the control-flow graph of a function,
/// by its block and position in that block.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash)]
pub struct InstructionPoint {
    pub block_id: BlockID,
    pub instruction_idx: usize,
}

impl InstructionPoint {
    #[must_use]
    pub const fn new(block_id: BlockID, instruction_idx: usize) -> Self {
        Self { block_id, instruction_idx }
    }
}

/// Has the same purpose of [`InstructionPoint`], but it's able to identify the
/// terminator of a block as well.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, From)]
pub enum Point {
    Instruction(InstructionPoint),
    Terminator(BlockID),
}

impl Point {
    #[must_use]
    pub const fn new_instruction(block_id: BlockID, instruction_idx: usize) -> Self {
        Self::Instruction(InstructionPoint::new(block_id, instruction_idx))
    }

    #[must_use]
    pub const fn block_id(&self) -> BlockID {
        match self {
            Self::Instruction(point) => point.block_id,
            Self::Terminator(block_id) => *block_id,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, StableHash, Encode, Decode, Default)]
pub struct Block {
    predecessors: FxHashSet<BlockID>,
    params: Vec<IRExprID>,
    instructions: Vec<Instruction>,
    terminator: Option<Terminator>,
}

impl Block {
    #[must_use]
    pub const fn terminator(&self) -> Option<&Terminator> { self.terminator.as_ref() }
}

/// A function's control-flow graph.
///
/// Every block reachable from the entry block is expected to have exactly one
/// terminator whose successors identify blocks in this graph.
#[derive(Debug, Clone, PartialEq, Eq, StableHash, Encode, Decode)]
pub struct Cfg {
    blocks: Arena<Block>,
    entry_block: ID<Block>,
}

impl Index<BlockID> for Cfg {
    type Output = Block;

    fn index(&self, index: BlockID) -> &Self::Output {
        self.blocks.get(index).expect("Block should exist")
    }
}

impl Default for Cfg {
    fn default() -> Self { Self::new() }
}

impl VisitType for Cfg {
    fn visit_types<V: TypeVisitor>(&self, site: TypeSite, visitor: &mut V) {
        for (_, block) in self.blocks.iter() {
            for instruction in &block.instructions {
                instruction.visit_types(site, visitor);
            }
            if let Some(terminator) = &block.terminator {
                terminator.visit_types(site, visitor);
            }
        }
    }
}

impl VisitTypeMut for Cfg {
    fn visit_types_mut<V: TypeVisitorMut>(&mut self, site: TypeSite, visitor: &mut V) {
        for (_, block) in self.blocks.iter_mut() {
            for instruction in &mut block.instructions {
                instruction.visit_types_mut(site, visitor);
            }
            if let Some(terminator) = &mut block.terminator {
                terminator.visit_types_mut(site, visitor);
            }
        }
    }
}

impl VisitTypeMutAsync for Cfg {
    async fn visit_types_mut_async<V: TypeVisitorMutAsync>(
        &mut self,
        site: TypeSite,
        visitor: &mut V,
    ) {
        for (_, block) in self.blocks.iter_mut() {
            for instruction in &mut block.instructions {
                instruction.visit_types_mut_async(site, visitor).await;
            }
            if let Some(terminator) = &mut block.terminator {
                terminator.visit_types_mut_async(site, visitor).await;
            }
        }
    }
}

impl Cfg {
    #[must_use]
    pub fn new() -> Self {
        let mut blocks = Arena::new();
        let entry_block = blocks.insert(Block::default());
        Self { blocks, entry_block }
    }

    pub fn fill_return_on_unterminated_blocks(&mut self) {
        self.blocks
            .iter_mut()
            .filter(|(_, block)| block.terminator.is_none())
            .for_each(|(_, block)| block.terminator = Some(Terminator::Return(None)));
    }

    #[must_use]
    pub const fn entry_block(&self) -> BlockID { self.entry_block }

    #[must_use]
    pub fn create_block(&mut self) -> BlockID { self.blocks.insert(Block::default()) }

    pub(crate) fn push_block_param(&mut self, block_id: BlockID, param: IRExprID) {
        let block = self.blocks.get_mut(block_id).expect("Block should exist");
        assert!(block.predecessors.is_empty(), "Cannot add a parameter to a targeted block");
        block.params.push(param);
    }

    #[must_use]
    pub fn block_params(&self, block_id: BlockID) -> &[IRExprID] {
        &self.blocks.get(block_id).expect("Block should exist").params
    }

    pub fn push_expression(&mut self, block_id: BlockID, expression: IRExprID) {
        self.push_instruction(block_id, Instruction::Expression(expression));
    }

    pub fn push_expr_discard(
        &mut self,
        block_id: BlockID,
        expression: IRExprID,
        drop_instance: Interned<Ty>,
    ) {
        self.push_instruction(
            block_id,
            Instruction::ExprDiscard(ExprDiscard { expression, drop_instance }),
        );
    }

    pub fn push_scope_push_instruction(&mut self, block_id: BlockID, scope_id: ScopeID) {
        self.push_instruction(block_id, Instruction::ScopePush(scope_id));
    }

    pub fn push_scope_pop_instruction(&mut self, block_id: BlockID, scope_id: ScopeID) {
        self.push_instruction(block_id, Instruction::ScopePop(scope_id));
    }

    fn push_instruction(&mut self, block_id: BlockID, instruction: Instruction) {
        let block = self.blocks.get_mut(block_id).expect("Block should exist");
        assert!(block.terminator.is_none(), "Cannot append an instruction to a sealed block");
        block.instructions.push(instruction);
    }

    pub fn push_store(
        &mut self,
        block_id: BlockID,
        address: Address,
        expression: IRExprID,
        span: RelativeSpan,
    ) {
        let block = self.blocks.get_mut(block_id).expect("Block should exist");
        assert!(block.terminator.is_none(), "Cannot append an instruction to a sealed block");
        block.instructions.push(Instruction::Store(Store { address, expression, span }));
    }

    /// Applies every instruction queued in `insertion`.
    ///
    /// # Panics
    ///
    /// Panics if a queued point names a missing block or lies past the end of
    /// it.
    pub fn insert_instructions(&mut self, insertion: InstructionInsertion) {
        for (block_id, queued) in insertion.blocks {
            // Each block's queue is ordered by point, so splicing from the
            // last point down leaves every earlier point in the original
            // layout.
            for (point, instructions) in queued.into_iter().rev() {
                let index = self.point_index(point);
                assert!(
                    point == Point::Terminator(block_id)
                        || index < self.instructions(block_id).len(),
                    "insertion point is past the end of its block"
                );
                self.blocks[block_id].instructions.splice(index..index, instructions);
            }
        }
    }

    pub fn set_terminator(&mut self, block_id: BlockID, terminator: Terminator) {
        for edge in terminator.outgoing_edges(block_id) {
            let target = &self.blocks[edge.target()];
            if edge.kind().gives_results() {
                assert!(
                    target.predecessors.is_empty(),
                    "A block given results has one predecessor"
                );
                assert!(!target.params.is_empty(), "A block given results has parameters");
            } else {
                assert_eq!(
                    target.params.len(),
                    usize::from(terminator.jump_argument().is_some()),
                    "A jump must pass an argument exactly when its target has a parameter"
                );
            }
        }

        // set the predecessors of the successor blocks to include this block
        for target in terminator.jump_targets() {
            self.blocks[target].predecessors.insert(block_id);
        }

        let block = self.blocks.get_mut(block_id).expect("Block should exist");
        assert!(block.terminator.is_none(), "Cannot set a terminator on a sealed block");
        block.terminator = Some(terminator);
    }

    /// Splits every critical edge in the graph and returns the number of
    /// intermediate blocks that were inserted.
    ///
    /// An edge is critical when its source has multiple outgoing edges and its
    /// target has multiple incoming edges. Each such edge is replaced by an
    /// edge to a new empty block that unconditionally jumps to the original
    /// target.
    #[cfg(test)]
    pub(crate) fn split_critical_edges(&mut self) -> usize {
        let mut critical_edges = Vec::new();

        // Take a snapshot before mutating the graph so every original critical
        // edge is split exactly once.
        for block_id in self.blocks.iter().map(|(block_id, _)| block_id) {
            if self.outgoing_edges(block_id).count() < 2 {
                continue;
            }

            for edge in self.outgoing_edges(block_id) {
                let incoming_edge_count = self.incoming_edges(edge.target()).count();

                if incoming_edge_count >= 2 {
                    critical_edges.push(edge);
                }
            }
        }

        // Redirect each critical edge through a fresh block. Edge counts, not
        // predecessor-block counts, are used above because both arms of a
        // conditional may target the same block.
        for edge in critical_edges.iter().copied() {
            let _ = self.split_edge(edge);
        }

        critical_edges.len()
    }

    #[must_use]
    pub fn instructions_with_points(
        &self,
        block_id: BlockID,
    ) -> impl ExactSizeIterator<Item = (InstructionPoint, &Instruction)> {
        self.blocks.get(block_id).expect("Block should exist").instructions.iter().enumerate().map(
            move |(instruction_idx, instruction)| {
                (InstructionPoint::new(block_id, instruction_idx), instruction)
            },
        )
    }

    #[must_use]
    pub fn instructions_with_points_rev(
        &self,
        block_id: BlockID,
    ) -> impl ExactSizeIterator<Item = (InstructionPoint, &Instruction)> {
        self.blocks
            .get(block_id)
            .expect("Block should exist")
            .instructions
            .iter()
            .enumerate()
            .rev()
            .map(move |(instruction_idx, instruction)| {
                (InstructionPoint::new(block_id, instruction_idx), instruction)
            })
    }

    /// Iterates over the points of `block_id` in order, its terminator last.
    #[must_use]
    pub fn points(&self, block_id: BlockID) -> impl DoubleEndedIterator<Item = Point> {
        (0..self.instructions(block_id).len())
            .map(move |instruction_idx| Point::new_instruction(block_id, instruction_idx))
            .chain(std::iter::once(Point::Terminator(block_id)))
    }

    /// Returns the first point of `block_id`, its terminator when it has no
    /// instructions.
    #[must_use]
    pub fn first_point(&self, block_id: BlockID) -> Point {
        if self.instructions(block_id).is_empty() {
            Point::Terminator(block_id)
        } else {
            Point::new_instruction(block_id, 0)
        }
    }

    /// Returns the point right after `point` within its block, or `None` from
    /// its terminator.
    #[must_use]
    fn next_point_in_block(&self, point: Point) -> Option<Point> {
        match point {
            Point::Instruction(InstructionPoint { block_id, instruction_idx }) => {
                Some(if instruction_idx + 1 < self.instructions(block_id).len() {
                    Point::new_instruction(block_id, instruction_idx + 1)
                } else {
                    Point::Terminator(block_id)
                })
            }
            Point::Terminator(_) => None,
        }
    }

    #[must_use]
    fn previous_point_in_block(&self, point: Point) -> Option<Point> {
        match point {
            Point::Instruction(InstructionPoint { block_id, instruction_idx }) => instruction_idx
                .checked_sub(1)
                .map(|instruction_idx| Point::new_instruction(block_id, instruction_idx)),
            Point::Terminator(block_id) => self
                .instructions(block_id)
                .len()
                .checked_sub(1)
                .map(|instruction_idx| Point::new_instruction(block_id, instruction_idx)),
        }
    }

    /// Iterates over the points control reaches right after `point`.
    pub fn successor_points(&self, point: Point) -> impl Iterator<Item = Point> + '_ {
        let jumps = match point {
            Point::Instruction(_) => None,
            Point::Terminator(block_id) => self.terminator(block_id),
        };

        self.next_point_in_block(point).into_iter().chain(
            jumps
                .into_iter()
                .flat_map(Terminator::jump_targets)
                .map(|target| self.first_point(target)),
        )
    }

    /// Iterates over the points control comes from right before `point`.
    pub fn predecessor_points(&self, point: Point) -> impl Iterator<Item = Point> + '_ {
        let previous = self.previous_point_in_block(point);
        let jumps = previous
            .is_none()
            .then(|| &self[point.block_id()].predecessors)
            .into_iter()
            .flatten()
            .map(|&predecessor| Point::Terminator(predecessor));

        previous.into_iter().chain(jumps)
    }

    /// Returns the position of `point` within its block, where the terminator
    /// comes after the last instruction.
    #[must_use]
    pub fn point_index(&self, point: Point) -> usize {
        match point {
            Point::Instruction(instruction_point) => instruction_point.instruction_idx,
            Point::Terminator(block_id) => self.instructions(block_id).len(),
        }
    }

    #[must_use]
    pub fn instructions(&self, block_id: BlockID) -> &[Instruction] {
        &self.blocks.get(block_id).expect("Block should exist").instructions
    }

    #[must_use]
    pub fn terminator(&self, block_id: BlockID) -> Option<&Terminator> {
        self.blocks.get(block_id).expect("Block should exist").terminator.as_ref()
    }

    /// Iterates over the terminators of every block, reachable or not.
    pub fn terminators(&self) -> impl Iterator<Item = &Terminator> {
        self.blocks.iter().filter_map(|(_, block)| block.terminator.as_ref())
    }

    /// Iterates over blocks that do not have a terminator.
    pub fn unterminated_blocks(&self) -> impl Iterator<Item = BlockID> + '_ {
        self.blocks
            .iter()
            .filter_map(|(block_id, block)| block.terminator.is_none().then_some(block_id))
    }
}

#[cfg(test)]
mod tests;
