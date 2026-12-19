use std::{collections::HashMap, sync::Arc};

use qbice::storage::intern::Interned;
use rayc_arena::ID;
use rayc_ir::{
    address::{Address, Local, Projection},
    cfg::{Block, Call, Instruction, Invoke, Point, Terminator},
    dataflow::{DataflowProblem, JoinLattice},
    ir_closure::IRClosureParameter,
    ir_expr::{IRExpr, IRExprKind, load::Load, tuple::Tuple},
    ir_function::{IRFunctionID, IRFunctionMap},
    ir_variable::IRVariableID,
};
use rayc_lexical::tree::{OffsetMode, ROOT_BRANCH_ID, RelativeLocation, RelativeSpan};
use rayc_qbice::{
    Engine, InMemoryFactory, PrecomputedExecutor, TrackedEngine, create_minimal_engine,
};
use rayc_semantic_element::{
    all_marker_implementations::AllMarkerImplementations,
    struct_body::{Field, Key as StructBodyKey, StructBody},
};
use rayc_solver::Solver;
use rayc_source_file::GlobalSourceID;
use rayc_symbol::{
    GlobalSymbolID, SymbolID,
    accessibility::Accessibility,
    core_item::{CoreItem, CoreRegistry, RegistryKey},
};
use rayc_target::TargetID;
use rayc_type::{
    poly_var::{Key as PolyVarMapKey, PolyVarMap},
    subst::Subst,
    ty::{Integer, Primitive, Ty, TyKind, args::Args, self_instance::SelfInstance},
    where_clause::{AssociatedTypeEquality, PredicateKind},
};

use super::{PlaceState, PossibleStates, StackState, StackStateProblem};

fn point(instruction_idx: usize) -> Point {
    Point::new_instruction(ID::<Block>::new(0), instruction_idx)
}

fn leaf_type(engine: &TrackedEngine) -> Interned<Ty> {
    Ty::new_primitive(Primitive::Integer(Integer::Int32), engine)
}

fn tuple_type(engine: &TrackedEngine) -> Interned<Ty> {
    let leaf = leaf_type(engine);
    Ty::new_tuple(engine.intern_unsized([leaf.clone(), leaf]), engine)
}

fn nested_tuple_type(engine: &TrackedEngine) -> Interned<Ty> {
    let leaf = leaf_type(engine);
    let nested = Ty::new_tuple(engine.intern_unsized([leaf.clone(), leaf.clone()]), engine);
    Ty::new_tuple(engine.intern_unsized([nested, leaf]), engine)
}

fn function_with_variable(ty: Interned<Ty>) -> (IRFunctionMap, IRFunctionID, Local) {
    let mut functions = IRFunctionMap::new(GlobalSymbolID::default(), test_span());
    let function_id = functions.root_id();
    let scope_id = functions.root_scope_id(function_id);
    let variable_id =
        functions.create_variable_in_scope(function_id, scope_id, ty, test_span(), None);
    (functions, function_id, Local::Variable(variable_id))
}

async fn stack_state_problem(
    solver: Solver,
    functions: &IRFunctionMap,
    function_id: IRFunctionID,
) -> StackStateProblem<'_> {
    StackStateProblem::new(
        solver,
        functions.get_function(function_id),
        functions.captures_for_function(function_id),
    )
    .await
}

async fn engine_without_marker_implementations(
    marker_id: rayc_symbol::GlobalSymbolID,
) -> TrackedEngine {
    let mut engine = Engine::new_with(
        qbice::serialize::Plugin::default(),
        InMemoryFactory,
        qbice::stable_hash::SeededStableHasherBuilder::new(0),
    )
    .await
    .unwrap();
    let implementations = engine.intern_unsized([]);
    engine.register_executor(Arc::new(PrecomputedExecutor::new(HashMap::from([(
        AllMarkerImplementations { marker_id, target_id: TargetID::TEST },
        implementations,
    )]))));
    engine.register_executor(Arc::new(PrecomputedExecutor::new(HashMap::from([(
        RegistryKey,
        engine.intern(CoreRegistry::new([(CoreItem::Copy, marker_id)])),
    )]))));

    Arc::new(engine).tracked().await
}

