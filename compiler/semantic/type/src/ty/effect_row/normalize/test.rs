use crate::{
    refined::LifetimeErasable,
    ty::{
        Ty, TyKind,
        effect_row::{
            EffectRow, Generator, Guard, LabelOrType,
            test::{
                assert_entries, atom, entries_of, erased, fixture, int32, int32_ref, label, poly,
                row,
            },
        },
        inference::Inference,
        lifetime::Lifetime,
    },
};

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
    let inference = engine.intern(Ty::Inference(Inference::new(TyKind::EffectRow, 0)));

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

    assert_entries(&result, [(Generator::Label(e), vec![])]);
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

    assert_entries(&result, [(Generator::Label(f_), vec![])]);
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

    assert_entries(&result, [(Generator::Label(e_a), vec![e_int])]);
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

    assert_entries(&result, [(Generator::Label(e_infer), vec![e_int])]);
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
    let (Generator::Label(kept), exclusions) = &entries[0] else {
        panic!("expected a label entry, found {:?}", entries[0]);
    };
    assert!(exclusions.is_empty());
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

    assert_entries(&result, vec![(Generator::Label(e), vec![]), (atom(r), vec![])]);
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

// input: {E[&'static int32], r \ {E[&'_ int32]}}
// premise: E[&'static int32] is in the row unguarded
// output: {E[&'static int32], r}; the guard is absorbed up to lifetimes
#[tokio::test]
async fn unguarded_label_is_absorbed_from_atom_guard() {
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
async fn only_unguarded_labels_are_absorbed() {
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

    assert_entries(&result, [(Generator::Label(e), vec![]), (atom(r), vec![f_])]);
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

    assert_entries(&result, [(Generator::Label(e_a), vec![]), (atom(r), vec![e_int])]);
}

// input: {E[a] \ {E[int32]}, r \ {E[a]}}
// premise: E[a] vanishes if a := int32
// output: r \ {E[a]} is kept, and r \ {E[int32]} is added, which it implies
#[tokio::test]
async fn guarded_label_passes_its_guard_on() {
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

    assert_entries(&result, [
        (Generator::Label(e_a.clone()), vec![e_int.clone()]),
        (atom(r.clone()), vec![e_a]),
        (atom(r), vec![e_int]),
    ]);
}

// input: {E[int32], E[a] \ {E[int32]}, r \ {E[a]}}
// premise: E[int32] is unguarded, so E[a] \ {E[int32]} becomes unguarded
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
        (Generator::Label(e_int), vec![]),
        (Generator::Label(e_a), vec![]),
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

    assert_entries(&result, [(Generator::Label(e_int), vec![]), (atom(r), vec![])]);
}

// input: (r \ {E}) extended by {E}, and (r \ {Yield[a]}) extended by
//        (r \ {F})
// premise: absorb and join reach across the old and the new entries
// output: the rows built from all the terms at once, {E, r} and {r}
#[tokio::test]
async fn extending_equals_building_at_once() {
    let (engine, f) = fixture().await;
    let r = || LabelOrType::Type(poly(f.r, &engine));
    let e = label(1, [], &engine);
    let f_ = label(2, [], &engine);
    let yield_a = label(5, [poly(f.a, &engine)], &engine);
    let cases = [
        (vec![(r(), vec![e.clone()])], vec![(LabelOrType::Label(e), vec![])]),
        (vec![(r(), vec![yield_a])], vec![(r(), vec![f_])]),
    ];

    for (before, added) in cases {
        let base = row(before.clone(), &engine).await;
        let extended =
            EffectRow::extend(&base, erased(added.clone(), &engine).await, &engine).await;

        assert_eq!(extended, row(before.into_iter().chain(added), &engine).await);
    }
}

// input: r extended by {E}, and r extended by nothing
// premise: r is a lone atom, not a row
// output: {E, r}; r itself
#[tokio::test]
async fn extending_a_lone_atom() {
    let (engine, f) = fixture().await;
    let r = poly(f.r, &engine);
    let e = LabelOrType::Label(label(1, [], &engine));

    let extended = EffectRow::extend(&r, [(e.clone(), Guard::new())], &engine).await;

    assert_eq!(extended, row([(e, vec![]), (LabelOrType::Type(r.clone()), vec![])], &engine).await);
    assert_eq!(EffectRow::extend(&r, [], &engine).await, r);
}
