use std::{collections::HashMap, sync::Arc};

use qbice::storage::intern::Interned;
use rayc_lexical::tree::{OffsetMode, RelativeLocation, RelativeSpan};
use rayc_qbice::{Engine, InMemoryFactory, PrecomputedExecutor, TrackedEngine};
use rayc_symbol::{GlobalSymbolID, SymbolID};
use rayc_target::TargetID;

use super::{Base, EffectAtom, EffectRow2, LabelOrType};
use crate::{
    fold::TyFoldable,
    poly_var::{GlobalPolyVarID, PolyVar, PolyVarMap},
    refined::{LifetimeErasable, Refined},
    subst::{Subst, Substitutable},
    ty::{
        Integer, Mutability, Primitive, Ty, TyKind, args::Args, effect_row::EffectLabel,
        inference::Inference, lifetime::Lifetime,
    },
};

/// The polymorphic variables every test can refer to.
pub(super) struct Fixture {
    /// A type variable `a`.
    pub(super) a: GlobalPolyVarID,
    /// A type variable `b`.
    pub(super) b: GlobalPolyVarID,
    /// An effect row variable `r`.
    pub(super) r: GlobalPolyVarID,
    /// An effect row variable `s`.
    pub(super) s: GlobalPolyVarID,
}

/// Creates an engine whose single owner declares `a`, `b`, `r`, and `s`, so
/// that their kinds can be queried.
pub(super) async fn fixture() -> (TrackedEngine, Fixture) {
    let mut engine = Engine::new_with(
        qbice::serialize::Plugin::default(),
        InMemoryFactory,
        qbice::stable_hash::SeededStableHasherBuilder::new(0),
    )
    .await
    .unwrap();
    let owner = TargetID::TEST.make_global(SymbolID::from_u128(0));
    let location = RelativeLocation {
        offset: 0,
        mode: OffsetMode::Start,
        relative_to: rayc_arena::ID::new(0),
    };
    let span = RelativeSpan {
        start: location,
        end: location,
        source_id: TargetID::TEST.make_global(rayc_source_file::LocalSourceID::new(0, 0)),
    };
    let mut poly_vars = PolyVarMap::new();
    let a = poly_vars.insert(PolyVar::new_type(engine.intern_unsized("a"), span)).id();
    let b = poly_vars.insert(PolyVar::new_type(engine.intern_unsized("b"), span)).id();
    let r = poly_vars.insert(PolyVar::new_effect2(engine.intern_unsized("r"), span)).id();
    let s = poly_vars.insert(PolyVar::new_effect2(engine.intern_unsized("s"), span)).id();
    engine.register_executor(Arc::new(PrecomputedExecutor::new(HashMap::from([(
        crate::poly_var::Key { symbol_id: owner },
        engine.intern(poly_vars),
    )]))));

    (Arc::new(engine).tracked().await, Fixture {
        a: GlobalPolyVarID::new(owner, a),
        b: GlobalPolyVarID::new(owner, b),
        r: GlobalPolyVarID::new(owner, r),
        s: GlobalPolyVarID::new(owner, s),
    })
}

fn effect_id(id: u128) -> GlobalSymbolID { TargetID::TEST.make_global(SymbolID::from_u128(id)) }

/// The label of effect `id` applied to `args`.
pub(super) fn label(
    id: u128,
    args: impl IntoIterator<Item = Interned<Ty>>,
    engine: &TrackedEngine,
) -> EffectLabel {
    EffectLabel::new(effect_id(id), Args::new(args, engine))
}

pub(super) fn int32(engine: &TrackedEngine) -> Interned<Ty> {
    Ty::new_primitive(Primitive::Integer(Integer::Int32), engine)
}

fn int32_ref(lifetime: Lifetime, engine: &TrackedEngine) -> Interned<Ty> {
    Ty::new_reference(
        Ty::new_lifetime(lifetime, engine),
        int32(engine),
        Mutability::Immutable,
        engine,
    )
}

pub(super) fn poly(id: GlobalPolyVarID, engine: &TrackedEngine) -> Interned<Ty> {
    Ty::new_poly_var(id, engine)
}

