use std::{collections::HashMap, sync::Arc};

use qbice::storage::intern::Interned;
use rayc_qbice::{Engine, InMemoryFactory, PrecomputedExecutor, TrackedEngine};
use rayc_symbol::{GlobalSymbolID, SymbolID};
use rayc_target::TargetID;
use rayc_type::{
    constraint::outlives::OutlivesConstraints,
    subst::{Subst, Substitutable},
    ty::{
        Integer, Mutability, Primitive, Ty, TyKind, args::Args, inference::Inference,
        lifetime::Lifetime,
    },
    variance::Variance,
    where_clause::OutlivesPredicate,
};

use super::{Solver, TyRelate};
use crate::ty_relate::{DerivationRule, DerivedConstraint, Entailment, Error, Step};

/// Takes one step towards solving `relate`, returning the step and the
/// outlives constraints it requires.
async fn entail(
    solver: &mut Solver,
    relate: &TyRelate,
) -> Result<(Step, OutlivesConstraints), Error> {
    solver.entail_ty_relate(relate).await.map(Entailment::into_parts)
}

/// Takes one step towards solving `relate`, which requires no outlives
/// constraint, returning the step.
async fn entail_step(solver: &mut Solver, relate: &TyRelate) -> Result<Step, Error> {
    let (step, outlives) = entail(solver, relate).await?;
    assert!(outlives.is_empty(), "the step should require no outlives constraint");
    Ok(step)
}

/// Creates an engine that knows `members` as associated types of kind
/// `Star`.
async fn engine_with_associated_types(
    members: impl IntoIterator<Item = GlobalSymbolID>,
) -> TrackedEngine {
    let mut engine = Engine::new_with(
        qbice::serialize::Plugin::default(),
        InMemoryFactory,
        qbice::stable_hash::SeededStableHasherBuilder::new(0),
    )
    .await
    .unwrap();
    engine.register_executor(Arc::new(PrecomputedExecutor::new(
        members
            .into_iter()
            .map(|symbol_id| (rayc_type::associated_type_kind::Key { symbol_id }, TyKind::Star))
            .collect::<HashMap<_, _>>(),
    )));
    Arc::new(engine).tracked().await
}

// input: ?dict = Instance[int32]
// premise: ?dict has kind Instance; equality may put it on either side
// output: exactly ?dict := Instance[int32]
#[tokio::test]
async fn instance_inference_binds_to_concrete_instance() {
    let engine = rayc_qbice::create_minimal_engine().await;
    let symbol = TargetID::TEST.make_global(SymbolID::from_u128(1));
    let instance = Ty::new_instance(
        symbol,
        Args::new([Ty::new_primitive(Primitive::Integer(Integer::Int32), &engine)], &engine),
        &engine,
    );
    for reverse in [false, true] {
        let mut solver = Solver::without_givens(engine.clone()).await;
        let inference = solver.new_inference(TyKind::Instance);
        let variable = engine.intern(Ty::Inference(inference));
        let (left, right) =
            if reverse { (instance.clone(), variable) } else { (variable, instance.clone()) };
        assert_eq!(
            entail_step(&mut solver, &TyRelate::new_invariant(left, right)).await,
            Ok(Step::Subst(Subst::new_singleton(inference, instance.clone())))
        );
    }
}

// input: ?k = Error(k)
// premise: ?k is unconstrained and k is Star, Instance, or EffectRow
// output: exactly ?k := Error(k)
#[tokio::test]
async fn inference_binds_to_error_of_its_kind() {
    let engine = rayc_qbice::create_minimal_engine().await;
    for kind in [TyKind::Star, TyKind::Instance, TyKind::EffectRow] {
        let mut solver = Solver::without_givens(engine.clone()).await;
        let inference = solver.new_inference(kind);
        let variable = engine.intern(Ty::Inference(inference));
        let error = Ty::new_error(kind, &engine);
        assert_eq!(
            entail_step(&mut solver, &TyRelate::new_invariant(variable, error.clone())).await,
            Ok(Step::Subst(Subst::new_singleton(inference, error)))
        );
    }
}