// input: move from component 0 of an opaque projection
// premise: the solver normalizes the projection to (int32, int32)
// output: component 0 is moved and component 1 remains initialized
#[tokio::test]
async fn projected_move_normalizes_the_type_before_inspecting_its_shape() {
    let owner = TargetID::TEST.make_global(SymbolID::from_u128(1));
    let member_id = TargetID::TEST.make_global(SymbolID::from_u128(2));
    let mut engine = Engine::new_with(
        qbice::serialize::Plugin::default(),
        InMemoryFactory,
        qbice::stable_hash::SeededStableHasherBuilder::new(0),
    )
    .await
    .unwrap();
    engine.register_executor(Arc::new(PrecomputedExecutor::new(HashMap::from([(
        rayc_type::associated_type_kind::Key { symbol_id: member_id },
        TyKind::Star,
    )]))));
    let engine = Arc::new(engine).tracked().await;
    let dictionary = engine.intern(Ty::SelfInstance(SelfInstance::new(owner)));
    let alias = Ty::new_instance_associated(member_id, dictionary, [], &engine).await;
    let normalized = tuple_type(&engine);
    let solver =
        Solver::with_givens(engine.clone(), owner, [PredicateKind::AssociatedTypeEquality(
            AssociatedTypeEquality::new(alias.clone(), normalized),
        )])
        .await;
    let (functions, function_id, root) = function_with_variable(alias);
    let problem = stack_state_problem(solver, &functions, function_id).await;
    let mut state = StackState::new_reachable();
    let StackState::Reachable(slots) = &mut state else {
        unreachable!();
    };
    slots.set(root, PlaceState::new_initialized());

    assert!(state.move_place(root, &[Projection::Tuple(0)], point(1), &problem).await);

    let StackState::Reachable(slots) = state else {
        unreachable!();
    };
    let PlaceState::Partial(components) = slots.state(root).unwrap() else {
        panic!("the normalized tuple should be expanded");
    };
    assert!(!components[&Projection::Tuple(0)].is_initialized());
    assert!(components[&Projection::Tuple(1)].is_initialized());
}

// input: tuple projection from int32
// premise: this projection is invalid in type-checked IR
// output: internal compiler error
#[tokio::test]
#[should_panic(expected = "does not match normalized type")]
async fn projected_move_panics_when_the_projection_does_not_match_the_type() {
    let engine = create_minimal_engine().await;
    let (functions, function_id, root) = function_with_variable(leaf_type(&engine));
    let problem =
        stack_state_problem(Solver::without_givens(engine.clone()).await, &functions, function_id)
            .await;
    let mut state = StackState::new_reachable();
    let StackState::Reachable(slots) = &mut state else {
        unreachable!();
    };
    slots.set(root, PlaceState::new_initialized());

    let _ = state.move_place(root, &[Projection::Tuple(0)], point(1), &problem).await;
}

fn test_span() -> RelativeSpan {
    RelativeSpan {
        start: RelativeLocation { offset: 0, mode: OffsetMode::Start, relative_to: ROOT_BRANCH_ID },
        end: RelativeLocation { offset: 1, mode: OffsetMode::End, relative_to: ROOT_BRANCH_ID },
        source_id: GlobalSourceID::default(),
    }
}