/// Builds a row through the smart constructor.
pub(super) async fn row(
    entries: impl IntoIterator<Item = (LabelOrType, Vec<EffectLabel>)>,
    engine: &TrackedEngine,
) -> Interned<Ty> {
    let mut erased = Vec::new();
    for (entry, excluded) in entries {
        let mut erased_excluded = Vec::with_capacity(excluded.len());
        for label in excluded {
            erased_excluded.push(Refined::new(label).erase_lifetimes(engine).await);
        }
        erased.push((entry, erased_excluded));
    }

    EffectRow2::new_effect_row(erased, engine).await
}

/// Normalizes `(source, excluded)` pairs into a multiset representation, so
/// comparisons ignore entry and exclusion order but still see duplicates.
fn normalized(
    entries: impl IntoIterator<Item = (Base, Vec<EffectLabel>)>,
) -> Vec<(Base, Vec<EffectLabel>)> {
    let mut entries = entries
        .into_iter()
        .map(|(source, mut excluded)| {
            excluded.sort();
            (source, excluded)
        })
        .collect::<Vec<_>>();
    entries.sort();
    entries
}

/// The entries of a constructed row as `(source, excluded)` pairs,
/// independent of the row's internal order.
fn entries_of(ty: &Interned<Ty>) -> Vec<(Base, Vec<EffectLabel>)> {
    let Ty::EffectRow2(row) = &**ty else {
        panic!("expected an effect row, found {ty:?}");
    };
    normalized(
        row.terms()
            .map(|(base, labels)| (base.clone(), labels.iter().map(|l| (**l).clone()).collect())),
    )
}

/// Asserts that `ty` is a row holding exactly `expected`, in any order.
#[track_caller]
fn assert_entries(ty: &Interned<Ty>, expected: impl IntoIterator<Item = (Base, Vec<EffectLabel>)>) {
    assert_eq!(entries_of(ty), normalized(expected));
}

pub(super) fn atom(ty: Interned<Ty>) -> Base { Base::Atom(EffectAtom(ty)) }

/// A fold to apply to a row.
enum Folding<'a> {
    Subst(&'a Subst),
    EraseLifetimes,
}

impl Folding<'_> {
    async fn apply<T: TyFoldable + Clone>(&self, value: &T, engine: &TrackedEngine) -> T {
        match self {
            Self::Subst(subst) => value.apply_subst_or_clone(subst, engine).await,
            Self::EraseLifetimes => {
                LifetimeErasable::erase_lifetime(value, engine).await.into_inner()
            }
        }
    }
}

/// Folds `ty` and asserts that the result is the row rebuilt from scratch out
/// of its folded terms, which is what the incremental fold must agree with.
async fn folded(ty: &Interned<Ty>, folding: Folding<'_>, engine: &TrackedEngine) -> Interned<Ty> {
    let Ty::EffectRow2(effect_row) = &**ty else {
        panic!("expected an effect row, found {ty:?}");
    };

    let mut terms = Vec::new();
    for (base, labels) in effect_row.terms() {
        let entry = match folding.apply(base, engine).await {
            Base::Label(label) => LabelOrType::Label(label),
            Base::Atom(atom) => LabelOrType::Type(atom.into_ty()),
        };

        let mut excluded = Vec::new();
        for label in labels {
            excluded.push(folding.apply(&**label, engine).await);
        }

        terms.push((entry, excluded));
    }

    let result = folding.apply(ty, engine).await;
    assert_eq!(result, row(terms, engine).await, "the fold disagrees with a rebuild");
    result
}

// input: {}
// premise: {}
// output: the empty row {}
#[tokio::test]
async fn empty_input_constructs_the_empty_row() {
    let (engine, _) = fixture().await;

    let result = row([], &engine).await;

    assert_entries(&result, []);
}

// input: {r}
// premise: r is an effect row variable
// output: r itself, not a row wrapping it
#[tokio::test]
async fn lone_unguarded_atom_collapses_to_the_atom() {
    let (engine, f) = fixture().await;
    let r = poly(f.r, &engine);

    let result = row([(LabelOrType::Type(r.clone()), vec![])], &engine).await;

    assert_eq!(result, r);
}

