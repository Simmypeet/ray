use qbice::storage::intern::Interned;
use rayc_symbol::SymbolID;
use rayc_target::TargetID;
use rayc_type::{
    capture::{CaptureMode, LoadKind},
    subst::Subst,
    ty::{Mutability, Ty, TyKind, inference::Inference},
};

use super::{CapturePlanBuilder, CopyOracle};
use crate::{
    name_binding::NameBindingID,
    test_map::TestMap,
    typed_expr::{
        TypedExprKind,
        binary::{Binary, BinaryOp},
        deref::Deref,
        literal::Literal,
        r#move::Move,
        paren::Paren,
        ref_of::RefOf,
        run_with::RunWith,
        tuple::Tuple,
        tuple_index::TupleIndex,
    },
    typed_function::TypedFunctionID,
};

const READ: CaptureMode = CaptureMode::Reference(Mutability::Immutable);
const WRITE: CaptureMode = CaptureMode::Reference(Mutability::Mutable);
const MOVE: CaptureMode = CaptureMode::Value(LoadKind::Implicit);

/// Gives every type the same answer, except `copy`, which is `Copy`.
struct Oracle {
    copy: Option<Interned<Ty>>,
    others: Option<bool>,
}

impl Oracle {
    const fn new(others: Option<bool>) -> Self { Self { copy: None, others } }
}

impl CopyOracle for Oracle {
    async fn is_copy(&mut self, ty: &Interned<Ty>) -> Option<bool> {
        if self.copy.as_ref() == Some(ty) { Some(true) } else { self.others }
    }
}

/// Returns the plans of `map`, where every type is `Copy` or none is.
async fn materialize(map: &TestMap, copy: bool) -> CapturePlanBuilder {
    let mut builder = CapturePlanBuilder::new(&map.functions);
    builder.try_materialize(&map.functions, &mut Oracle::new(Some(copy))).await;
    builder
}

fn assert_captures(
    builder: &CapturePlanBuilder,
    function: TypedFunctionID,
    expected: impl IntoIterator<Item = (NameBindingID, CaptureMode)>,
) {
    let plan = builder.capture_plan_of_function_id(function);
    assert_eq!(plan.captures, expected.into_iter().collect::<Vec<_>>());
}

#[tokio::test]
async fn reading_a_copy_field_borrows_its_non_copy_owner() {
    let engine = rayc_qbice::create_minimal_engine().await;
    let mut map = TestMap::new(&engine);
    let root = map.functions.root_id();
    let owner = map.variable(root, "owner");
    let child = map.closure();
    let copy = Interned::new_duplicating(Ty::Inference(Inference::new(TyKind::Star, 7)));

    let operand = map.identifier(child, owner);
    let field = TypedExprKind::TupleIndex(TupleIndex::new(operand, 0));
    let field = map.expression_of_type(child, field, copy.clone());
    map.statement(child, field);
    let closure = map.closure_expression(root, child);
    map.statement(root, closure);

    let mut builder = CapturePlanBuilder::new(&map.functions);
    let mut oracle = Oracle { copy: Some(copy), others: Some(false) };
    builder.try_materialize(&map.functions, &mut oracle).await;

    assert_captures(&builder, child, [(owner, READ)]);
}

#[tokio::test]
async fn reading_and_assigning_a_copy_binding_borrows_it_mutably() {
    let engine = rayc_qbice::create_minimal_engine().await;
    let mut map = TestMap::new(&engine);
    let root = map.functions.root_id();
    let count = map.variable(root, "count");
    let child = map.closure();

    let write = map.identifier(child, count);
    let read = map.identifier(child, count);
    let assignment =
        map.expression(child, TypedExprKind::Binary(Binary::new(write, BinaryOp::Assign, read)));
    map.statement(child, assignment);
    let closure = map.closure_expression(root, child);
    map.statement(root, closure);

    let mut builder = CapturePlanBuilder::new(&map.functions);
    builder.try_materialize(&map.functions, &mut Oracle::new(Some(true))).await;

    assert_captures(&builder, child, [(count, WRITE)]);
}

