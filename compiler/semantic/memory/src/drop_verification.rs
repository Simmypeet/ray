use std::fmt;

use qbice::storage::intern::Interned;
use rayc_hash::FxHashMap;
use rayc_ir::{
    address::{Address, Projection},
    cfg::{Instruction, Point},
    dataflow::DataflowProblem,
    ir_expr::IRExprID,
    ir_function::{IRFunctionID, IRFunctionMap},
};
use rayc_qbice::TrackedEngine;
use rayc_solver::{Solver, solver::CoroutineSavedLocalsVisibility};
use rayc_symbol::GlobalSymbolID;
use rayc_type::ty::Ty;

use crate::{
    PlaceState, PossibleStates, StackState, StackStateProblem,
    analyze_result::AnalyzeResult,
    drop_resolution::{DroppedValue, resolve_drop_instance},
};

pub async fn verify_drops(
    engine: &TrackedEngine,
    def_id: GlobalSymbolID,
    functions: &IRFunctionMap,
) {
    for (function_id, _) in functions.functions() {
        verify_function(engine, def_id, functions, function_id).await;
    }
}

async fn verify_function(
    engine: &TrackedEngine,
    def_id: GlobalSymbolID,
    functions: &IRFunctionMap,
    function_id: IRFunctionID,
) {
    let function = functions.get_function(function_id);
    let solver = Solver::builder()
        .engine(engine.clone())
        .site(def_id)
        .coroutine_visiblity(CoroutineSavedLocalsVisibility::Deferred)
        .build()
        .await;

    let mut problem =
        StackStateProblem::new(solver, function, functions.captures_for_function(function_id))
            .await;
    let Ok(solution) = function.solve_dataflow(&mut problem).await;
    let mut audit = Audit { def_id, function_id, problem, needs_drop: FxHashMap::default() };

    // Every edge into a merge must agree with the others on what it owns.
    for edge in solution.edges() {
        let (Some(StackState::Reachable(exit)), Some(StackState::Reachable(entry))) =
            (solution.edge_state(edge), solution.block_entry(edge.target()))
        else {
            continue;
        };

        for value in exit.unconsumed_values() {
            if !entry.is_value_unconsumed(value) && audit.value_needs_drop(value).await {
                audit.fail(format_args!(
                    "edge {edge:?} owns value {value:?}, but another edge into its target does not"
                ));
            }
        }

        for root in audit.problem.roots_in_drop_order().await {
            let (Some(entry), Some(exit)) = (entry.state(root), exit.state(root)) else {
                continue;
            };
            let ty = audit.problem.binding_type(root).await;
            let address = root.to_address(audit.problem.engine());
            if let Some(address) = audit.unbalanced_part(entry, exit, ty, address).await {
                audit.fail(format_args!(
                    "edge {edge:?} owns place {address:?}, but another edge into its target does \
                     not"
                ));
            }
        }
    }

    // Replay each block from its solved entry, checking each drop site.
    for block_id in solution.reachable_blocks() {
        let Some(mut state) = solution.block_entry(block_id).cloned() else {
            continue;
        };

        for (point, instruction) in function.block_instructions_with_points(block_id) {
            let point = Point::from(point);
            audit.check_instruction(point, instruction, &state).await;
            let Ok(()) = audit.problem.transfer_instruction(point, instruction, &mut state).await;
        }

        let Some(terminator) = function.block_terminator(block_id) else {
            continue;
        };
        let Ok(()) = audit.problem.transfer_terminator(block_id, terminator, &mut state).await;
        if terminator.is_exit_and_unwind() {
            audit.check_exit(Point::Terminator(block_id), &state).await;
        }
    }
}

/// Answers what still needs a drop, from the stack state of a function.
struct Audit<'a> {
    def_id: GlobalSymbolID,
    function_id: IRFunctionID,
    problem: StackStateProblem<'a>,

    /// Whether dropping each type does anything.
    needs_drop: FxHashMap<Interned<Ty>, bool>,
}

