use std::convert::Infallible;

use super::{LiveEffects, LiveMode, LiveRanges, LiveSet, UseProbe, block_live_ranges};
use crate::{
    address::{Address, Local},
    cfg::{BlockID, ControlFlowEdge, Instruction, Point, Terminator},
    dataflow::{DataflowProblem, DataflowSolution, Direction},
    ir_expr::IRExprKind,
    ir_function::IRFunction,
};

/// The locals live at one point of a function.
pub type LiveLocals = LiveSet<Local>;

/// The backward dataflow problem computing [`LiveLocals`].
#[derive(Debug)]
struct LocalLivenessProblem<'a> {
    function: &'a IRFunction,
}

impl LocalLivenessProblem<'_> {
    /// Moves `state` from just after `instruction` to just before it.
    fn transfer(&self, instruction: &Instruction, state: &mut impl LiveEffects<Local>) {
        match instruction {
            Instruction::Expression(expression_id) => {
                match self.function.get_expression(*expression_id).kind() {
                    IRExprKind::Load(load) => use_address(load.address(), state),
                    IRExprKind::RefOf(ref_of) => use_address(ref_of.address(), state),

                    // Every other operand is an already evaluated expression,
                    // not a place.
                    IRExprKind::Error
                    | IRExprKind::Unreachable
                    | IRExprKind::Hole(_)
                    | IRExprKind::Literal(_)
                    | IRExprKind::Binary(_)
                    | IRExprKind::Call(_)
                    | IRExprKind::Phi(_)
                    | IRExprKind::Perform(_)
                    | IRExprKind::Tuple(_)
                    | IRExprKind::RefToPointer(_)
                    | IRExprKind::Closure(_)
                    | IRExprKind::Coroutine(_)
                    | IRExprKind::Handle(_)
                    | IRExprKind::Yielded(_)
                    | IRExprKind::RunWith(_)
                    | IRExprKind::StructInitialization(_)
                    | IRExprKind::Variant(_) => {}
                }
            }

            // Overwriting a whole local ends its previous value. A store
            // through a dereference reads the pointer instead, and a store to
            // a part of a local leaves the rest of it live.
            Instruction::Store(store) => {
                let address = store.address();
                let Some(local) = address.local() else {
                    return;
                };

                if address.is_behind_deref() {
                    state.mark_used(local);
                } else if address.projections().is_empty() {
                    state.mark_defined(local);
                }
            }

            // A local does not hold a value outside its scope.
            Instruction::ScopePush(scope_id) | Instruction::ScopePop(scope_id) => {
                for variable_id in self.function.declared_variables(*scope_id) {
                    state.mark_defined(Local::Variable(variable_id));
                }
            }

            // A drop only passes the value to its `Drop.drop` call.
            Instruction::AddressDrop(drop) => {
                if drop.drop_instance().is_no_op_drop_instance() {
                    return;
                }
                if let Some(local) = drop.address().local() {
                    state.mark_dropped(local);
                }
            }

            Instruction::ExprDiscard(_) => {}
        }
    }
}

/// Records a read of the place `address`, which uses its local, or the
/// pointer it dereferences.
fn use_address(address: &Address, state: &mut impl LiveEffects<Local>) {
    if let Some(local) = address.local() {
        state.mark_used(local);
    }
}

impl DataflowProblem for LocalLivenessProblem<'_> {
    type JoinLattice = LiveLocals;
    type Error = Infallible;

    const DIRECTION: Direction = Direction::Backward;
    const EDGE_SENSITIVE: bool = false;

    async fn bottom(&mut self, _block_id: BlockID) -> Result<LiveLocals, Infallible> {
        Ok(LiveLocals::default())
    }

    async fn boundary_facts(&mut self, _block_id: BlockID) -> Result<LiveLocals, Infallible> {
        Ok(LiveLocals::default())
    }

    async fn transfer_instruction(
        &mut self,
        _point: Point,
        instruction: &Instruction,
        state: &mut LiveLocals,
    ) -> Result<(), Infallible> {
        self.transfer(instruction, state);
        Ok(())
    }

    // Terminators only read evaluated expressions, and so does the
    // expression a suspension point evaluates.
    async fn transfer_terminator(
        &mut self,
        _block_id: BlockID,
        terminator: &Terminator,
        state: &mut LiveLocals,
    ) -> Result<(), Infallible> {
        if let Some(address) = terminator.read_address() {
            use_address(address, state);
        }

        Ok(())
    }

    async fn transfer_edge(
        &mut self,
        _edge: &ControlFlowEdge,
        _state: &mut LiveLocals,
    ) -> Result<(), Infallible> {
        Ok(())
    }
}

/// The solved liveness of the locals of one function.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalLiveness {
    solution: DataflowSolution<LiveLocals>,
}

impl LocalLiveness {
    #[must_use]
    pub fn use_at(function: &IRFunction, point: Point, local: Local) -> Option<LiveMode> {
        let Point::Instruction(point) = point else {
            return None;
        };

        let instruction = &function.block_instructions(point.block_id)[point.instruction_idx];

        let mut probe = UseProbe::new(local);
        LocalLivenessProblem { function }.transfer(instruction, &mut probe);
        probe.mode
    }

    pub async fn compute(function: &IRFunction) -> Self {
        let mut problem = LocalLivenessProblem { function };
        let Ok(solution) = function.solve_dataflow(&mut problem).await;
        Self { solution }
    }

    #[must_use]
    pub fn live_before(&self, function: &IRFunction, point: Point) -> Option<LiveLocals> {
        let mut state = self.solution.block_exit(point.block_id())?.clone();
        let problem = LocalLivenessProblem { function };

        let instructions = function.block_instructions(point.block_id());
        let instruction_idx = match point {
            Point::Instruction(instruction_point) => instruction_point.instruction_idx,
            Point::Terminator(_) => instructions.len(),
        };

        for instruction in instructions[instruction_idx..].iter().rev() {
            problem.transfer(instruction, &mut state);
        }
        Some(state)
    }

    pub fn for_each_point_rev(
        &self,
        function: &IRFunction,
        block_id: BlockID,
        mut f: impl FnMut(Point, &LiveLocals),
    ) {
        let Some(exit) = self.solution.block_exit(block_id) else {
            return;
        };
        let problem = LocalLivenessProblem { function };
        let mut state = exit.clone();

        // A terminator reads no local, so the exit facts hold at its point.
        f(Point::Terminator(block_id), &state);

        // Each instruction moves the state to just before itself.
        for (point, instruction) in function.block_instructions_with_points_rev(block_id) {
            problem.transfer(instruction, &mut state);
            f(point.into(), &state);
        }
    }

    #[must_use]
    pub fn live_ranges(&self, function: &IRFunction) -> LiveRanges<Local> {
        let problem = LocalLivenessProblem { function };

        LiveRanges::from_blocks(self.solution.reachable_blocks().map(|block_id| {
            let exit = self.solution.block_exit(block_id).expect("reachable blocks are solved");
            let instructions = function.block_instructions(block_id);

            // Terminators only read evaluated expressions.
            let ranges = block_live_ranges(
                exit,
                instructions,
                |_| {},
                |instruction, recorder| {
                    problem.transfer(instruction, recorder);
                },
            );
            (block_id, ranges)
        }))
    }

    #[must_use]
    pub fn block_exit(&self, block_id: BlockID) -> Option<&LiveLocals> {
        self.solution.block_exit(block_id)
    }

    #[must_use]
    pub fn block_entry(&self, block_id: BlockID) -> Option<&LiveLocals> {
        self.solution.block_entry(block_id)
    }
}

#[cfg(test)]
mod tests;