// input: ?i = this, this = this, this = another trait's self, this = I
// premise: self is a rigid instance binder, in either equality direction
// output: inference binds to self; only identical self binders compare equal
#[tokio::test]
async fn self_instance_is_rigid_but_can_be_an_inference_solution() {
    use rayc_type::ty::self_instance::SelfInstance;
    let engine = rayc_qbice::create_minimal_engine().await;
    let id = |n| TargetID::TEST.make_global(SymbolID::from_u128(n));
    let this = engine.intern(Ty::SelfInstance(SelfInstance::new(id(1))));
    for reverse in [false, true] {
        let mut solver = Solver::without_givens(engine.clone()).await;
        let inference = solver.new_inference(TyKind::Instance);
        let cases = [
            (
                engine.intern(Ty::Inference(inference)),
                Ok(Step::Subst(Subst::new_singleton(inference, this.clone()))),
            ),
            (this.clone(), Ok(Step::Derived(Vec::new()))),
            (engine.intern(Ty::SelfInstance(SelfInstance::new(id(2)))), Err(Error::Conflicted)),
            (Ty::new_instance(id(3), Args::new([], &engine), &engine), Err(Error::Conflicted)),
        ];
        for (other, expected) in cases {
            let (left, right) = if reverse { (other, this.clone()) } else { (this.clone(), other) };
            assert_eq!(
                entail_step(&mut solver, &TyRelate::new_invariant(left, right)).await,
                expected
            );
        }
    }
}

// input: this.Item[int32] = this.Item[bool]
// premise: Item is an opaque associated type with no given
// output: NoProgress, without relating the distinct arguments
#[tokio::test]
async fn associated_types_are_not_structurally_decomposed() {
    use rayc_type::ty::self_instance::SelfInstance;

    let id = |n| TargetID::TEST.make_global(SymbolID::from_u128(n));
    let engine = engine_with_associated_types([id(2)]).await;
    let this = engine.intern(Ty::SelfInstance(SelfInstance::new(id(1))));
    let item = async |argument| {
        Ty::new_instance_associated(id(2), this.clone(), [argument], &engine).await
    };
    let int_item = item(Ty::new_primitive(Primitive::Integer(Integer::Int32), &engine)).await;
    let bool_item = item(Ty::new_primitive(Primitive::Bool, &engine)).await;
    let mut solver = Solver::without_givens(engine.clone()).await;

    let step = entail_step(&mut solver, &TyRelate::new_invariant(int_item, bool_item)).await;

    assert_eq!(step, Ok(Step::NoProgress));
}

// input: this.Item[int32] = this.Item[int32]
// premise: Item is an opaque associated type with no given
// output: the syntactically identical constraint is discharged
#[tokio::test]
async fn syntactically_identical_associated_types_are_discharged() {
    use rayc_type::ty::self_instance::SelfInstance;

    let id = |n| TargetID::TEST.make_global(SymbolID::from_u128(n));
    let engine = engine_with_associated_types([id(2)]).await;
    let this = engine.intern(Ty::SelfInstance(SelfInstance::new(id(1))));
    let int32 = Ty::new_primitive(Primitive::Integer(Integer::Int32), &engine);
    let element = Ty::new_instance_associated(id(2), this, [int32], &engine).await;
    let mut solver = Solver::without_givens(engine.clone()).await;

    let step = entail_step(&mut solver, &TyRelate::new_invariant(element.clone(), element)).await;

    assert_eq!(step, Ok(Step::Derived(Vec::new())));
}

fn region(index: u64, engine: &TrackedEngine) -> Interned<Ty> {
    Ty::new_lifetime(Lifetime::Region(rayc_arena::ID::new(index)), engine)
}

fn outlives_of(lesser: &Interned<Ty>, greater: &Interned<Ty>) -> OutlivesPredicate {
    OutlivesPredicate::new(lesser.clone(), greater.clone())
}

fn constraints<const N: usize>(constraints: [OutlivesPredicate; N]) -> OutlivesConstraints {
    constraints.into_iter().collect()
}