impl Audit<'_> {
    fn fail(&self, message: fmt::Arguments<'_>) -> ! {
        panic!(
            "drop verification failed for {:?}, function {:?}: {message}",
            self.def_id, self.function_id
        )
    }

    /// Checks the drop site `instruction` at `point`, given the `state` just
    /// before it.
    async fn check_instruction(
        &mut self,
        point: Point,
        instruction: &Instruction,
        state: &StackState,
    ) {
        let StackState::Reachable(slots) = state else {
            return;
        };

        match instruction {
            Instruction::ScopePop(scope_id) => {
                for value in slots.unconsumed_values_owned_by(*scope_id) {
                    if !self.problem.is_value_live(value, point)
                        && self.value_needs_drop(value).await
                    {
                        self.fail(format_args!("scope end at {point:?} leaks value {value:?}"));
                    }
                }

                for root in self.problem.scope_roots_in_drop_order(*scope_id).await {
                    let place_state = slots.state(root).expect("a live scope root has a state");
                    let ty = self.problem.binding_type(root).await;
                    let address = root.to_address(self.problem.engine());
                    if let Some(address) = self.owned_part(place_state, ty, address).await {
                        self.fail(format_args!("scope end at {point:?} leaks place {address:?}"));
                    }
                }
            }

            // Memory behind a deref is not tracked.
            Instruction::Store(store) => {
                if let Some(place_state) = state.place_state(store.address()) {
                    let ty = self.address_type(store.address()).await;
                    let address = store.address().clone();
                    if let Some(address) = self.owned_part(place_state, ty, address).await {
                        self.fail(format_args!("store at {point:?} overwrites place {address:?}"));
                    }
                }
            }

            Instruction::AddressDrop(drop) => self.check_held(point, drop.address(), state),
            Instruction::EnumDrop(drop) => {
                for drop in drop.address_drops() {
                    self.check_held(point, drop.address(), state);
                }
            }

            Instruction::ScopePush(_)
            | Instruction::Expression(_)
            | Instruction::ExprDiscard(_) => {}
        }
    }

    /// Checks that a drop of the tracked place `address` drops a value which
    /// is wholly held.
    fn check_held(&self, point: Point, address: &Address, state: &StackState) {
        if state.place_state(address).is_some_and(|place_state| !place_state.is_initialized()) {
            self.fail(format_args!(
                "drop at {point:?} drops {address:?}, which is not wholly held"
            ));
        }
    }

    /// Checks that the function leaves at `point` owning no value that needs a
    /// drop. Scope verification ensures every place has gone with its scope.
    async fn check_exit(&mut self, point: Point, state: &StackState) {
        let StackState::Reachable(slots) = state else {
            return;
        };

        for value in slots.unconsumed_values() {
            if self.value_needs_drop(value).await {
                self.fail(format_args!("exit at {point:?} leaks value {value:?}"));
            }
        }
    }

    /// Returns a part of the place at `address`, of type `ty`, which `state`
    /// holds and which needs a drop.
    async fn owned_part(
        &mut self,
        state: &PlaceState,
        ty: Interned<Ty>,
        address: Address,
    ) -> Option<Address> {
        if state.is_initialized() {
            return self.type_needs_drop(ty).await.then_some(address);
        }

        let components: Vec<(Projection, &PlaceState)> = match state {
            PlaceState::Uniform(_) => return None,
            PlaceState::Partial(components) => {
                components.iter().map(|(projection, state)| (*projection, state)).collect()
            }
            PlaceState::Enum(payloads) => payloads
                .iter()
                .map(|(variant_id, state)| (Projection::VariantPayload(*variant_id), state))
                .collect(),
        };
        for (projection, component) in components {
            let component_ty = self.problem.projected_type(&ty, projection).await;
            let component_address = address.projected(projection, self.problem.engine());
            if let Some(owned) =
                Box::pin(self.owned_part(component, component_ty, component_address)).await
            {
                return Some(owned);
            }
        }

        None
    }

    /// Returns a part of the place at `address`, of type `ty`, which `exit`
    /// holds and needs a drop, but which the merged `entry` does not hold.
    async fn unbalanced_part(
        &mut self,
        entry: &PlaceState,
        exit: &PlaceState,
        ty: Interned<Ty>,
        address: Address,
    ) -> Option<Address> {
        if entry.is_initialized() {
            return None;
        }

        let components: Vec<(Projection, &PlaceState)> = match entry {
            PlaceState::Uniform(PossibleStates::Uninitialized(_)) => {
                return self.owned_part(exit, ty, address).await;
            }
            PlaceState::Uniform(PossibleStates::Initialized) => return None,
            PlaceState::Partial(components) => {
                components.iter().map(|(projection, state)| (*projection, state)).collect()
            }
            PlaceState::Enum(payloads) => payloads
                .iter()
                .map(|(variant_id, state)| (Projection::VariantPayload(*variant_id), state))
                .collect(),
        };
        for (projection, entry_component) in components {
            let component_ty = self.problem.projected_type(&ty, projection).await;
            let component_address = address.projected(projection, self.problem.engine());
            let exit_component = exit.component(projection);
            if let Some(owned) = Box::pin(self.unbalanced_part(
                entry_component,
                exit_component,
                component_ty,
                component_address,
            ))
            .await
            {
                return Some(owned);
            }
        }

        None
    }

    /// Returns the type of the tracked place at `address`.
    async fn address_type(&self, address: &Address) -> Interned<Ty> {
        let root = address.direct_local().expect("a tracked place has a stack root");
        let mut ty = self.problem.binding_type(root).await;
        for projection in address.projections() {
            ty = self.problem.projected_type(&ty, *projection).await;
        }
        ty
    }

    async fn value_needs_drop(&mut self, value: IRExprID) -> bool {
        let ty = self.problem.value_type(value);
        self.type_needs_drop(ty).await
    }

    /// Returns whether dropping a value of type `ty` does anything. A type
    /// without a usable `Drop` dictionary has had its error reported already.
    async fn type_needs_drop(&mut self, ty: Interned<Ty>) -> bool {
        if let Some(needs_drop) = self.needs_drop.get(&ty) {
            return *needs_drop;
        }

        let span = self.problem.function_span();
        let instance = resolve_drop_instance(
            self.problem.solver_mut(),
            ty.clone(),
            DroppedValue::new_simple(span),
            &mut AnalyzeResult::default(),
        )
        .await;
        let needs_drop =
            instance.is_some_and(|instance| !instance.instance().is_no_op_drop_instance());
        self.needs_drop.insert(ty, needs_drop);
        needs_drop
    }
}
