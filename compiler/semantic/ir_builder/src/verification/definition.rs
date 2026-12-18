use std::{convert::Infallible, fmt};

use rayc_hash::{FxHashMap, FxHashSet};
use rayc_ir::{
    cfg::{BlockID, ControlFlowEdge, Instruction, Point, Suspendable, Terminator},
    dataflow::{DataflowProblem, Direction, JoinLattice},
    ir_expr::IRExprID,
    ir_function::IRFunction,
};

use super::Site;

/// Checks the definitions and uses of the values of `function`.
pub(super) async fn verify(site: &Site, function: &IRFunction) {
    verify_definition_sites(site, function);
    verify_result_blocks(site, function);

    let solution = function.solve_dataflow(&mut AvailabilityProblem { function }).await;
    let Ok(solution) = solution;

    // The solved facts are final, unlike those seen while solving, so the
    // uses are checked by replaying each block from its entry.
    let mut report = |message: fmt::Arguments<'_>| site.fail(message);
    for block_id in solution.reachable_blocks() {
        let Some(Availability::Reachable(entry)) = solution.block_entry(block_id) else {
            continue;
        };

        let mut values = entry.clone();
        for (point, instruction) in function.block_instructions_with_points(block_id) {
            transfer_instruction(function, point.into(), instruction, &mut values, &mut report);
        }
        if let Some(terminator) = function.block_terminator(block_id) {
            transfer_terminator(block_id, terminator, &mut values, &mut report);
        }
    }
}

/// Checks that each reachable value is defined at one site, and that block
/// parameters are defined only as such.
fn verify_definition_sites(site: &Site, function: &IRFunction) {
    let mut defined = FxHashSet::default();
    let mut define = |value: IRExprID, as_param: bool| {
        if function.get_expression(value).kind().is_block_param() != as_param {
            site.fail(format_args!(
                "value {value:?} is a block parameter defined elsewhere, or a block's parameter \
                 of another kind",
            ));
        }
        if !defined.insert(value) {
            site.fail(format_args!("value {value:?} is defined more than once"));
        }
    };

    for block_id in function.reachables().blocks() {
        for &param in function.block_params(block_id) {
            define(param, true);
        }
        for instruction in function.block_instructions(block_id) {
            if let Instruction::Expression(expression_id) = instruction {
                define(*expression_id, false);
            }
        }
    }
}

/// Checks that a block given results has only that edge into it, and that the
/// block receiving the result of a [`Suspendable`] has one parameter.
fn verify_result_blocks(site: &Site, function: &IRFunction) {
    let mut incoming = FxHashMap::<BlockID, usize>::default();
    let mut given = Vec::new();

    for block_id in function.reachables().blocks() {
        let Some(terminator) = function.block_terminator(block_id) else {
            continue;
        };
        for edge in terminator.outgoing_edges(block_id) {
            *incoming.entry(edge.target()).or_default() += 1;
            if edge.kind().gives_results() {
                given.push(edge.target());
            }
        }

        if let Some(block) = terminator.as_suspendable().map(Suspendable::result_block)
            && function.block_params(block).len() != 1
        {
            site.fail(format_args!("block {block:?} receives a value, but has not one parameter"));
        }
    }

    for block in given {
        if incoming[&block] != 1 {
            site.fail(format_args!(
                "block {block:?} is given results, but has other edges into it"
            ));
        }
    }
}

/// The values defined on every path, and those consumed on some path.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Values {
    defined: FxHashSet<IRExprID>,
    consumed: FxHashSet<IRExprID>,
}

impl Values {
    /// Defines `value` afresh, as a loop does on each iteration.
    fn define(&mut self, value: IRExprID) {
        self.defined.insert(value);
        self.consumed.remove(&value);
    }

    fn consume(
        &mut self,
        point: Point,
        value: IRExprID,
        report: &mut impl FnMut(fmt::Arguments<'_>),
    ) {
        if !self.defined.contains(&value) {
            report(format_args!(
                "value {value:?} is used at {point:?}, but not defined on every path there"
            ));
        } else if !self.consumed.insert(value) {
            report(format_args!(
                "value {value:?} is used at {point:?}, but already used on some path there"
            ));
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Availability {
    Unreachable,
    Reachable(Values),
}

impl<'a> JoinLattice<AvailabilityProblem<'a>, Infallible> for Availability {
    async fn join(
        &mut self,
        other: &Self,
        _dataflow_problem_ctx: &AvailabilityProblem<'a>,
    ) -> Result<bool, Infallible> {
        let Self::Reachable(other) = other else {
            return Ok(false);
        };
        let Self::Reachable(values) = self else {
            *self = Self::Reachable(other.clone());
            return Ok(true);
        };

        let sizes = (values.defined.len(), values.consumed.len());
        values.defined.retain(|value| other.defined.contains(value));
        values.consumed.extend(other.consumed.iter().copied());
        Ok(sizes != (values.defined.len(), values.consumed.len()))
    }
}

struct AvailabilityProblem<'a> {
    function: &'a IRFunction,
}

impl DataflowProblem for AvailabilityProblem<'_> {
    type JoinLattice = Availability;
    type Error = Infallible;

    const DIRECTION: Direction = Direction::Forward;

    // Block parameters are defined on edges.
    const EDGE_SENSITIVE: bool = true;

    async fn bottom(&mut self, _block_id: BlockID) -> Result<Availability, Infallible> {
        Ok(Availability::Unreachable)
    }

    async fn boundary_facts(&mut self, _block_id: BlockID) -> Result<Availability, Infallible> {
        Ok(Availability::Reachable(Values::default()))
    }

    async fn transfer_instruction(
        &mut self,
        point: Point,
        instruction: &Instruction,
        state: &mut Availability,
    ) -> Result<(), Infallible> {
        if let Availability::Reachable(values) = state {
            transfer_instruction(self.function, point, instruction, values, &mut |_| {});
        }
        Ok(())
    }

    async fn transfer_terminator(
        &mut self,
        block_id: BlockID,
        terminator: &Terminator,
        state: &mut Availability,
    ) -> Result<(), Infallible> {
        if let Availability::Reachable(values) = state {
            transfer_terminator(block_id, terminator, values, &mut |_| {});
        }
        Ok(())
    }

    async fn transfer_edge(
        &mut self,
        edge: &ControlFlowEdge,
        state: &mut Availability,
    ) -> Result<(), Infallible> {
        if let Availability::Reachable(values) = state {
            for &param in self.function.block_params(edge.target()) {
                values.define(param);
            }
        }
        Ok(())
    }
}

fn transfer_instruction(
    function: &IRFunction,
    point: Point,
    instruction: &Instruction,
    values: &mut Values,
    report: &mut impl FnMut(fmt::Arguments<'_>),
) {
    match instruction {
        Instruction::Expression(expression_id) => {
            for operand in function.get_expression(*expression_id).kind().operands() {
                values.consume(point, operand, report);
            }
            values.define(*expression_id);
        }
        Instruction::ExprDiscard(discard) => values.consume(point, discard.expression(), report),
        Instruction::Store(store) => values.consume(point, store.expression(), report),

        Instruction::ScopePush(_)
        | Instruction::ScopePop(_)
        | Instruction::AddressDrop(_)
        | Instruction::EnumDrop(_) => {}
    }
}

fn transfer_terminator(
    block_id: BlockID,
    terminator: &Terminator,
    values: &mut Values,
    report: &mut impl FnMut(fmt::Arguments<'_>),
) {
    let point = Point::Terminator(block_id);
    for value in terminator.operands() {
        values.consume(point, value, report);
    }
}

#[cfg(test)]
mod tests;