// input: {?0}
// premise: ?0 is an effect row inference variable
// output: ?0 itself
#[tokio::test]
async fn lone_unguarded_inference_atom_collapses_to_the_inference() {
    let (engine, _) = fixture().await;
    let inference = engine.intern(Ty::Inference(Inference::new(TyKind::EffectRow2, 0)));

    let result = row([(LabelOrType::Type(inference.clone()), vec![])], &engine).await;

    assert_eq!(result, inference);
}

// input: {r \ {F, E, F}}
// premise: r is an effect row variable
// output: {r \ {E, F}}; a guarded atom stays a row with deduplicated
//         exclusions
#[tokio::test]
async fn guarded_atom_keeps_deduplicated_exclusions() {
    let (engine, f) = fixture().await;
    let r = poly(f.r, &engine);
    let e = label(1, [], &engine);
    let f_ = label(2, [], &engine);

    let result =
        row([(LabelOrType::Type(r.clone()), vec![f_.clone(), e.clone(), f_.clone()])], &engine)
            .await;

    assert_entries(&result, [(atom(r), vec![e, f_])]);
}

// input: {r \ {E[&'static int32]}}
// premise: {}
// output: {r \ {E[&'_ int32]}}; exclusions are stored lifetime-erased
#[tokio::test]
async fn atom_exclusions_are_lifetime_erased() {
    let (engine, f) = fixture().await;
    let r = poly(f.r, &engine);

    let result = row(
        [(LabelOrType::Type(r.clone()), vec![label(
            1,
            [int32_ref(Lifetime::Static, &engine)],
            &engine,
        )])],
        &engine,
    )
    .await;

    assert_entries(&result, [(atom(r), vec![label(
        1,
        [int32_ref(Lifetime::Erased, &engine)],
        &engine,
    )])]);
}

// input: {E \ {F}}
// premise: E and F are distinct effects
// output: {E}; an exclusion apart from the label is dropped
#[tokio::test]
async fn label_drops_exclusion_apart_from_it() {
    let (engine, _) = fixture().await;
    let e = label(1, [], &engine);

    let result = row([(LabelOrType::Label(e.clone()), vec![label(2, [], &engine)])], &engine).await;

    assert_entries(&result, [(Base::Label(e), vec![])]);
}

// input: {E[&'static int32] \ {E[&'_ int32]}, F}
// premise: the labels are the same up to lifetimes
// output: {F}; a label excluded by itself is removed from the row
#[tokio::test]
async fn label_excluded_by_the_same_label_up_to_lifetimes_is_removed() {
    let (engine, _) = fixture().await;
    let f_ = label(2, [], &engine);

    let result = row(
        [
            (LabelOrType::Label(label(1, [int32_ref(Lifetime::Static, &engine)], &engine)), vec![
                label(1, [int32_ref(Lifetime::Erased, &engine)], &engine),
            ]),
            (LabelOrType::Label(f_.clone()), vec![]),
        ],
        &engine,
    )
    .await;

    assert_entries(&result, [(Base::Label(f_), vec![])]);
}

// input: {E[a] \ {E[int32]}}
// premise: a is a type variable, so E[a] and E[int32] may or may not coincide
// output: {E[a] \ {E[int32]}}; the blocked exclusion is kept
#[tokio::test]
async fn label_keeps_exclusion_blocked_on_a_poly_var() {
    let (engine, f) = fixture().await;
    let e_a = label(1, [poly(f.a, &engine)], &engine);
    let e_int = label(1, [int32(&engine)], &engine);

    let result = row([(LabelOrType::Label(e_a.clone()), vec![e_int.clone()])], &engine).await;

    assert_entries(&result, [(Base::Label(e_a), vec![e_int])]);
}

// input: {E[?0] \ {E[int32]}}
// premise: ?0 is an unresolved type inference variable
// output: {E[?0] \ {E[int32]}}; the exclusion waits for inference
#[tokio::test]
async fn label_keeps_exclusion_waiting_for_inference() {
    let (engine, _) = fixture().await;
    let inference = engine.intern(Ty::Inference(Inference::new(TyKind::Star, 0)));
    let e_infer = label(1, [inference], &engine);
    let e_int = label(1, [int32(&engine)], &engine);

    let result = row([(LabelOrType::Label(e_infer.clone()), vec![e_int.clone()])], &engine).await;

    assert_entries(&result, [(Base::Label(e_infer), vec![e_int])]);
}

