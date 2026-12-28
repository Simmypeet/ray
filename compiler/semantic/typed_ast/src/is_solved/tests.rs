use qbice::storage::intern::Interned;
use rayc_symbol::SymbolID;
use rayc_target::TargetID;
use rayc_type::{
    subst::Subst,
    ty::{Ty, TyKind, inference::Inference},
};

use crate::{
    capture_plan::tests::TestMap,
    typed_expr::{TypedExprKind, literal::Literal, run_with::RunWith},
};

fn inference(kind: TyKind) -> Interned<Ty> {
    Interned::new_duplicating(Ty::Inference(Inference::new(kind, 0)))
}

#[tokio::test]
async fn only_non_lifetime_inference_in_the_function_itself_counts() {
    let engine = rayc_qbice::create_minimal_engine().await;
    let mut map = TestMap::new(&engine);
    let root = map.functions.root_id();
    let child = map.closure();

    let literal = TypedExprKind::Literal(Literal::Bool(true));
    map.expression_of_type(root, literal.clone(), inference(TyKind::Lifetime));
    map.expression_of_type(child, literal, inference(TyKind::Star));

    assert!(map.functions.is_function_solved(root));
    assert!(!map.functions.is_function_solved(child));
}

#[tokio::test]
async fn types_stored_inside_an_expression_count() {
    let engine = rayc_qbice::create_minimal_engine().await;
    let mut map = TestMap::new(&engine);
    let root = map.functions.root_id();
    let body = map.thunk();

    let run_with = RunWith::new(
        TargetID::TEST.make_global(SymbolID::from_u128(0)),
        Subst::default(),
        body,
        std::iter::empty().collect(),
        inference(TyKind::EffectRow),
    );
    let unit = Ty::new_tuple(engine.intern_unsized([]), &engine);
    map.expression_of_type(root, TypedExprKind::RunWith(run_with), unit);

    assert!(!map.functions.is_function_solved(root));
}
