use std::collections::BTreeSet;

use rayc_ir::{
    address::Address,
    cfg::{BlockID, Instruction, Point, Terminator, VariantSwitch},
    dataflow::DataflowProblem,
    ir_expr::IRExprKind,
    ir_function::{IRFunctionID, IRFunctionMap},
};
use rayc_qbice::TrackedEngine;
use rayc_solver::{Solver, solver::CoroutineSavedLocalsVisibility};
use rayc_symbol::GlobalSymbolID;

use crate::{
    PlaceState, StackState, StackStateProblem,
    analyze_result::AnalyzeResult,
    diagnostic::{
        MoveOutOfBorrow, MoveOutOfHandlerCapture, UseAfterMove, UseAfterPartialMove,
        UseBeforeInitialization,
    },
    drop_elaboration::DropElaborator,
};

pub async fn analyze(
    engine: &TrackedEngine,
    def_id: GlobalSymbolID,
    functions: &mut IRFunctionMap,
) -> AnalyzeResult {
    let mut analyze_result = AnalyzeResult::default();

    // Nested functions use the enclosing definition's predicates and target,
    // but each function owns an independent CFG and stack state.
    let function_ids =
        functions.functions().map(|(function_id, _)| function_id).collect::<Vec<_>>();
    for function_id in function_ids {
        let mut elaborator =
            DropElaborator::new(functions.get_function(function_id), &mut analyze_result);
        analyze_function(engine, def_id, functions, function_id, &mut elaborator).await;
        elaborator.insert_drops(functions, function_id);
    }

    analyze_result
}