// input: {F, r, E, F} and {E, r, F}
// premise: {}
// output: the same interned row; construction is order-insensitive and
//         deduplicates entries
#[tokio::test]
async fn construction_is_canonical_across_order_and_duplicates() {
    let (engine, f) = fixture().await;
    let r = poly(f.r, &engine);
    let e = LabelOrType::Label(label(1, [], &engine));
    let f_ = LabelOrType::Label(label(2, [], &engine));

    let left = row(
        [
            (f_.clone(), vec![]),
            (LabelOrType::Type(r.clone()), vec![]),
            (e.clone(), vec![]),
            (f_.clone(), vec![]),
        ],
        &engine,
    )
    .await;
    let right = row([(e, vec![]), (LabelOrType::Type(r), vec![]), (f_, vec![])], &engine).await;

    assert_eq!(left, right);
    assert_eq!(entries_of(&left).len(), 3);
}

// input: {E[&'static int32], E[&'_ int32]}
// premise: the labels differ only in lifetimes
// output: a single E[&_ int32] entry, up to its lifetime
#[tokio::test]
async fn labels_equal_up_to_lifetimes_are_deduplicated() {
    let (engine, _) = fixture().await;

    let result = row(
        [
            (LabelOrType::Label(label(1, [int32_ref(Lifetime::Static, &engine)], &engine)), vec![]),
            (LabelOrType::Label(label(1, [int32_ref(Lifetime::Erased, &engine)], &engine)), vec![]),
        ],
        &engine,
    )
    .await;

    let entries = entries_of(&result);
    assert_eq!(entries.len(), 1);
    let (Base::Label(kept), excluded) = &entries[0] else {
        panic!("expected a label entry, found {:?}", entries[0]);
    };
    assert!(excluded.is_empty());
    assert_eq!(
        LifetimeErasable::erase_lifetime(kept, &engine).await.into_inner(),
        label(1, [int32_ref(Lifetime::Erased, &engine)], &engine)
    );
}

// input: {r \ {E}, r, E}
// premise: r subsumes r \ {E}, since it excludes fewer labels
// output: {E, r}; the subsumed entry is removed
#[tokio::test]
async fn subsumed_guarded_entry_is_removed() {
    let (engine, f) = fixture().await;
    let r = poly(f.r, &engine);
    let e = label(1, [], &engine);

    let result = row(
        [
            (LabelOrType::Type(r.clone()), vec![e.clone()]),
            (LabelOrType::Type(r.clone()), vec![]),
            (LabelOrType::Label(e.clone()), vec![]),
        ],
        &engine,
    )
    .await;

    assert_entries(&result, vec![(Base::Label(e), vec![]), (atom(r), vec![])]);
}

// input: {r \ {E}, r}
// premise: r subsumes r \ {E}
// output: r itself, after the subsumed entry is removed
#[tokio::test]
async fn subsumption_can_collapse_the_row_to_an_atom() {
    let (engine, f) = fixture().await;
    let r = poly(f.r, &engine);

    let result = row(
        [
            (LabelOrType::Type(r.clone()), vec![label(1, [], &engine)]),
            (LabelOrType::Type(r.clone()), vec![]),
        ],
        &engine,
    )
    .await;

    assert_eq!(result, r);
}

// input: {{E, F, r \ {G}} \ {E}}
// premise: the outer exclusion applies to every inner entry
// output: {F, r \ {E, G}}; the nested row is flattened and E is removed
#[tokio::test]
async fn nested_row_is_flattened_under_outer_exclusions() {
    let (engine, f) = fixture().await;
    let r = poly(f.r, &engine);
    let e = label(1, [], &engine);
    let f_ = label(2, [], &engine);
    let g = label(3, [], &engine);
    let inner = row(
        [
            (LabelOrType::Label(e.clone()), vec![]),
            (LabelOrType::Label(f_.clone()), vec![]),
            (LabelOrType::Type(r.clone()), vec![g.clone()]),
        ],
        &engine,
    )
    .await;

    let result = row([(LabelOrType::Type(inner), vec![e.clone()])], &engine).await;
    let expected =
        row([(LabelOrType::Label(f_), vec![]), (LabelOrType::Type(r), vec![e, g])], &engine).await;

    assert_eq!(result, expected);
}