async fn recursive_struct() -> (TrackedEngine, Interned<Ty>, Projection) {
    let mut engine = Engine::new_with(
        qbice::serialize::Plugin::default(),
        InMemoryFactory,
        qbice::stable_hash::SeededStableHasherBuilder::new(0),
    )
    .await
    .unwrap();
    let struct_id = TargetID::TEST.make_global(SymbolID::from_u128(1));
    engine.register_executor(Arc::new(PrecomputedExecutor::new(HashMap::from([(
        PolyVarMapKey { symbol_id: struct_id },
        engine.intern(PolyVarMap::new()),
    )]))));

    let mut engine = Arc::new(engine);
    let tracked = engine.clone().tracked().await;
    let recursive_ty = Ty::new_struct(struct_id, Args::new([], &tracked), &tracked);
    let mut body = StructBody::new();
    let field_id = body
        .insert(
            Field::builder()
                .name(tracked.intern_unsized("tail"))
                .span(test_span())
                .ty(recursive_ty.clone())
                .accessibility(Accessibility::Public)
                .build(),
        )
        .unwrap();
    let body = tracked.intern(body);
    drop(tracked);

    Arc::get_mut(&mut engine).unwrap().register_executor(Arc::new(PrecomputedExecutor::new(
        HashMap::from([(StructBodyKey { symbol_id: struct_id }, body)]),
    )));

    (engine.tracked().await, recursive_ty, Projection::Field(field_id))
}

#[tokio::test]
async fn move_rejects_a_never_initialized_place() {
    let engine = create_minimal_engine().await;
    let (functions, function_id, root) = function_with_variable(leaf_type(&engine));
    let problem =
        stack_state_problem(Solver::without_givens(engine.clone()).await, &functions, function_id)
            .await;
    let mut state = StackState::new_reachable();
    let StackState::Reachable(slots) = &mut state else {
        unreachable!();
    };
    slots.set(root, PlaceState::new_uninitialized());
    let original = state.clone();

    assert!(!state.move_place(root, &[], point(1), &problem).await);
    assert_eq!(state, original);
}

#[tokio::test]
async fn root_scope_push_initializes_parameters_but_not_variables() {
    let engine = create_minimal_engine().await;
    let ty = leaf_type(&engine);
    let mut functions = IRFunctionMap::new(GlobalSymbolID::default(), test_span());
    let capture_map = functions.new_capture_map();
    let function_id = functions.insert_closure(ty.clone(), ty.clone(), capture_map, test_span());
    let parameter_id = functions
        .insert_closure_parameter(function_id, IRClosureParameter::new(ty.clone(), test_span()));
    let root_scope = functions.root_scope_id(function_id);
    let variable_id =
        functions.create_variable_in_scope(function_id, root_scope, ty, test_span(), None);
    let variable = Local::Variable(variable_id);
    let parameter = Local::ClosureParameter(parameter_id);
    let mut problem =
        stack_state_problem(Solver::without_givens(engine.clone()).await, &functions, function_id)
            .await;

    let mut boundary = problem.boundary_facts(ID::<Block>::new(0)).await.unwrap();
    problem
        .transfer_instruction(point(0), &Instruction::ScopePush(root_scope), &mut boundary)
        .await
        .unwrap();

    let StackState::Reachable(slots) = boundary else {
        panic!("boundary facts should be reachable");
    };
    assert!(!slots.state(variable).unwrap().is_initialized());
    assert!(slots.state(parameter).unwrap().is_initialized());
}

#[tokio::test]
async fn scope_pop_removes_local_and_function_input_slots() {
    let engine = create_minimal_engine().await;
    let ty = leaf_type(&engine);
    let mut functions = IRFunctionMap::new(GlobalSymbolID::default(), test_span());
    let capture_map = functions.new_capture_map();
    let function_id = functions.insert_closure(ty.clone(), ty.clone(), capture_map, test_span());
    let parameter_id = functions
        .insert_closure_parameter(function_id, IRClosureParameter::new(ty.clone(), test_span()));
    let root_scope = functions.root_scope_id(function_id);
    let variable_id =
        functions.create_variable_in_scope(function_id, root_scope, ty, test_span(), None);
    let variable = Local::Variable(variable_id);
    let parameter = Local::ClosureParameter(parameter_id);
    let mut problem =
        stack_state_problem(Solver::without_givens(engine.clone()).await, &functions, function_id)
            .await;
    let mut state = StackState::new_reachable();
    problem
        .transfer_instruction(point(0), &Instruction::ScopePush(root_scope), &mut state)
        .await
        .unwrap();

    problem
        .transfer_instruction(point(1), &Instruction::ScopePop(root_scope), &mut state)
        .await
        .unwrap();

    let StackState::Reachable(slots) = state else {
        unreachable!();
    };
    assert_eq!(slots.state(variable), None);
    assert_eq!(slots.state(parameter), None);
}

