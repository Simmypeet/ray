use qbice::storage::intern::Interned;
use rayc_qbice::TrackedEngine;

use crate::{
    fold::TyFoldable,
    refined::LifetimeErasable,
    subst::{Subst, Substitutable},
    ty::{
        Primitive, Ty,
        effect_row::effect_row2::{
            Generator, LabelOrType,
            test::{assert_entries, atom, fixture, int32, int32_ref, label, poly, row},
        },
        lifetime::Lifetime,
    },
};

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
    for (generator, labels) in effect_row.entries() {
        let term = match folding.apply(generator, engine).await {
            Generator::Label(label) => LabelOrType::Label(label),
            Generator::Atom(atom) => LabelOrType::Type(atom.into_ty()),
        };

        let mut exclusions = Vec::new();
        for label in labels.exclusions() {
            exclusions.push(folding.apply(&**label, engine).await);
        }

        terms.push((term, exclusions));
    }

    let result = folding.apply(ty, engine).await;
    assert_eq!(result, row(terms, engine).await, "the fold disagrees with a rebuild");
    result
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

    assert_entries(&result, [(Generator::Label(label(1, [bool_ty], &engine)), vec![])]);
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

    assert_entries(&result, [(Generator::Label(e), vec![])]);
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
        (Generator::Label(label(1, [int32_ref(Lifetime::Erased, &engine)], &engine)), vec![]),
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

    assert_entries(&result, [(Generator::Label(f_), vec![]), (atom(r), vec![])]);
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

    assert_entries(&result, [(Generator::Label(g), vec![]), (atom(s), vec![])]);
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

    assert_entries(&result, [(Generator::Label(e_int), vec![]), (atom(r), vec![])]);
}