// input: {E[a] \ {E[int32]}, F}
// premise: a := int32
// output: {F}; the instantiated label is excluded by itself
#[tokio::test]
async fn substitution_removes_label_that_becomes_excluded() {
    let (engine, f) = fixture().await;
    let f_ = label(2, [], &engine);
    let generic = row(
        [
            (LabelOrType::Label(label(1, [poly(f.a, &engine)], &engine)), vec![label(
                1,
                [int32(&engine)],
                &engine,
            )]),
            (LabelOrType::Label(f_.clone()), vec![]),
        ],
        &engine,
    )
    .await;

    let result =
        folded(&generic, Folding::Subst(&Subst::new_singleton(f.a, int32(&engine))), &engine).await;

    assert_eq!(result, row([(LabelOrType::Label(f_), vec![])], &engine).await);
}

// input: {E[a] \ {E[int32]}}
// premise: a := bool
// output: {E[bool]}; the exclusion becomes apart and is dropped
#[tokio::test]
async fn substitution_drops_exclusion_that_becomes_apart() {
    let (engine, f) = fixture().await;
    let bool_ty = Ty::new_primitive(Primitive::Bool, &engine);
    let generic = row(
        [(LabelOrType::Label(label(1, [poly(f.a, &engine)], &engine)), vec![label(
            1,
            [int32(&engine)],
            &engine,
        )])],
        &engine,
    )
    .await;

    let result =
        folded(&generic, Folding::Subst(&Subst::new_singleton(f.a, bool_ty.clone())), &engine)
            .await;

    assert_entries(&result, [(Base::Label(label(1, [bool_ty], &engine)), vec![])]);
}

// input: {G, r \ {E}}
// premise: r := {E, F, s}
// output: {F, G, s \ {E}}; the substituted row is flattened under r's
//         exclusions
#[tokio::test]
async fn substitution_flattens_row_into_atom_position() {
    let (engine, f) = fixture().await;
    let e = label(1, [], &engine);
    let f_ = label(2, [], &engine);
    let g = label(3, [], &engine);
    let s = poly(f.s, &engine);
    let generic = row(
        [
            (LabelOrType::Label(g.clone()), vec![]),
            (LabelOrType::Type(poly(f.r, &engine)), vec![e.clone()]),
        ],
        &engine,
    )
    .await;
    let replacement = row(
        [
            (LabelOrType::Label(e.clone()), vec![]),
            (LabelOrType::Label(f_.clone()), vec![]),
            (LabelOrType::Type(s.clone()), vec![]),
        ],
        &engine,
    )
    .await;

    let result =
        folded(&generic, Folding::Subst(&Subst::new_singleton(f.r, replacement)), &engine).await;
    let expected = row(
        [
            (LabelOrType::Label(f_), vec![]),
            (LabelOrType::Label(g), vec![]),
            (LabelOrType::Type(s), vec![e]),
        ],
        &engine,
    )
    .await;

    assert_eq!(result, expected);
}

// input: {r, s}
// premise: r := s
// output: s itself; the duplicate atoms merge and the row collapses
#[tokio::test]
async fn substitution_merging_atoms_collapses_to_the_atom() {
    let (engine, f) = fixture().await;
    let s = poly(f.s, &engine);
    let generic = row(
        [(LabelOrType::Type(poly(f.r, &engine)), vec![]), (LabelOrType::Type(s.clone()), vec![])],
        &engine,
    )
    .await;

    let result =
        folded(&generic, Folding::Subst(&Subst::new_singleton(f.r, s.clone())), &engine).await;

    assert_eq!(result, s);
}

// input: {E, r}
// premise: r := {}
// output: {E}; substituting the empty row removes the atom
#[tokio::test]
async fn substitution_with_empty_row_removes_the_atom() {
    let (engine, f) = fixture().await;
    let e = label(1, [], &engine);
    let generic = row(
        [(LabelOrType::Label(e.clone()), vec![]), (LabelOrType::Type(poly(f.r, &engine)), vec![])],
        &engine,
    )
    .await;

    let empty = row([], &engine).await;
    let result = folded(&generic, Folding::Subst(&Subst::new_singleton(f.r, empty)), &engine).await;

    assert_entries(&result, [(Base::Label(e), vec![])]);
}