#[tokio::test]
async fn load_moves_a_non_copy_place() {
    let copy_marker = TargetID::TEST.make_global(SymbolID::from_u128(1));
    let engine = engine_without_marker_implementations(copy_marker).await;
    let ty = Ty::new_error(TyKind::Star, &engine);
    let site = TargetID::TEST.make_global(SymbolID::from_u128(2));
    let (mut functions, function_id, root) = function_with_variable(ty.clone());
    let Local::Variable(variable_id) = root else {
        unreachable!();
    };
    let address = Address::new_variable(variable_id, &engine);
    let expression_id =
        functions.insert_expression(function_id, IRExpr::new(Load::new(address), test_span(), ty));
    let mut problem = stack_state_problem(
        Solver::with_givens(engine.clone(), site, []).await,
        &functions,
        function_id,
    )
    .await;
    let mut state = StackState::new_reachable();
    let StackState::Reachable(slots) = &mut state else {
        unreachable!();
    };
    slots.push_scope(functions.root_scope_id(function_id));
    slots.set(root, PlaceState::new_initialized());

    problem
        .transfer_instruction(point(1), &Instruction::Expression(expression_id), &mut state)
        .await
        .unwrap();

    let StackState::Reachable(slots) = state else {
        unreachable!();
    };
    assert_eq!(slots.state(root), Some(&PlaceState::new_moved_at(point(1))));
}

#[tokio::test]
async fn load_preserves_a_copy_place() {
    let copy_marker = TargetID::TEST.make_global(SymbolID::from_u128(1));
    let engine = engine_without_marker_implementations(copy_marker).await;
    let ty = leaf_type(&engine);
    let site = TargetID::TEST.make_global(SymbolID::from_u128(2));
    let (mut functions, function_id, root) = function_with_variable(ty.clone());
    let Local::Variable(variable_id) = root else {
        unreachable!();
    };
    let address = Address::new_variable(variable_id, &engine);
    let expression_id =
        functions.insert_expression(function_id, IRExpr::new(Load::new(address), test_span(), ty));
    let mut problem = stack_state_problem(
        Solver::with_givens(engine.clone(), site, []).await,
        &functions,
        function_id,
    )
    .await;
    let mut state = StackState::new_reachable();
    let StackState::Reachable(slots) = &mut state else {
        unreachable!();
    };
    slots.push_scope(functions.root_scope_id(function_id));
    slots.set(root, PlaceState::new_initialized());

    problem
        .transfer_instruction(point(1), &Instruction::Expression(expression_id), &mut state)
        .await
        .unwrap();

    let StackState::Reachable(slots) = state else {
        unreachable!();
    };
    assert_eq!(slots.state(root), Some(&PlaceState::new_initialized()));
}

#[tokio::test]
async fn store_restores_a_place() {
    let engine = create_minimal_engine().await;
    let ty = leaf_type(&engine);
    let (mut functions, function_id, root) = function_with_variable(ty);
    let Local::Variable(variable_id) = root else {
        unreachable!();
    };
    let block_id = functions.entry_block(function_id);
    functions.push_store(
        function_id,
        block_id,
        Address::new_variable(variable_id, &engine),
        ID::<IRExpr>::new(0),
        test_span(),
    );
    let instruction = functions.get_function(function_id).block_instructions(block_id)[0].clone();
    let mut problem =
        stack_state_problem(Solver::without_givens(engine.clone()).await, &functions, function_id)
            .await;
    let mut state = StackState::new_reachable();
    let StackState::Reachable(slots) = &mut state else {
        unreachable!();
    };
    slots.set(root, PlaceState::new_uninitialized());

    problem.transfer_instruction(point(1), &instruction, &mut state).await.unwrap();

    let StackState::Reachable(slots) = state else {
        unreachable!();
    };
    assert_eq!(slots.state(root), Some(&PlaceState::new_initialized()));
}