#[tokio::test]
async fn nested_captures_reach_the_parent_unless_it_owns_them() {
    let engine = rayc_qbice::create_minimal_engine().await;
    let mut map = TestMap::new(&engine);
    let root = map.functions.root_id();
    let ancestor = map.variable(root, "ancestor");
    let outer = map.closure();
    let local = map.variable(outer, "local");
    let inner = map.closure();

    for binding in [ancestor, local] {
        let read = map.identifier(inner, binding);
        map.statement(inner, read);
    }
    let inner_closure = map.closure_expression(outer, inner);
    map.statement(outer, inner_closure);
    let outer_closure = map.closure_expression(root, outer);
    map.statement(root, outer_closure);

    let mut builder = CapturePlanBuilder::new(&map.functions);
    let unlocked = builder.try_materialize(&map.functions, &mut Oracle::new(Some(false))).await;

    assert_eq!(unlocked, [inner, outer]);
    assert_captures(&builder, inner, [(ancestor, MOVE), (local, MOVE)]);
    assert_captures(&builder, outer, [(ancestor, MOVE)]);
}

#[tokio::test]
async fn plans_wait_until_every_copy_answer_is_known() {
    let engine = rayc_qbice::create_minimal_engine().await;
    let mut map = TestMap::new(&engine);
    let root = map.functions.root_id();
    let binding = map.variable(root, "binding");
    let child = map.closure();

    let read = map.identifier(child, binding);
    map.statement(child, read);
    let closure = map.closure_expression(root, child);
    map.statement(root, closure);

    let mut builder = CapturePlanBuilder::new(&map.functions);
    let undecided = builder.try_materialize(&map.functions, &mut Oracle::new(None)).await;
    let decided = builder.try_materialize(&map.functions, &mut Oracle::new(Some(true))).await;

    assert_eq!(undecided, []);
    assert_eq!(decided, [child]);
    assert_captures(&builder, child, [(binding, READ)]);
}

#[tokio::test]
async fn forcing_a_plan_moves_values_not_known_to_be_copy() {
    let engine = rayc_qbice::create_minimal_engine().await;
    let mut map = TestMap::new(&engine);
    let root = map.functions.root_id();
    let binding = map.variable(root, "binding");
    let child = map.closure();

    let read = map.identifier(child, binding);
    map.statement(child, read);
    let closure = map.closure_expression(root, child);
    map.statement(root, closure);

    let mut builder = CapturePlanBuilder::new(&map.functions);
    let forced = builder.force_materialize(&map.functions, &mut Oracle::new(None)).await;

    assert_eq!(forced, [child]);
    assert_captures(&builder, child, [(binding, MOVE)]);
}

#[tokio::test]
async fn operation_handlers_share_a_plan_apart_from_the_handled_body() {
    let engine = rayc_qbice::create_minimal_engine().await;
    let mut map = TestMap::new(&engine);
    let root = map.functions.root_id();
    let in_body = map.variable(root, "in_body");
    let in_first = map.variable(root, "in_first");
    let in_second = map.variable(root, "in_second");

    let operations = [SymbolID::from_u128(1), SymbolID::from_u128(2)];
    let body = map.thunk();
    let [first, second] =
        operations.map(|id| map.operation_handler(TargetID::TEST.make_global(id)));
    for (function, binding) in [(body, in_body), (first, in_first), (second, in_second)] {
        let read = map.identifier(function, binding);
        map.statement(function, read);
    }

    let run_with = RunWith::new(
        TargetID::TEST.make_global(SymbolID::from_u128(0)),
        Subst::default(),
        body,
        operations.into_iter().zip([first, second]).collect(),
        map.effect().clone(),
    );
    let in_handlers = run_with
        .operation_handlers()
        .map(|handler| (if handler == first { in_first } else { in_second }, READ))
        .collect::<Vec<_>>();
    let run_with = map.expression(root, TypedExprKind::RunWith(run_with));
    map.statement(root, run_with);

    let mut builder = CapturePlanBuilder::new(&map.functions);
    builder.try_materialize(&map.functions, &mut Oracle::new(Some(true))).await;

    assert_captures(&builder, body, [(in_body, READ)]);
    assert_eq!(builder.plan_id(first), builder.plan_id(second));
    assert_ne!(builder.plan_id(first), builder.plan_id(body));
    for handler in [first, second] {
        assert_captures(&builder, handler, in_handlers.iter().copied());
    }
}