// input: {r \ {E}, r \ {F}}
// premise: E and F are distinct effects, so no label is excluded by both
// output: r itself; the guards are joined into their common part, {}
#[tokio::test]
async fn guards_that_cannot_coincide_are_joined() {
    let (engine, f) = fixture().await;
    let r = poly(f.r, &engine);

    let result = row(
        [
            (LabelOrType::Type(r.clone()), vec![label(1, [], &engine)]),
            (LabelOrType::Type(r.clone()), vec![label(2, [], &engine)]),
        ],
        &engine,
    )
    .await;

    assert_eq!(result, r);
}

// input: {r \ {E[a]}, r \ {E[int32]}}
// premise: a may be instantiated to int32, so both guards may exclude E[int32]
// output: both guards are kept
#[tokio::test]
async fn guards_that_may_coincide_are_not_joined() {
    let (engine, f) = fixture().await;
    let r = poly(f.r, &engine);
    let e_a = label(1, [poly(f.a, &engine)], &engine);
    let e_int = label(1, [int32(&engine)], &engine);

    let result = row(
        [
            (LabelOrType::Type(r.clone()), vec![e_a.clone()]),
            (LabelOrType::Type(r.clone()), vec![e_int.clone()]),
        ],
        &engine,
    )
    .await;

    assert_entries(&result, [(atom(r.clone()), vec![e_a]), (atom(r), vec![e_int])]);
}

// input: {r \ {F}, r \ {E[a]}, r \ {E[int32]}}
// premise: F is apart from both E[a] and E[int32], so no single label is
//          excluded by all three guards
// output: r itself; the whole family is joined
#[tokio::test]
async fn guard_apart_from_the_others_lets_the_family_join() {
    let (engine, f) = fixture().await;
    let r = poly(f.r, &engine);

    let result = row(
        [
            (LabelOrType::Type(r.clone()), vec![label(2, [], &engine)]),
            (LabelOrType::Type(r.clone()), vec![label(1, [poly(f.a, &engine)], &engine)]),
            (LabelOrType::Type(r.clone()), vec![label(1, [int32(&engine)], &engine)]),
        ],
        &engine,
    )
    .await;

    assert_eq!(result, r);
}

// input: {F, r \ {E}}
// premise: a substitution of a variable the row doesn't mention
// output: no change; the fold reports that nothing was folded
#[tokio::test]
async fn fold_that_changes_nothing_returns_none() {
    let (engine, f) = fixture().await;
    let generic = row(
        [
            (LabelOrType::Label(label(2, [], &engine)), vec![]),
            (LabelOrType::Type(poly(f.r, &engine)), vec![label(1, [], &engine)]),
        ],
        &engine,
    )
    .await;

    let result = generic.apply_subst(&Subst::new_singleton(f.a, int32(&engine)), &engine).await;

    assert_eq!(result, None);
}

// input: {E[&'static int32], r \ {F}}
// premise: lifetimes are erased
// output: {E[&'_ int32], r \ {F}}; only the representative changes
#[tokio::test]
async fn fold_changing_only_lifetimes_keeps_the_guards() {
    let (engine, f) = fixture().await;
    let r = poly(f.r, &engine);
    let f_ = label(2, [], &engine);
    let generic = row(
        [
            (LabelOrType::Label(label(1, [int32_ref(Lifetime::Static, &engine)], &engine)), vec![]),
            (LabelOrType::Type(r.clone()), vec![f_.clone()]),
        ],
        &engine,
    )
    .await;

    let result = folded(&generic, Folding::EraseLifetimes, &engine).await;

    assert_entries(&result, [
        (Base::Label(label(1, [int32_ref(Lifetime::Erased, &engine)], &engine)), vec![]),
        (atom(r), vec![f_]),
    ]);
}

