use std::collections::VecDeque;

use rayc_arena::ID;
use rayc_hash::FxHashSet;

use super::{Block, BlockID, Cfg, Instruction, Terminator};
use crate::{dataflow::Direction, ir_expr::IRExprID};

/// An iterator for traversing through the control flow graph.
///
/// Every block is guaranteed to be visited exactly once and reachable from
/// the entry block.
///
/// The iterator is called in a depth-first and pre-order manner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Traverser<'a> {
    cfg: &'a Cfg,
    visited: FxHashSet<BlockID>,
    stack: Vec<BlockID>,
}

impl<'a> Iterator for Traverser<'a> {
    type Item = (ID<Block>, &'a Block);

    fn next(&mut self) -> Option<Self::Item> {
        let block_id = loop {
            let block_id = self.stack.pop()?;
            if self.visited.insert(block_id) {
                break block_id;
            }
        };

        let block = &self.cfg[block_id];

        self.stack.extend(block.terminator().iter().flat_map(|x| x.jump_targets()));

        Some((block_id, block))
    }
}

/// The blocks and expressions reachable from a control-flow graph's entry
/// block, in breadth-first visit order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reachables {
    reachable_blocks: Vec<BlockID>,
    reachable_expressions: Vec<IRExprID>,
}

impl Reachables {
    #[must_use]
    pub fn blocks(&self) -> impl ExactSizeIterator<Item = BlockID> + '_ {
        self.reachable_blocks.iter().copied()
    }

    #[must_use]
    pub fn expressions(&self) -> impl ExactSizeIterator<Item = IRExprID> + '_ {
        self.reachable_expressions.iter().copied()
    }
}

/// Iterates over the boundary blocks for a given dataflow direction.
#[derive(Debug, Clone)]
pub struct BoundaryBlocks<'a> {
    graph: &'a Cfg,
    direction: Direction,
    traverser: Traverser<'a>,
    emitted_entry: bool,
}

impl Iterator for BoundaryBlocks<'_> {
    type Item = ID<Block>;

    fn next(&mut self) -> Option<Self::Item> {
        match self.direction {
            Direction::Forward => {
                if self.emitted_entry {
                    None
                } else {
                    self.emitted_entry = true;
                    Some(self.graph.entry_block)
                }
            }

            Direction::Backward => self.traverser.find_map(|(block_id, _)| {
                self.graph.outgoing_edges(block_id).next().is_none().then_some(block_id)
            }),
        }
    }
}

impl Cfg {
    /// Iterates over reachable blocks.
    #[must_use]
    pub fn traverse(&self) -> Traverser<'_> {
        Traverser { cfg: self, visited: FxHashSet::default(), stack: vec![self.entry_block] }
    }

    /// Returns the blocks reachable from the entry block in reverse postorder:
    /// every block precedes its successors, except along back edges.
    ///
    /// The depth-first search visits the successors of a block in the order of
    /// its terminator's jump targets.
    #[must_use]
    pub fn reverse_postorder(&self) -> Vec<BlockID> {
        let mut visited = FxHashSet::default();
        let mut postorder = Vec::new();

        // Each frame holds a block and its successors not yet visited, stored
        // reversed so the next one is popped from the end.
        visited.insert(self.entry_block);
        let mut stack = vec![(self.entry_block, self.successors_reversed(self.entry_block))];
        while let Some((block_id, successors)) = stack.last_mut() {
            if let Some(successor) = successors.pop() {
                if visited.insert(successor) {
                    let successors = self.successors_reversed(successor);
                    stack.push((successor, successors));
                }
            } else {
                postorder.push(*block_id);
                stack.pop();
            }
        }

        postorder.reverse();
        postorder
    }

    fn successors_reversed(&self, block_id: BlockID) -> Vec<BlockID> {
        let mut successors = self
            .terminator(block_id)
            .into_iter()
            .flat_map(Terminator::jump_targets)
            .collect::<Vec<_>>();
        successors.reverse();
        successors
    }

    /// Calculates the blocks and expression instructions reachable from the
    /// entry block.
    #[must_use]
    pub fn reachables(&self) -> Reachables { self.reachables_through(Terminator::jump_targets) }

    /// Calculates the blocks and expression instructions reachable from the
    /// entry block in direct form, where the function is never suspended, so
    /// no abandon edge is taken.
    #[must_use]
    pub fn direct_reachables(&self) -> Reachables {
        self.reachables_through(Terminator::direct_jump_targets)
    }

    fn reachables_through<'a, I: Iterator<Item = BlockID> + 'a>(
        &'a self,
        successors: impl Fn(&'a Terminator) -> I,
    ) -> Reachables {
        let mut pending = VecDeque::from([self.entry_block]);
        let mut visited_blocks = FxHashSet::default();
        let mut visited_expressions = FxHashSet::default();
        let mut reachable_blocks = Vec::new();
        let mut reachable_expressions = Vec::new();
        while let Some(block_id) = pending.pop_front() {
            if !visited_blocks.insert(block_id) {
                continue;
            }
            reachable_blocks.push(block_id);

            let block = self.blocks.get(block_id).expect("Reachable block should exist");
            if let Some(param) = block.param
                && visited_expressions.insert(param)
            {
                reachable_expressions.push(param);
            }
            for instruction in &block.instructions {
                match instruction {
                    Instruction::ScopePush(_)
                    | Instruction::ScopePop(_)
                    | Instruction::AddressDrop(_)
                    | Instruction::EnumDrop(_)
                    | Instruction::Store(_) => {}
                    Instruction::ExprDiscard(discard) => {
                        if visited_expressions.insert(discard.expression) {
                            reachable_expressions.push(discard.expression);
                        }
                    }
                    Instruction::Expression(expression_id) => {
                        if visited_expressions.insert(*expression_id) {
                            reachable_expressions.push(*expression_id);
                        }
                    }
                }
            }
            let terminator =
                block.terminator.as_ref().expect("Reachable block should have a terminator");

            // A terminator evaluates its expressions after the instructions
            // of its block.
            for expression_id in terminator.evaluated_expressions() {
                if visited_expressions.insert(expression_id) {
                    reachable_expressions.push(expression_id);
                }
            }

            pending.extend(successors(terminator));
        }

        Reachables { reachable_blocks, reachable_expressions }
    }

    /// Returns the boundary blocks for the given dataflow direction.
    #[must_use]
    pub fn boundary_block_ids(&self, direction: Direction) -> BoundaryBlocks<'_> {
        BoundaryBlocks { graph: self, direction, traverser: self.traverse(), emitted_entry: false }
    }
}