/// Solves `constraint` to completion, returning the substitution and every
/// outlives constraint produced along the way.
async fn solve_with_outlives(
    solver: &mut Solver,
    constraint: TyRelate,
    engine: &TrackedEngine,
) -> Result<(Subst, OutlivesConstraints), Error> {
    let mut pending = vec![constraint];
    let mut subst = Subst::new_empty();
    let mut outlives = OutlivesConstraints::new();

    while let Some(constraint) = pending.pop() {
        let constraint = constraint.apply_subst_or_clone(&subst, engine).await;
        let (step, new_outlives) = entail(solver, &constraint).await?;
        outlives = outlives.union(new_outlives);
        match step {
            Step::Subst(new_subst) => subst.compose(&new_subst, engine).await,
            Step::Generalized { subst: new_subst, derived } => {
                subst.compose(&new_subst, engine).await;
                pending.extend(derived.into_iter().map(|x| x.ty_relate));
            }
            Step::Derived(derived) => pending.extend(derived.into_iter().map(|x| x.ty_relate)),
            Step::NoProgress => panic!("the relation should make progress"),
        }
    }

    Ok((subst, outlives))
}

// input: '?0 R '?1 for each variance R
// premise: the solver keeps outlives constraints
// output: covariant '?0: '?1, contravariant '?1: '?0, invariant both,
//         bivariant nothing; no substitution in any case
#[tokio::test]
async fn lifetimes_relate_by_outlives_constraints_following_the_variance() {
    let engine = rayc_qbice::create_minimal_engine().await;
    let (a, b) = (region(0, &engine), region(1, &engine));
    for (variance, expected) in [
        (Variance::Covariant, constraints([outlives_of(&a, &b)])),
        (Variance::Contravariant, constraints([outlives_of(&b, &a)])),
        (Variance::Invariant, constraints([outlives_of(&a, &b), outlives_of(&b, &a)])),
        (Variance::Bivariant, OutlivesConstraints::new()),
    ] {
        let mut solver = Solver::without_givens(engine.clone()).await;
        let step = entail(&mut solver, &TyRelate::new(a.clone(), b.clone(), variance)).await;

        assert_eq!(step, Ok((Step::Derived(Vec::new()), expected)));
    }
}

// input: '_ = '?0, 'static = '?0, '?0 = '?0
// premise: the solver keeps outlives constraints
// output: only '?0: 'static; erased lifetimes and constraints that always hold
//         are left out
#[tokio::test]
async fn outlives_constraints_that_always_hold_are_left_out() {
    let engine = rayc_qbice::create_minimal_engine().await;
    let a = region(0, &engine);
    let erased = Ty::new_lifetime(Lifetime::Erased, &engine);
    let static_ = Ty::new_lifetime(Lifetime::Static, &engine);
    let mut solver = Solver::without_givens(engine.clone()).await;

    let erased_step = entail(&mut solver, &TyRelate::new_invariant(erased, a.clone())).await;
    let static_step =
        entail(&mut solver, &TyRelate::new_invariant(static_.clone(), a.clone())).await;

    assert_eq!(erased_step, Ok((Step::Derived(Vec::new()), OutlivesConstraints::new())));
    assert_eq!(
        static_step,
        Ok((Step::Derived(Vec::new()), constraints([outlives_of(&a, &static_)])))
    );
}

