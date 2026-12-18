use std::convert::Infallible;

use rayc_ir::{
    cfg::{BlockID, ControlFlowEdge, Instruction, Point, Terminator},
    dataflow::{DataflowProblem, Direction, JoinLattice},
    ir_function::IRFunction,
    scope::ScopeID,
};

use super::Site;

#[derive(Debug, Clone, PartialEq, Eq)]
enum ScopeStack {
    Unreachable,
    Active(Vec<ScopeID>),
}

impl ScopeStack {
    const fn active() -> Self { Self::Active(Vec::new()) }
}

impl<'a> JoinLattice<ScopeStackProblem<'a>, Infallible> for ScopeStack {
    async fn join(
        &mut self,
        other: &Self,
        problem: &ScopeStackProblem<'a>,
    ) -> Result<bool, Infallible> {
        match (&*self, other) {
            (Self::Unreachable | Self::Active(_), Self::Unreachable) => Ok(false),

            (Self::Unreachable, Self::Active(scopes)) => {
                *self = Self::Active(scopes.clone());
                Ok(true)
            }

            (Self::Active(current), Self::Active(incoming)) if current == incoming => Ok(false),
            (Self::Active(current), Self::Active(incoming)) => problem.site.fail(format_args!(
                "control-flow merge has different active scope stacks: {incoming:?} and \
                 {current:?}",
            )),
        }
    }
}

struct ScopeStackProblem<'a> {
    site: &'a Site,
}

impl DataflowProblem for ScopeStackProblem<'_> {
    type JoinLattice = ScopeStack;
    type Error = Infallible;

    const DIRECTION: Direction = Direction::Forward;
    const EDGE_SENSITIVE: bool = false;

    async fn bottom(&mut self, _block_id: BlockID) -> Result<ScopeStack, Infallible> {
        Ok(ScopeStack::Unreachable)
    }

    async fn boundary_facts(&mut self, _block_id: BlockID) -> Result<ScopeStack, Infallible> {
        Ok(ScopeStack::active())
    }

    async fn transfer_instruction(
        &mut self,
        point: Point,
        instruction: &Instruction,
        state: &mut ScopeStack,
    ) -> Result<(), Infallible> {
        let ScopeStack::Active(scopes) = state else {
            return Ok(());
        };

        // Track scope lifetime operations while leaving all value-producing
        // instructions irrelevant to this verification.
        match instruction {
            Instruction::ScopePush(scope_id) => scopes.push(*scope_id),
            Instruction::ScopePop(scope_id) => {
                let active_scope = scopes.last().copied();
                if active_scope != Some(*scope_id) {
                    self.site.fail(format_args!(
                        "scope pop at {point:?} popped {scope_id:?}, but the active scope was \
                         {active_scope:?}",
                    ));
                }
                scopes.pop();
            }
            Instruction::Expression(_)
            | Instruction::ExprDiscard(_)
            | Instruction::AddressDrop(_)
            | Instruction::EnumDrop(_)
            | Instruction::Store(_) => {}
        }

        Ok(())
    }

    async fn transfer_terminator(
        &mut self,
        _block_id: BlockID,
        terminator: &Terminator,
        _state: &mut ScopeStack,
    ) -> Result<(), Infallible> {
        match terminator {
            Terminator::Jump(_)
            | Terminator::Conditional(_)
            | Terminator::Return(_)
            | Terminator::Suspendable(_)
            | Terminator::Abandon
            | Terminator::Panic(_)
            | Terminator::VariantSwitch(_)
            | Terminator::Unreachable => Ok(()),
        }
    }

    async fn transfer_edge(
        &mut self,
        _edge: &ControlFlowEdge,
        _state: &mut ScopeStack,
    ) -> Result<(), Infallible> {
        Ok(())
    }
}

pub(super) async fn verify(site: &Site, function: &IRFunction) {
    let Ok(solution) = function.solve_dataflow(&mut ScopeStackProblem { site }).await;

    for block_id in solution.reachable_blocks() {
        if !function.block_terminator(block_id).is_some_and(Terminator::is_exit_and_unwind) {
            continue;
        }
        if let Some(ScopeStack::Active(scopes)) = solution.block_exit(block_id)
            && !scopes.is_empty()
        {
            site.fail(format_args!("exit from block {block_id:?} leaves active scopes {scopes:?}"));
        }
    }
}

#[cfg(test)]
mod tests;