#[expect(clippy::too_many_lines)]
async fn analyze_function(
    engine: &TrackedEngine,
    def_id: GlobalSymbolID,
    functions: &IRFunctionMap,
    function_id: IRFunctionID,
    elaborator: &mut DropElaborator<'_>,
) {
    let function = functions.get_function(function_id);
    let captures = functions.captures_for_function(function_id);
    let mut problem = StackStateProblem::new(
        Solver::builder()
            .engine(engine.clone())
            .site(def_id)
            .coroutine_visiblity(CoroutineSavedLocalsVisibility::Deferred)
            .build()
            .await,
        function,
        captures,
    )
    .await;
    let solution = function.solve_dataflow(&mut problem).await.unwrap();

    // Replay from stable block-entry facts. Reporting during fixpoint
    // iteration could emit the same error repeatedly from provisional facts.
    //
    // Abandon blocks are replayed last. A value which cannot be dropped on
    // an ordinary path either is then reported there, as it would be in a
    // function that never suspends.
    //
    // This is simply for quality of diagnostics, no semantics are changed.
    let is_abandon_block = |block_id: &BlockID| {
        function.block_terminator(*block_id).is_some_and(Terminator::is_abandon)
    };
    let blocks = solution.reachable_blocks().filter(|block_id| !is_abandon_block(block_id));
    let abandon_blocks = solution.reachable_blocks().filter(is_abandon_block);

    for block_id in blocks.chain(abandon_blocks) {
        let mut state = solution.block_entry(block_id).unwrap().clone();

        for (instruction_idx, instruction) in
            function.block_instructions(block_id).iter().enumerate()
        {
            let point = Point::new_instruction(block_id, instruction_idx);

            match instruction {
                Instruction::Expression(expression_id) => {
                    let expression = function.get_expression(*expression_id);
                    match expression.kind() {
                        IRExprKind::Load(load) => {
                            let read = load
                                .address()
                                .deref_base(engine)
                                .unwrap_or_else(|| load.address().clone());
                            check_read(elaborator, expression.span(), &read, &state, function);

                            // Memory behind a reference is only borrowed.
                            if problem.load_moves_out_of_borrow(load, expression.ty().clone()).await
                            {
                                elaborator.push_diagnostic(
                                    MoveOutOfBorrow::builder()
                                        .move_span(expression.span())
                                        .build()
                                        .into(),
                                );
                            }

                            if problem.is_borrowed_capture(load.address())
                                && problem.load_moves(load, expression.ty().clone()).await
                            {
                                let root = load
                                    .address()
                                    .direct_local()
                                    .expect("a capture is a stack root");
                                let capture_span = problem.binding_span(root).await;
                                elaborator.push_diagnostic(
                                    MoveOutOfHandlerCapture::new(expression.span(), capture_span)
                                        .into(),
                                );
                            }
                        }

                        // Borrowing a place behind a dereference reads the
                        // pointer it dereferences.
                        IRExprKind::RefOf(ref_of) => {
                            if let Some(base) = ref_of.address().deref_base(engine) {
                                check_read(elaborator, expression.span(), &base, &state, function);
                            }
                        }

                        IRExprKind::Error
                        | IRExprKind::Unreachable
                        | IRExprKind::Hole(_)
                        | IRExprKind::Literal(_)
                        | IRExprKind::Binary(_)
                        | IRExprKind::Call(_)
                        | IRExprKind::BlockParam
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

                Instruction::ScopePop(scope_id) => {
                    elaborator.scope_drops(point, *scope_id, &state, &mut problem).await;
                }

                Instruction::Store(store) => {
                    if let Some(base) = store.address().deref_base(engine) {
                        check_read(elaborator, store.span(), &base, &state, function);
                    }

                    let ty = function.get_expression(store.expression()).ty().clone();
                    elaborator
                        .reassignment_drops(point, store.address(), ty, &state, &mut problem)
                        .await;
                }

                Instruction::ScopePush(_)
                | Instruction::ExprDiscard(_)
                | Instruction::AddressDrop(_)
                | Instruction::EnumDrop(_) => {}
            }

            problem.transfer_instruction(point, instruction, &mut state).await.unwrap();
        }

        if let Some(switch) =
            function.block_terminator(block_id).and_then(Terminator::as_variant_switch)
        {
            check_discriminant_read(elaborator, switch, &state, function, engine);
        }
    }

    // Balance the stack on each edge into a merge. The state an edge carries
    // already has the values consumed or defined on that edge accounted for.
    let drop_order = problem.roots_in_drop_order().await;
    for edge in solution.edges() {
        let (Some(exit), Some(entry)) =
            (solution.edge_state(edge), solution.block_entry(edge.target()))
        else {
            continue;
        };

        elaborator.merge_drops(*edge, exit, entry, &drop_order, &mut problem).await;
    }
}

/// Reports a read at `span` of the place `address` when that place may be
/// uninitialized in `state`. Untracked places are never reported.
fn check_read(
    elaborator: &mut DropElaborator<'_>,
    span: rayc_lexical::tree::RelativeSpan,
    address: &Address,
    state: &StackState,
    function: &rayc_ir::ir_function::IRFunction,
) {
    if let Some(place_state) = state.place_state(address)
        && !place_state.is_initialized()
    {
        diagnostics_for_load(elaborator, span, place_state, function);
    }
}

/// Reports a switch on an enum that may be even partly uninitialized.
fn check_discriminant_read(
    elaborator: &mut DropElaborator<'_>,
    switch: &VariantSwitch,
    state: &StackState,
    function: &rayc_ir::ir_function::IRFunction,
    engine: &TrackedEngine,
) {
    // a switch through a dereference reads the pointer it dereferences
    if let Some(base) = switch.address().deref_base(engine) {
        check_read(elaborator, switch.scrutinee_span(), &base, state, function);
        return;
    }

    check_read(elaborator, switch.scrutinee_span(), switch.address(), state, function);
}

/// Returns the spans of the most recent moves which may have left `state`
/// uninitialized.
fn diagnostics_for_load(
    drop_elabotor: &mut DropElaborator<'_>,
    use_span: rayc_lexical::tree::RelativeSpan,
    state: &PlaceState,
    function: &rayc_ir::ir_function::IRFunction,
) {
    let mut move_points = BTreeSet::new();
    let mut may_be_uninitialized_without_move = false;
    state.visit_uninitialized(&mut |history| {
        move_points.extend(history.points());
        may_be_uninitialized_without_move |= history.may_be_uninitialized_without_move();
    });

    if may_be_uninitialized_without_move {
        drop_elabotor.push_diagnostic(UseBeforeInitialization::new(use_span).into());
    }

    if move_points.is_empty() {
        return;
    }

    let move_spans = move_points.into_iter().map(|point| move_span(function, point)).collect();
    drop_elabotor.push_diagnostic(if state.is_partially_moved() {
        UseAfterPartialMove::new(use_span, move_spans).into()
    } else {
        UseAfterMove::new(use_span, move_spans).into()
    });
}

fn move_span(
    function: &rayc_ir::ir_function::IRFunction,
    point: Point,
) -> rayc_lexical::tree::RelativeSpan {
    let Point::Instruction(point) = point else {
        unreachable!("only load instructions record move points")
    };
    let Instruction::Expression(expression_id) =
        &function.block_instructions(point.block_id)[point.instruction_idx]
    else {
        unreachable!("only load instructions record move points")
    };
    function.get_expression(*expression_id).span()
}