// input: {F, r \ {E[a]}, r \ {E[int32]}}
// premise: a := bool, so the guards become apart
// output: {F, r}; the family of r is joined, F is untouched
#[tokio::test]
async fn fold_renormalizes_a_family_whose_guards_changed() {
    let (engine, f) = fixture().await;
    let r = poly(f.r, &engine);
    let f_ = label(2, [], &engine);
    let generic = row(
        [
            (LabelOrType::Label(f_.clone()), vec![]),
            (LabelOrType::Type(r.clone()), vec![label(1, [poly(f.a, &engine)], &engine)]),
            (LabelOrType::Type(r.clone()), vec![label(1, [int32(&engine)], &engine)]),
        ],
        &engine,
    )
    .await;
    let bool_ty = Ty::new_primitive(Primitive::Bool, &engine);

    let result =
        folded(&generic, Folding::Subst(&Subst::new_singleton(f.a, bool_ty)), &engine).await;

    assert_entries(&result, [(Base::Label(f_), vec![]), (atom(r), vec![])]);
}

// input: {r \ {E}, s \ {F}}
// premise: r := s, so the family of r lands on the untouched family of s
// output: s itself; the merged guards {E} and {F} are joined
#[tokio::test]
async fn fold_merges_a_rekeyed_family_into_an_untouched_one() {
    let (engine, f) = fixture().await;
    let s = poly(f.s, &engine);
    let generic = row(
        [
            (LabelOrType::Type(poly(f.r, &engine)), vec![label(1, [], &engine)]),
            (LabelOrType::Type(s.clone()), vec![label(2, [], &engine)]),
        ],
        &engine,
    )
    .await;

    let result =
        folded(&generic, Folding::Subst(&Subst::new_singleton(f.r, s.clone())), &engine).await;

    assert_eq!(result, s);
}

// input: {G, r \ {E}, s \ {F}}
// premise: r := {E, s}
// output: {G, s}; E \ {E} is empty, and s \ {E} merges with s \ {F} and joins
#[tokio::test]
async fn fold_splices_a_row_into_an_untouched_family() {
    let (engine, f) = fixture().await;
    let s = poly(f.s, &engine);
    let e = label(1, [], &engine);
    let g = label(3, [], &engine);
    let generic = row(
        [
            (LabelOrType::Label(g.clone()), vec![]),
            (LabelOrType::Type(poly(f.r, &engine)), vec![e.clone()]),
            (LabelOrType::Type(s.clone()), vec![label(2, [], &engine)]),
        ],
        &engine,
    )
    .await;
    let replacement =
        row([(LabelOrType::Label(e), vec![]), (LabelOrType::Type(s.clone()), vec![])], &engine)
            .await;

    let result =
        folded(&generic, Folding::Subst(&Subst::new_singleton(f.r, replacement)), &engine).await;

    assert_entries(&result, [(Base::Label(g), vec![]), (atom(s), vec![])]);
}

// input: {E[&'static int32], r \ {E[&'_ int32]}}
// premise: E[&'static int32] is in the row unguarded
// output: {E[&'static int32], r}; the guard is absorbed up to lifetimes
#[tokio::test]
async fn present_label_is_absorbed_from_atom_guard() {
    let (engine, f) = fixture().await;
    let r = poly(f.r, &engine);
    let e_static = LabelOrType::Label(label(1, [int32_ref(Lifetime::Static, &engine)], &engine));

    let result = row(
        [
            (e_static.clone(), vec![]),
            (LabelOrType::Type(r.clone()), vec![label(
                1,
                [int32_ref(Lifetime::Erased, &engine)],
                &engine,
            )]),
        ],
        &engine,
    )
    .await;

    assert_eq!(result, row([(e_static, vec![]), (LabelOrType::Type(r), vec![])], &engine).await);
}

// input: {E, r \ {E, F}}
// premise: only E is in the row
// output: {E, r \ {F}}; the absent F stays excluded
#[tokio::test]
async fn only_present_labels_are_absorbed() {
    let (engine, f) = fixture().await;
    let r = poly(f.r, &engine);
    let e = label(1, [], &engine);
    let f_ = label(2, [], &engine);

    let result = row(
        [
            (LabelOrType::Label(e.clone()), vec![]),
            (LabelOrType::Type(r.clone()), vec![e.clone(), f_.clone()]),
        ],
        &engine,
    )
    .await;

    assert_entries(&result, [(Base::Label(e), vec![]), (atom(r), vec![f_])]);
}

