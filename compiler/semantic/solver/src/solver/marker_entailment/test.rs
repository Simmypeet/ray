use std::{collections::HashMap, sync::Arc};

use qbice::storage::intern::Interned;
use rayc_qbice::{Engine, InMemoryFactory, PrecomputedExecutor, TrackedEngine};
use rayc_semantic_element::all_marker_implementations::AllMarkerImplementations;
use rayc_symbol::{
    GlobalSymbolID, SymbolID,
    core_item::{CoreItem, CoreRegistry, RegistryKey},
};
use rayc_target::TargetID;
use rayc_type::{
    constraint::outlives::OutlivesConstraints,
    ty::{InferenceConstraint, Integer, Mutability, Primitive, Ty, TyKind},
    where_clause::{MarkerPredicate, PredicateKind},
};

use super::{MarkerEntailment, MarkerFailure};
use crate::Solver;

/// Creates an engine where `Copy` has no explicit implementation, returning
/// it with the marker and a site.
async fn copy_fixture() -> (TrackedEngine, GlobalSymbolID, GlobalSymbolID) {
    let mut engine = Engine::new_with(
        qbice::serialize::Plugin::default(),
        InMemoryFactory,
        qbice::stable_hash::SeededStableHasherBuilder::new(0),
    )
    .await
    .unwrap();
    let copy = TargetID::TEST.make_global(SymbolID::from_u128(1));
    let site = TargetID::TEST.make_global(SymbolID::from_u128(2));

    engine.register_executor(Arc::new(PrecomputedExecutor::new(HashMap::from([(
        RegistryKey,
        engine.intern(CoreRegistry::new([(CoreItem::Copy, copy)])),
    )]))));
    engine.register_executor(Arc::new(PrecomputedExecutor::new(HashMap::from([(
        AllMarkerImplementations { marker_id: copy, target_id: TargetID::TEST },
        engine.intern_unsized([]),
    )]))));

    (Arc::new(engine).tracked().await, copy, site)
}

fn int32(engine: &TrackedEngine) -> Interned<Ty> {
    Ty::new_primitive(Primitive::Integer(Integer::Int32), engine)
}

fn infer(solver: &mut Solver, constraint: InferenceConstraint) -> Interned<Ty> {
    let inference = solver.new_inference_with_constraint(TyKind::Star, constraint);
    solver.engine().intern(Ty::Inference(inference))
}

// input: (int32, ?a): Copy
// premise: {}
// output: Deferred
#[tokio::test]
async fn unbound_component_defers_the_goal() {
    let (engine, copy, site) = copy_fixture().await;
    let mut solver = Solver::with_givens(engine.clone(), site, []).await;
    let a = infer(&mut solver, InferenceConstraint::Any);
    let tuple = Ty::new_tuple(engine.intern_unsized([int32(&engine), a]), &engine);

    assert_eq!(
        solver.entails_marker_predicate(MarkerPredicate::new(copy, tuple)).await,
        MarkerEntailment::Deferred
    );
}

// input: (*?a, ?b): Copy
// premise: no rule makes a pointer `Copy`, whatever it points to
// output: Fails
#[tokio::test]
async fn definite_failure_wins_over_an_unbound_component() {
    let (engine, copy, site) = copy_fixture().await;
    let mut solver = Solver::with_givens(engine.clone(), site, []).await;
    let a = infer(&mut solver, InferenceConstraint::Any);
    let b = infer(&mut solver, InferenceConstraint::Any);
    let pointer = Ty::new_pointer(a, Mutability::Immutable, &engine);
    let tuple = Ty::new_tuple(engine.intern_unsized([pointer, b]), &engine);

    assert_eq!(
        solver.entails_marker_predicate(MarkerPredicate::new(copy, tuple)).await,
        MarkerEntailment::Fails(MarkerFailure::unexplained())
    );
}

// input: (int32, ?n): Copy
// premise: ?n is numeric
// output: Holds, {}
#[tokio::test]
async fn numeric_inference_is_copy() {
    let (engine, copy, site) = copy_fixture().await;
    let mut solver = Solver::with_givens(engine.clone(), site, []).await;
    let n = infer(&mut solver, InferenceConstraint::Numeric);
    let tuple = Ty::new_tuple(engine.intern_unsized([int32(&engine), n]), &engine);

    assert_eq!(
        solver.entails_marker_predicate(MarkerPredicate::new(copy, tuple)).await,
        MarkerEntailment::Holds(OutlivesConstraints::new())
    );
}

// input: *?a: Copy
// premise: *int32: Copy
// output: Deferred
#[tokio::test]
async fn given_that_may_match_defers_the_goal() {
    let (engine, copy, site) = copy_fixture().await;
    let given = Ty::new_pointer(int32(&engine), Mutability::Immutable, &engine);
    let given = PredicateKind::Marker(MarkerPredicate::new(copy, given));
    let mut solver = Solver::with_givens(engine.clone(), site, [given]).await;
    let a = infer(&mut solver, InferenceConstraint::Any);
    let pointer = Ty::new_pointer(a, Mutability::Immutable, &engine);

    assert_eq!(
        solver.entails_marker_predicate(MarkerPredicate::new(copy, pointer)).await,
        MarkerEntailment::Deferred
    );
}

// input: *mut ?a: Copy
// premise: *int32: Copy
// output: Fails
#[tokio::test]
async fn given_that_never_matches_does_not_defer_the_goal() {
    let (engine, copy, site) = copy_fixture().await;
    let given = Ty::new_pointer(int32(&engine), Mutability::Immutable, &engine);
    let given = PredicateKind::Marker(MarkerPredicate::new(copy, given));
    let mut solver = Solver::with_givens(engine.clone(), site, [given]).await;
    let a = infer(&mut solver, InferenceConstraint::Any);
    let pointer = Ty::new_pointer(a, Mutability::Mutable, &engine);

    assert_eq!(
        solver.entails_marker_predicate(MarkerPredicate::new(copy, pointer)).await,
        MarkerEntailment::Fails(MarkerFailure::unexplained())
    );
}