// input: &'?0 mut &'?1 int32 <: &'?2 mut &'?3 int32
// premise: a mutable reference is covariant in its lifetime and invariant in
//          its pointee
// output: '?0: '?2, '?1: '?3, '?3: '?1
#[tokio::test]
async fn mutable_reference_relates_its_pointee_invariantly() {
    let engine = rayc_qbice::create_minimal_engine().await;
    let int32 = Ty::new_primitive(Primitive::Integer(Integer::Int32), &engine);
    let r = |outer, inner| {
        let pointee = Ty::new_reference(
            region(inner, &engine),
            int32.clone(),
            Mutability::Immutable,
            &engine,
        );
        Ty::new_reference(region(outer, &engine), pointee, Mutability::Mutable, &engine)
    };
    let mut solver = Solver::without_givens(engine.clone()).await;

    let (subst, outlives) = solve_with_outlives(
        &mut solver,
        TyRelate::new(r(0, 1), r(2, 3), Variance::Covariant),
        &engine,
    )
    .await
    .unwrap();

    let (r0, r1, r2, r3) =
        (region(0, &engine), region(1, &engine), region(2, &engine), region(3, &engine));
    assert!(subst.is_empty());
    assert_eq!(
        outlives,
        constraints([outlives_of(&r0, &r2), outlives_of(&r1, &r3), outlives_of(&r3, &r1)])
    );
}

// input: ?t <: (&'?0 int32, ?u)
// premise: ?t and ?u are unconstrained type inference variables
// output: ?t := (&?'l int32, ?v) for a fresh lifetime ?'l and a fresh ?v,
//         then (&?'l int32, ?v) <: (&'?0 int32, ?u)
#[tokio::test]
async fn covariant_binding_generalizes_the_other_side() {
    let engine = rayc_qbice::create_minimal_engine().await;
    let mut solver = Solver::without_givens(engine.clone()).await;
    let t = solver.new_inference(TyKind::Star);
    let u = engine.intern(Ty::Inference(solver.new_inference(TyKind::Star)));
    let int32 = Ty::new_primitive(Primitive::Integer(Integer::Int32), &engine);
    let reference =
        |lifetime| Ty::new_reference(lifetime, int32.clone(), Mutability::Immutable, &engine);
    let tuple = |first, second| Ty::new_tuple(engine.intern_unsized([first, second]), &engine);
    let target = tuple(reference(region(0, &engine)), u);

    let step = entail_step(
        &mut solver,
        &TyRelate::new(engine.intern(Ty::Inference(t)), target.clone(), Variance::Covariant),
    )
    .await;

    let l = engine.intern(Ty::Inference(Inference::new(TyKind::Lifetime, 2)));
    let v = engine.intern(Ty::Inference(Inference::new(TyKind::Star, 3)));
    let generalized = tuple(reference(l), v);
    assert_eq!(
        step,
        Ok(Step::Generalized {
            subst: Subst::new_singleton(t, generalized.clone()),
            derived: vec![DerivedConstraint::new(
                DerivationRule::Generalization,
                TyRelate::new(generalized, target, Variance::Covariant),
            )],
        })
    );
}

// input: ?t = (&'?0 int32, ?u)
// premise: ?t and ?u are unconstrained type inference variables
// output: ?t := (&'?0 int32, ?u), without generalization
#[tokio::test]
async fn invariant_binding_does_not_generalize() {
    let engine = rayc_qbice::create_minimal_engine().await;
    let mut solver = Solver::without_givens(engine.clone()).await;
    let t = solver.new_inference(TyKind::Star);
    let u = engine.intern(Ty::Inference(solver.new_inference(TyKind::Star)));
    let int32 = Ty::new_primitive(Primitive::Integer(Integer::Int32), &engine);
    let reference = Ty::new_reference(region(0, &engine), int32, Mutability::Immutable, &engine);
    let target = Ty::new_tuple(engine.intern_unsized([reference, u]), &engine);

    let step = entail_step(
        &mut solver,
        &TyRelate::new_invariant(engine.intern(Ty::Inference(t)), target.clone()),
    )
    .await;

    assert_eq!(step, Ok(Step::Subst(Subst::new_singleton(t, target))));
}

// input: ?t <: (?t,)
// premise: ?t is a type inference variable
// output: OccursCheckFailed, from generalization
#[tokio::test]
async fn generalization_runs_the_occurs_check() {
    let engine = rayc_qbice::create_minimal_engine().await;
    let mut solver = Solver::without_givens(engine.clone()).await;
    let t = engine.intern(Ty::Inference(solver.new_inference(TyKind::Star)));
    let tuple = Ty::new_tuple(engine.intern_unsized([t.clone()]), &engine);

    let step = entail_step(&mut solver, &TyRelate::new(t, tuple, Variance::Covariant)).await;

    assert_eq!(step, Err(Error::OccursCheckFailed));
}