#[tokio::test]
async fn bindings_owned_by_the_current_function_are_not_captured() {
    let engine = rayc_qbice::create_minimal_engine().await;
    let mut map = TestMap::new(&engine);
    let root = map.functions.root_id();
    let child = map.closure();
    let local = map.variable(child, "local");
    let parameter = map.closure_parameter(child, "parameter");
    let local = map.identifier(child, local);
    let parameter = map.identifier(child, parameter);
    let tuple = map.expression(child, TypedExprKind::Tuple(Tuple::new(vec![local, parameter])));
    map.statement(child, tuple);
    let closure = map.closure_expression(root, child);
    map.statement(root, closure);

    let plans = materialize(&map, true).await;

    assert_captures(&plans, child, []);
    assert_eq!(plans.plan_id(root), None);
}

#[tokio::test]
async fn repeated_uses_keep_first_use_order_and_upgrade_mutability_in_place() {
    let engine = rayc_qbice::create_minimal_engine().await;
    let mut map = TestMap::new(&engine);
    let root = map.functions.root_id();
    let first = map.variable(root, "first");
    let second = map.variable(root, "second");
    let child = map.closure();

    let first_read = map.identifier(child, first);
    map.statement(child, first_read);
    let second_read = map.identifier(child, second);
    map.statement(child, second_read);
    let first_write = map.identifier(child, first);
    let value = map.expression(child, TypedExprKind::Literal(Literal::Numeric(1)));
    let assignment = map.expression(
        child,
        TypedExprKind::Binary(Binary::new(first_write, BinaryOp::Assign, value)),
    );
    map.statement(child, assignment);
    let closure = map.closure_expression(root, child);
    map.statement(root, closure);

    let plans = materialize(&map, true).await;
    assert_captures(&plans, child, [(first, WRITE), (second, READ)]);

    let capture = plans
        .capture_plan_of_function_id(child)
        .captures(&map.functions)
        .next()
        .expect("`first` is captured");
    assert_eq!(capture.binding_ty(), &map.ty);
    assert_eq!(capture.span(), *map.functions.get_name_binding(first).span());
}

#[tokio::test]
async fn address_modes_follow_projections_references_and_dereferences() {
    let engine = rayc_qbice::create_minimal_engine().await;
    let mut map = TestMap::new(&engine);
    let root = map.functions.root_id();
    let projected = map.variable(root, "projected");
    let referenced = map.variable(root, "referenced");
    let pointer = map.variable(root, "pointer");
    let child = map.closure();

    let projected_id = map.identifier(child, projected);
    let parenthesized = map.expression(child, TypedExprKind::Paren(Paren::new(projected_id)));
    let projection =
        map.expression(child, TypedExprKind::TupleIndex(TupleIndex::new(parenthesized, 0)));
    let value = map.expression(child, TypedExprKind::Literal(Literal::Numeric(1)));
    let projection_assignment = map
        .expression(child, TypedExprKind::Binary(Binary::new(projection, BinaryOp::Assign, value)));
    map.statement(child, projection_assignment);

    let referenced_id = map.identifier(child, referenced);
    let mutable_reference =
        map.expression(child, TypedExprKind::RefOf(RefOf::new(referenced_id, Mutability::Mutable)));
    map.statement(child, mutable_reference);

    let pointer_id = map.identifier(child, pointer);
    let dereference = map.expression(child, TypedExprKind::Deref(Deref::new(pointer_id)));
    let value = map.expression(child, TypedExprKind::Literal(Literal::Numeric(2)));
    let dereference_assignment = map.expression(
        child,
        TypedExprKind::Binary(Binary::new(dereference, BinaryOp::Assign, value)),
    );
    map.statement(child, dereference_assignment);
    let closure = map.closure_expression(root, child);
    map.statement(root, closure);

    let plans = materialize(&map, true).await;

    assert_captures(&plans, child, [(projected, WRITE), (referenced, WRITE), (pointer, READ)]);
}