#[tokio::test]
async fn move_rejects_a_place_after_its_first_move() {
    let engine = create_minimal_engine().await;
    let (functions, function_id, root) = function_with_variable(leaf_type(&engine));
    let problem =
        stack_state_problem(Solver::without_givens(engine.clone()).await, &functions, function_id)
            .await;
    let mut state = StackState::new_reachable();
    let StackState::Reachable(slots) = &mut state else {
        unreachable!();
    };
    slots.set(root, PlaceState::new_initialized());

    assert!(state.move_place(root, &[], point(1), &problem).await);
    assert!(!state.move_place(root, &[], point(2), &problem).await);

    let StackState::Reachable(slots) = state else {
        unreachable!();
    };
    let PlaceState::Uniform(PossibleStates::Uninitialized(history)) = slots.state(root).unwrap()
    else {
        panic!("the moved place should be uniformly uninitialized");
    };
    assert_eq!(history.points().collect::<Vec<_>>(), vec![point(1)]);
}

#[tokio::test]
async fn moving_one_component_partially_initializes_its_aggregate() {
    let engine = create_minimal_engine().await;
    let (functions, function_id, root) = function_with_variable(tuple_type(&engine));
    let problem =
        stack_state_problem(Solver::without_givens(engine.clone()).await, &functions, function_id)
            .await;
    let mut state = StackState::new_reachable();
    let StackState::Reachable(slots) = &mut state else {
        unreachable!();
    };
    slots.set(root, PlaceState::new_initialized());

    assert!(state.move_place(root, &[Projection::Tuple(0)], point(1), &problem).await);
    assert!(!state.move_place(root, &[], point(2), &problem).await);

    let StackState::Reachable(slots) = state else {
        unreachable!();
    };
    let PlaceState::Partial(components) = slots.state(root).unwrap() else {
        panic!("moving a tuple component should expand its aggregate state");
    };
    assert!(!components[&Projection::Tuple(0)].is_initialized());
    assert!(components[&Projection::Tuple(1)].is_initialized());
}

#[tokio::test]
async fn moving_an_initialized_sibling_through_a_partial_parent_succeeds() {
    let engine = create_minimal_engine().await;
    let (functions, function_id, root) = function_with_variable(tuple_type(&engine));
    let problem =
        stack_state_problem(Solver::without_givens(engine.clone()).await, &functions, function_id)
            .await;
    let mut state = StackState::new_reachable();
    let StackState::Reachable(slots) = &mut state else {
        unreachable!();
    };
    slots.set(root, PlaceState::new_initialized());
    assert!(state.move_place(root, &[Projection::Tuple(0)], point(1), &problem).await);

    assert!(state.move_place(root, &[Projection::Tuple(1)], point(2), &problem).await);

    let StackState::Reachable(slots) = state else {
        unreachable!();
    };
    let PlaceState::Partial(components) = slots.state(root).unwrap() else {
        panic!("moving tuple components should preserve their independent states");
    };
    assert!(!components[&Projection::Tuple(0)].is_initialized());
    assert!(!components[&Projection::Tuple(1)].is_initialized());
}

#[tokio::test]
async fn restoring_a_nested_place_preserves_uninitialized_siblings() {
    let engine = create_minimal_engine().await;
    let (functions, function_id, root) = function_with_variable(nested_tuple_type(&engine));
    let problem =
        stack_state_problem(Solver::without_givens(engine.clone()).await, &functions, function_id)
            .await;
    let mut state = StackState::new_reachable();
    let StackState::Reachable(slots) = &mut state else {
        unreachable!();
    };
    slots.set(root, PlaceState::new_uninitialized());
    let mut address = Address::new_variable(IRVariableID::new(0), &engine);
    address.add_tuple_index(0, &engine);
    address.add_tuple_index(1, &engine);

    assert!(state.restore(&address, &problem).await);

    let StackState::Reachable(slots) = state else {
        unreachable!();
    };
    let PlaceState::Partial(root_components) = slots.state(root).unwrap() else {
        panic!("restoring a nested component should expand the root tuple");
    };
    let PlaceState::Partial(nested_components) = &root_components[&Projection::Tuple(0)] else {
        panic!("restoring a nested component should expand its parent tuple");
    };
    assert!(!nested_components[&Projection::Tuple(0)].is_initialized());
    assert!(nested_components[&Projection::Tuple(1)].is_initialized());
    assert!(!root_components[&Projection::Tuple(1)].is_initialized());
}