// input: this.Out['?0] <: this.Out['?1]
// premise: no given reduces this.Out
// output: '?0 = '?1 is derived, since projection arguments are invariant
#[tokio::test]
async fn rigid_projections_differing_in_lifetimes_relate_them_invariantly() {
    use rayc_type::ty::self_instance::SelfInstance;

    let id = |n| TargetID::TEST.make_global(SymbolID::from_u128(n));
    let engine = engine_with_associated_types([id(2)]).await;
    let this = engine.intern(Ty::SelfInstance(SelfInstance::new(id(1))));
    let (a, b) = (region(0, &engine), region(1, &engine));
    let out = async |lifetime: &Interned<Ty>| {
        Ty::new_instance_associated(id(2), this.clone(), [lifetime.clone()], &engine).await
    };
    let mut solver = Solver::without_givens(engine.clone()).await;

    let step =
        entail_step(&mut solver, &TyRelate::new(out(&a).await, out(&b).await, Variance::Covariant))
            .await;

    assert_eq!(
        step,
        Ok(Step::Derived(vec![DerivedConstraint::new_type_application_matching(
            a,
            b,
            Variance::Invariant
        )]))
    );
}

// input: ?'l = '?0, then ?'l <: '?0
// premise: ?'l is a lifetime inference variable
// output: the invariant relation binds ?'l := '?0; the covariant one only
//         derives ?'l: '?0
#[tokio::test]
async fn lifetime_inference_is_bound_only_invariantly() {
    let engine = rayc_qbice::create_minimal_engine().await;
    let mut solver = Solver::without_givens(engine.clone()).await;
    let var = solver.new_inference(TyKind::Lifetime);
    let var_ty = engine.intern(Ty::Inference(var));
    let a = region(0, &engine);

    let invariant = entail(&mut solver, &TyRelate::new_invariant(var_ty.clone(), a.clone())).await;
    let covariant =
        entail(&mut solver, &TyRelate::new(var_ty.clone(), a.clone(), Variance::Covariant)).await;

    assert_eq!(
        invariant,
        Ok((Step::Subst(Subst::new_singleton(var, a.clone())), OutlivesConstraints::new()))
    );
    assert_eq!(covariant, Ok((Step::Derived(Vec::new()), constraints([outlives_of(&var_ty, &a)]))));
}

// input: ?t <: ?u, then ?t <: ?n
// premise: ?t and ?u are unconstrained; ?n is a numeric literal
// output: ?t <: ?u waits for a binding; ?t <: ?n unifies the variables, since
//         ?n can only stand for a primitive type without lifetimes
#[tokio::test]
async fn subtyping_between_variables_waits_unless_one_is_lifetime_free() {
    use rayc_type::ty::InferenceConstraint;

    let engine = rayc_qbice::create_minimal_engine().await;
    let mut solver = Solver::without_givens(engine.clone()).await;
    let t = solver.new_inference(TyKind::Star);
    let u = solver.new_inference(TyKind::Star);
    let n = solver.new_inference_with_constraint(TyKind::Star, InferenceConstraint::Numeric);
    let [t_ty, u_ty, n_ty] = [t, u, n].map(|var| engine.intern(Ty::Inference(var)));

    let waiting =
        entail_step(&mut solver, &TyRelate::new(t_ty.clone(), u_ty, Variance::Covariant)).await;
    let unified =
        entail_step(&mut solver, &TyRelate::new(t_ty, n_ty.clone(), Variance::Covariant)).await;

    assert_eq!(waiting, Ok(Step::NoProgress));
    let common = engine.intern(Ty::Inference(Inference::new_with_constraint(
        TyKind::Star,
        InferenceConstraint::Numeric,
        3,
    )));
    assert_eq!(unified, Ok(Step::Subst([(t, common.clone()), (n, common)].into_iter().collect())));
}