// input: {E[a], r \ {E[int32]}}
// premise: a may or may not be int32
// output: the row is unchanged
#[tokio::test]
async fn label_that_may_differ_is_not_absorbed() {
    let (engine, f) = fixture().await;
    let r = poly(f.r, &engine);
    let e_a = label(1, [poly(f.a, &engine)], &engine);
    let e_int = label(1, [int32(&engine)], &engine);

    let result = row(
        [
            (LabelOrType::Label(e_a.clone()), vec![]),
            (LabelOrType::Type(r.clone()), vec![e_int.clone()]),
        ],
        &engine,
    )
    .await;

    assert_entries(&result, [(Base::Label(e_a), vec![]), (atom(r), vec![e_int])]);
}

// input: {E[a] \ {E[int32]}, r \ {E[a]}}
// premise: E[a] vanishes if a := int32
// output: the row is unchanged; a guarded label isn't absorbed
#[tokio::test]
async fn guarded_label_is_not_absorbed() {
    let (engine, f) = fixture().await;
    let r = poly(f.r, &engine);
    let e_a = label(1, [poly(f.a, &engine)], &engine);
    let e_int = label(1, [int32(&engine)], &engine);

    let result = row(
        [
            (LabelOrType::Label(e_a.clone()), vec![e_int.clone()]),
            (LabelOrType::Type(r.clone()), vec![e_a.clone()]),
        ],
        &engine,
    )
    .await;

    assert_entries(&result, [(Base::Label(e_a.clone()), vec![e_int]), (atom(r), vec![e_a])]);
}

// input: {E[int32], E[a] \ {E[int32]}, r \ {E[a]}}
// premise: E[int32] is present, so E[a] \ {E[int32]} becomes unguarded
// output: {E[int32], E[a], r}; the unguarded E[a] is absorbed in turn
#[tokio::test]
async fn absorbing_repeats_for_labels_it_unguards() {
    let (engine, f) = fixture().await;
    let r = poly(f.r, &engine);
    let e_a = label(1, [poly(f.a, &engine)], &engine);
    let e_int = label(1, [int32(&engine)], &engine);

    let result = row(
        [
            (LabelOrType::Label(e_int.clone()), vec![]),
            (LabelOrType::Label(e_a.clone()), vec![e_int.clone()]),
            (LabelOrType::Type(r.clone()), vec![e_a.clone()]),
        ],
        &engine,
    )
    .await;

    assert_entries(&result, [
        (Base::Label(e_int), vec![]),
        (Base::Label(e_a), vec![]),
        (atom(r), vec![]),
    ]);
}

// input: {E[int32], r \ {E[int32]}, r \ {E[a]}}
// premise: the guards may coincide, so they aren't joined before absorbing
// output: {E[int32], r}; the absorbed guard subsumes the other
#[tokio::test]
async fn absorbed_guard_subsumes_the_rest_of_its_family() {
    let (engine, f) = fixture().await;
    let r = poly(f.r, &engine);
    let e_int = label(1, [int32(&engine)], &engine);

    let result = row(
        [
            (LabelOrType::Label(e_int.clone()), vec![]),
            (LabelOrType::Type(r.clone()), vec![e_int.clone()]),
            (LabelOrType::Type(r.clone()), vec![label(1, [poly(f.a, &engine)], &engine)]),
        ],
        &engine,
    )
    .await;

    assert_entries(&result, [(Base::Label(e_int), vec![]), (atom(r), vec![])]);
}

// input: {E[a], r \ {E[int32]}}
// premise: a := int32, which leaves the family of r untouched by the fold
// output: {E[int32], r}; the untouched guard is absorbed too
#[tokio::test]
async fn fold_absorbs_into_an_untouched_family() {
    let (engine, f) = fixture().await;
    let r = poly(f.r, &engine);
    let e_int = label(1, [int32(&engine)], &engine);
    let generic = row(
        [
            (LabelOrType::Label(label(1, [poly(f.a, &engine)], &engine)), vec![]),
            (LabelOrType::Type(r.clone()), vec![e_int.clone()]),
        ],
        &engine,
    )
    .await;

    let result =
        folded(&generic, Folding::Subst(&Subst::new_singleton(f.a, int32(&engine))), &engine).await;

    assert_entries(&result, [(Base::Label(e_int), vec![]), (atom(r), vec![])]);
}