#[tokio::test]
async fn restoring_the_last_moved_component_reinitializes_the_aggregate() {
    let engine = create_minimal_engine().await;
    let (functions, function_id, root) = function_with_variable(tuple_type(&engine));
    let problem =
        stack_state_problem(Solver::without_givens(engine.clone()).await, &functions, function_id)
            .await;
    let mut state = StackState::new_reachable();
    let StackState::Reachable(slots) = &mut state else {
        unreachable!();
    };
    slots.set(root, PlaceState::new_initialized());
    let projections = [Projection::Tuple(0)];
    assert!(state.move_place(root, &projections, point(1), &problem).await);

    assert!(state.restore_place(root, &projections, &problem).await);

    let StackState::Reachable(slots) = state else {
        unreachable!();
    };
    assert_eq!(slots.state(root), Some(&PlaceState::new_initialized()));
}

#[tokio::test]
async fn projected_move_expands_recursive_structs_only_along_the_address() {
    let (engine, recursive_ty, field) = recursive_struct().await;
    let (functions, function_id, root) = function_with_variable(recursive_ty);
    let problem =
        stack_state_problem(Solver::without_givens(engine).await, &functions, function_id).await;
    let mut state = StackState::new_reachable();
    let StackState::Reachable(slots) = &mut state else {
        unreachable!();
    };
    slots.set(root, PlaceState::new_initialized());

    assert!(state.move_place(root, &[field, field], point(1), &problem).await);

    let StackState::Reachable(slots) = state else {
        unreachable!();
    };
    let PlaceState::Partial(root_components) = slots.state(root).unwrap() else {
        panic!("the root recursive aggregate should be expanded once");
    };
    let PlaceState::Partial(nested_components) = &root_components[&field] else {
        panic!("the projected recursive child should be expanded once");
    };
    assert!(!nested_components[&field].is_initialized());
}

#[tokio::test]
async fn join_preserves_partial_initialization() {
    let engine = create_minimal_engine().await;
    let (functions, function_id, root) = function_with_variable(tuple_type(&engine));
    let problem =
        stack_state_problem(Solver::without_givens(engine.clone()).await, &functions, function_id)
            .await;

    let mut left_slots = super::StackSlots::new();
    left_slots.set(root, PlaceState::new_initialized());
    let mut left = StackState::Reachable(left_slots);
    assert!(left.move_place(root, &[Projection::Tuple(0)], point(1), &problem).await);
    let mut right_slots = super::StackSlots::new();
    right_slots.set(root, PlaceState::new_initialized());
    let right = StackState::Reachable(right_slots);

    assert!(!left.join(&right, &problem).await.unwrap());

    let StackState::Reachable(slots) = left else {
        unreachable!();
    };
    let PlaceState::Partial(components) = slots.state(root).unwrap() else {
        panic!("the moved component should remain uninitialized after the join");
    };
    assert!(!components[&Projection::Tuple(0)].is_initialized());
    assert!(components[&Projection::Tuple(1)].is_initialized());
}

