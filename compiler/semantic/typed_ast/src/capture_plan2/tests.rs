use qbice::storage::intern::Interned;
use rayc_hash::FxHashMap;
use rayc_symbol::SymbolID;
use rayc_target::TargetID;
use rayc_type::{
    capture::{CaptureMode, LoadKind},
    subst::Subst,
    ty::{Mutability, Ty, TyKind, inference::Inference},
};

use super::{CapturePlanBuilder, CopyOracle};
use crate::{
    capture_plan::tests::TestMap,
    name_binding::NameBindingID,
    typed_expr::{
        TypedExprKind,
        binary::{Binary, BinaryOp},
        run_with::RunWith,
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

fn assert_captures(
    builder: &CapturePlanBuilder,
    function: TypedFunctionID,
    expected: impl IntoIterator<Item = (NameBindingID, CaptureMode)>,
) {
    let plan = builder.capture_plan_of_function_id(function);
    let captures = plan.captures.iter().copied().collect::<FxHashMap<_, _>>();
    assert_eq!(captures, expected.into_iter().collect());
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
    let run_with = map.expression(root, TypedExprKind::RunWith(run_with));
    map.statement(root, run_with);

    let mut builder = CapturePlanBuilder::new(&map.functions);
    builder.try_materialize(&map.functions, &mut Oracle::new(Some(true))).await;

    assert_captures(&builder, body, [(in_body, READ)]);
    assert_eq!(builder.plan_id(first), builder.plan_id(second));
    assert_ne!(builder.plan_id(first), builder.plan_id(body));
    for handler in [first, second] {
        assert_captures(&builder, handler, [(in_first, READ), (in_second, READ)]);
    }
}