#[tokio::test]
async fn nested_children_propagate_only_ancestor_captures_with_joined_mutability() {
    let engine = rayc_qbice::create_minimal_engine().await;
    let mut map = TestMap::new(&engine);
    let root = map.functions.root_id();
    let ancestor = map.variable(root, "ancestor");
    let outer = map.closure();
    let parent_local = map.variable(outer, "parent_local");
    let reader = map.closure();
    let writer = map.closure();

    let ancestor_read = map.identifier(reader, ancestor);
    map.statement(reader, ancestor_read);
    let parent_local_write = map.identifier(reader, parent_local);
    let value = map.expression(reader, TypedExprKind::Literal(Literal::Numeric(1)));
    let assignment = map.expression(
        reader,
        TypedExprKind::Binary(Binary::new(parent_local_write, BinaryOp::Assign, value)),
    );
    map.statement(reader, assignment);

    let ancestor_write = map.identifier(writer, ancestor);
    let value = map.expression(writer, TypedExprKind::Literal(Literal::Numeric(2)));
    let assignment = map.expression(
        writer,
        TypedExprKind::Binary(Binary::new(ancestor_write, BinaryOp::Assign, value)),
    );
    map.statement(writer, assignment);

    let reader_closure = map.closure_expression(outer, reader);
    map.statement(outer, reader_closure);
    let writer_closure = map.closure_expression(outer, writer);
    map.statement(outer, writer_closure);
    let outer_closure = map.closure_expression(root, outer);
    map.statement(root, outer_closure);

    let plans = materialize(&map, true).await;

    assert_captures(&plans, reader, [(ancestor, READ), (parent_local, WRITE)]);
    assert_captures(&plans, writer, [(ancestor, WRITE)]);
    assert_captures(&plans, outer, [(ancestor, WRITE)]);
}

#[tokio::test]
async fn moving_a_value_wins_over_borrowing_it() {
    // Input: a closure reads a non-`Copy` binding, then assigns to it.
    // Output: the read moves the binding, so it is captured by value, and the
    // assignment writes the closure's own copy.
    let engine = rayc_qbice::create_minimal_engine().await;
    let mut map = TestMap::new(&engine);
    let root = map.functions.root_id();
    let owned = map.variable(root, "owned");
    let child = map.closure();

    let read = map.identifier(child, owned);
    map.statement(child, read);
    let write = map.identifier(child, owned);
    let value = map.expression(child, TypedExprKind::Literal(Literal::Numeric(1)));
    let assignment =
        map.expression(child, TypedExprKind::Binary(Binary::new(write, BinaryOp::Assign, value)));
    map.statement(child, assignment);
    let closure = map.closure_expression(root, child);
    map.statement(root, closure);

    let plans = materialize(&map, false).await;

    assert_captures(&plans, child, [(owned, MOVE)]);
}

#[tokio::test]
async fn explicit_move_captures_a_copy_value_by_value() {
    // Input: a closure applies `move` to a `Copy` binding.
    // Output: the binding is moved into the closure rather than borrowed.
    let engine = rayc_qbice::create_minimal_engine().await;
    let mut map = TestMap::new(&engine);
    let root = map.functions.root_id();
    let copied = map.variable(root, "copied");
    let child = map.closure();

    let operand = map.identifier(child, copied);
    let moved = map.expression(child, TypedExprKind::Move(Move::new(operand)));
    map.statement(child, moved);
    let closure = map.closure_expression(root, child);
    map.statement(root, closure);

    let plans = materialize(&map, true).await;

    assert_captures(&plans, child, [(copied, CaptureMode::Value(LoadKind::Move))]);
}