#[tokio::test]
async fn join_preserves_each_possible_last_move() {
    let engine = create_minimal_engine().await;
    let (functions, function_id, root) = function_with_variable(leaf_type(&engine));
    let problem =
        stack_state_problem(Solver::without_givens(engine.clone()).await, &functions, function_id)
            .await;

    let mut left_slots = super::StackSlots::new();
    left_slots.set(root, PlaceState::new_moved_at(point(1)));
    let mut left = StackState::Reachable(left_slots);
    let mut right_slots = super::StackSlots::new();
    right_slots.set(root, PlaceState::new_moved_at(point(2)));
    let right = StackState::Reachable(right_slots);

    assert!(left.join(&right, &problem).await.unwrap());

    let StackState::Reachable(slots) = left else {
        unreachable!();
    };
    let PlaceState::Uniform(PossibleStates::Uninitialized(history)) = slots.state(root).unwrap()
    else {
        panic!("joining moved places should produce an uninitialized place");
    };
    assert_eq!(history.points().collect::<Vec<_>>(), vec![point(1), point(2)]);
    assert!(!history.may_be_uninitialized_without_move());
}

// input: `x = ()`, then `held` is evaluated and `argument` is given to a
//        call that suspends, whose abandon block pops the root scope
// premise: an abandon edge is an ordinary edge, and the arguments of the
//          call are moved into it on every edge
// output: the abandon block starts with `x` initialized and `held` pending,
//         so both are dropped there, while `argument` and the resume block's
//         parameter are not
#[tokio::test]
async fn abandon_block_owns_what_is_held_across_its_suspension_point() {
    let engine = create_minimal_engine().await;
    let ty = Ty::new_unit(&engine);
    let mut functions = IRFunctionMap::new(GlobalSymbolID::default(), test_span());
    let capture_map = functions.new_capture_map();
    let function_id = functions.insert_closure(ty.clone(), ty.clone(), capture_map, test_span());
    let root_scope = functions.root_scope_id(function_id);
    let variable_id =
        functions.create_variable_in_scope(function_id, root_scope, ty.clone(), test_span(), None);
    let unit = || IRExpr::new(IRExprKind::Tuple(Tuple::new(Vec::new())), test_span(), ty.clone());

    // The entry block stores `x`, evaluates `held` and suspends with
    // `argument`.
    let entry = functions.entry_block(function_id);
    let resume = functions.create_block(function_id);
    let result = functions.push_block_param(function_id, resume, test_span(), ty.clone());
    let abandon = functions.create_block(function_id);
    let stored = functions.insert_expression(function_id, unit());
    let held = functions.insert_expression(function_id, unit());
    let argument = functions.insert_expression(function_id, unit());
    let call = Call::new_direct(GlobalSymbolID::default(), vec![argument], Subst::default());
    functions.push_scope_push_instruction(function_id, entry, root_scope);
    functions.push_expression(function_id, entry, stored);
    functions.push_store(
        function_id,
        entry,
        Address::new_variable(variable_id, &engine),
        stored,
        test_span(),
    );
    functions.push_expression(function_id, entry, held);
    functions.push_expression(function_id, entry, argument);
    functions.set_terminator(
        function_id,
        entry,
        Terminator::Suspendable(
            Invoke::new(call.into(), test_span(), resume, Some(abandon)).into(),
        ),
    );

    // Both successors leave through the root scope.
    for (block, terminator) in [(resume, Terminator::Return(None)), (abandon, Terminator::Abandon)]
    {
        functions.push_scope_pop_instruction(function_id, block, root_scope);
        functions.set_terminator(function_id, block, terminator);
    }

    let mut problem =
        stack_state_problem(Solver::without_givens(engine.clone()).await, &functions, function_id)
            .await;
    let solution = functions.get_function(function_id).solve_dataflow(&mut problem).await.unwrap();

    let Some(StackState::Reachable(slots)) = solution.block_entry(abandon) else {
        panic!("the abandon block should be reachable");
    };
    assert!(slots.state(Local::Variable(variable_id)).unwrap().is_initialized());
    assert!(slots.is_value_unconsumed(held));
    assert!(!slots.is_value_unconsumed(argument));
    assert!(!slots.is_value_unconsumed(result));

    // The result is defined on the resume edge only.
    let Some(StackState::Reachable(slots)) = solution.block_entry(resume) else {
        panic!("the resume block should be reachable");
    };
    assert!(slots.is_value_unconsumed(result));
}
