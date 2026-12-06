use qbice::storage::intern::Interned;
use rayc_qbice::TrackedEngine;

use super::Cover;
use crate::ty::{
    Ty,
    effect_row::{
        EffectLabel, EffectRow2,
        effect_row2::{
            EntryView, LabelOrType,
            test::{atom, fixture, int32, label, poly, row},
        },
    },
};

const E: u128 = 1;
const F: u128 = 2;
const YIELD: u128 = 5;

fn yield_of(ty: Interned<Ty>, engine: &TrackedEngine) -> EffectLabel { label(YIELD, [ty], engine) }

/// The row `{label}`.
async fn closed(label: EffectLabel, engine: &TrackedEngine) -> Interned<Ty> {
    row([(LabelOrType::Label(label), vec![])], engine).await
}

/// The row `ty - exclusions`.
async fn minus(
    ty: Interned<Ty>,
    exclusions: impl IntoIterator<Item = EffectLabel>,
    engine: &TrackedEngine,
) -> Interned<Ty> {
    row([(LabelOrType::Type(ty), exclusions.into_iter().collect())], engine).await
}

/// The row `left + right`.
async fn sum(rows: impl IntoIterator<Item = Interned<Ty>>, engine: &TrackedEngine) -> Interned<Ty> {
    row(rows.into_iter().map(|ty| (LabelOrType::Type(ty), vec![])), engine).await
}

async fn covers(lesser: &Interned<Ty>, greater: &Interned<Ty>, engine: &TrackedEngine) -> bool {
    EffectRow2::covers(lesser, greater, engine).await
}

/// How `greater` covers the single entry of `wanted`.
async fn find_cover(
    wanted: &Interned<Ty>,
    greater: &Interned<Ty>,
    engine: &TrackedEngine,
) -> Option<Cover> {
    let [wanted] = EffectRow2::view_of(wanted).collect::<Vec<_>>().try_into().unwrap();
    wanted.find_cover(EffectRow2::view_of(greater), engine).await
}

// input: {} <= r
// premise: {}
// output: covered
#[tokio::test]
async fn empty_row_is_covered_by_any_row() {
    let (engine, f) = fixture().await;

    let empty = row([], &engine).await;

    assert!(covers(&empty, &poly(f.r, &engine), &engine).await);
}

// input: {E} <= {E, F} and {E, F} <= {E}
// premise: {}
// output: covered, not covered
#[tokio::test]
async fn labels_are_covered_by_a_row_naming_them() {
    let (engine, _) = fixture().await;
    let e = LabelOrType::Label(label(E, [], &engine));
    let f_ = LabelOrType::Label(label(F, [], &engine));
    let small = row([(e.clone(), vec![])], &engine).await;
    let large = row([(e, vec![]), (f_, vec![])], &engine).await;

    assert!(covers(&small, &large, &engine).await);
    assert!(!covers(&large, &small, &engine).await);
}

// input: r <= r + s, r <= s, and {E} <= r
// premise: {}
// output: covered, not covered, not covered
#[tokio::test]
async fn atom_is_covered_only_by_a_row_naming_it() {
    let (engine, f) = fixture().await;
    let r = poly(f.r, &engine);
    let s = poly(f.s, &engine);
    let r_and_s = sum([r.clone(), s.clone()], &engine).await;
    let e = closed(label(E, [], &engine), &engine).await;

    assert!(covers(&r, &r_and_s, &engine).await);
    assert!(!covers(&r, &s, &engine).await);
    assert!(!covers(&e, &r, &engine).await);
}

// input: r - E <= r and r <= r - E
// premise: {}
// output: covered, not covered
#[tokio::test]
async fn guarded_atom_is_covered_by_the_unguarded_atom() {
    let (engine, f) = fixture().await;
    let r = poly(f.r, &engine);
    let r_minus_e = minus(r.clone(), [label(E, [], &engine)], &engine).await;

    assert!(covers(&r_minus_e, &r, &engine).await);
    assert!(!covers(&r, &r_minus_e, &engine).await);
}

// input: r - Yield[int32] <= (Yield[a] - Yield[int32]) + (r - Yield[a])
// premise: the guarded Yield[a] isn't absorbed into r's guard
// output: r is covered by capturing Yield[a]
#[tokio::test]
async fn label_fills_the_hole_its_guard_leaves() {
    let (engine, f) = fixture().await;
    let r = poly(f.r, &engine);
    let yield_a = yield_of(poly(f.a, &engine), &engine);
    let yield_int = yield_of(int32(&engine), &engine);
    let wanted = minus(r.clone(), [yield_int.clone()], &engine).await;
    let greater = sum(
        [
            row([(LabelOrType::Label(yield_a.clone()), vec![yield_int])], &engine).await,
            minus(r.clone(), [yield_a.clone()], &engine).await,
        ],
        &engine,
    )
    .await;

    let found = find_cover(&wanted, &greater, &engine).await;

    assert_eq!(found, Some(Cover { matched: vec![atom(r)], captured: vec![yield_a] }));
}

// input: {E} + r <=> {E} + (r - E)
// premise: {}
// output: the rows cover each other
#[tokio::test]
async fn two_spellings_of_one_row_cover_each_other() {
    let (engine, f) = fixture().await;
    let r = poly(f.r, &engine);
    let e = label(E, [], &engine);
    let left = sum([closed(e.clone(), &engine).await, r.clone()], &engine).await;
    let right =
        sum([closed(e.clone(), &engine).await, minus(r, [e], &engine).await], &engine).await;

    assert!(EffectRow2::covers_each_other(&left, &right, &engine).await);
}

// input: r <= (r - Yield[int32]) + ({Yield[int32]} - Yield[a])
// premise: at a = int32 the label is empty
// output: not covered
#[tokio::test]
async fn label_that_may_vanish_does_not_fill_a_hole() {
    let (engine, f) = fixture().await;
    let r = poly(f.r, &engine);
    let yield_int = yield_of(int32(&engine), &engine);
    let greater = sum(
        [
            minus(r.clone(), [yield_int.clone()], &engine).await,
            minus(
                closed(yield_int, &engine).await,
                [yield_of(poly(f.a, &engine), &engine)],
                &engine,
            )
            .await,
        ],
        &engine,
    )
    .await;

    assert!(!covers(&r, &greater, &engine).await);
}

// input: {Yield[int32]} <= {Yield[a]} + ({Yield[int32]} - Yield[a])
// premise: {}
// output: covered, by one label or the other
#[tokio::test]
async fn label_is_covered_by_a_label_and_its_guarded_rest() {
    let (engine, f) = fixture().await;
    let yield_a = yield_of(poly(f.a, &engine), &engine);
    let yield_int = closed(yield_of(int32(&engine), &engine), &engine).await;
    let greater = sum(
        [
            closed(yield_a.clone(), &engine).await,
            minus(yield_int.clone(), [yield_a], &engine).await,
        ],
        &engine,
    )
    .await;

    assert!(covers(&yield_int, &greater, &engine).await);
}

// input: {Yield[a]} <= ({Yield[a]} - Yield[b]) + ({Yield[b]} - Yield[a])
// premise: each guarded label waits for the other
// output: not covered
#[tokio::test]
async fn labels_waiting_for_each_other_cover_nothing() {
    let (engine, f) = fixture().await;
    let yield_a = yield_of(poly(f.a, &engine), &engine);
    let yield_b = yield_of(poly(f.b, &engine), &engine);
    let greater = sum(
        [
            minus(closed(yield_a.clone(), &engine).await, [yield_b.clone()], &engine).await,
            minus(closed(yield_b, &engine).await, [yield_a.clone()], &engine).await,
        ],
        &engine,
    )
    .await;

    assert!(!covers(&closed(yield_a, &engine).await, &greater, &engine).await);
}

// input: r <= (r - Yield[a]) + (r - Yield[int32])
// premise: at a = int32 both entries leave out Yield[int32]
// output: not covered
#[tokio::test]
async fn entries_that_may_leave_out_the_same_label_do_not_cover() {
    let (engine, f) = fixture().await;
    let r = poly(f.r, &engine);
    let greater = sum(
        [
            minus(r.clone(), [yield_of(poly(f.a, &engine), &engine)], &engine).await,
            minus(r.clone(), [yield_of(int32(&engine), &engine)], &engine).await,
        ],
        &engine,
    )
    .await;

    assert!(!covers(&r, &greater, &engine).await);
}

// input: r - Yield[int32] in (Yield[a] - Yield[int32]) +
//        (Yield[b] - Yield[int32]) + (r - Yield[a] - Yield[b])
// premise: the guarded labels aren't absorbed into r's guard
// output: both labels are captured, and what is left matches r
#[tokio::test]
async fn labels_take_their_part_first() {
    let (engine, f) = fixture().await;
    let r = poly(f.r, &engine);
    let yield_a = yield_of(poly(f.a, &engine), &engine);
    let yield_b = yield_of(poly(f.b, &engine), &engine);
    let yield_int = yield_of(int32(&engine), &engine);
    let wanted = minus(r.clone(), [yield_int.clone()], &engine).await;
    let greater = row(
        [
            (LabelOrType::Label(yield_a.clone()), vec![yield_int.clone()]),
            (LabelOrType::Label(yield_b.clone()), vec![yield_int]),
            (LabelOrType::Type(r.clone()), vec![yield_a.clone(), yield_b.clone()]),
        ],
        &engine,
    )
    .await;

    let found = find_cover(&wanted, &greater, &engine).await;

    assert_eq!(found, Some(Cover { matched: vec![atom(r)], captured: vec![yield_a, yield_b] }));
}

// input: r in {Yield[a]} + r
// premise: {}
// output: r matches outright; nothing is captured
#[tokio::test]
async fn entry_with_all_of_the_atom_captures_nothing() {
    let (engine, f) = fixture().await;
    let r = poly(f.r, &engine);
    let greater =
        sum([closed(yield_of(poly(f.a, &engine), &engine), &engine).await, r.clone()], &engine)
            .await;

    let found = find_cover(&r, &greater, &engine).await;

    assert_eq!(found, Some(Cover { matched: vec![atom(r)], captured: vec![] }));
}

// input: r - Yield[int32] in (Yield[a] - Yield[int32]) + (r - Yield[a]), with
//        fixed part Yield[a] - Yield[int32] and with nothing fixed
// premise: only fixed labels take their part
// output: covered with the label fixed; not covered with nothing fixed
#[tokio::test]
async fn only_fixed_labels_take_their_part() {
    let (engine, f) = fixture().await;
    let r = poly(f.r, &engine);
    let yield_a = yield_of(poly(f.a, &engine), &engine);
    let yield_int = yield_of(int32(&engine), &engine);
    let wanted_row = minus(r.clone(), [yield_int.clone()], &engine).await;
    let fixed_row = row([(LabelOrType::Label(yield_a.clone()), vec![yield_int])], &engine).await;
    let greater_row = sum([fixed_row.clone(), minus(r, [yield_a], &engine).await], &engine).await;
    let [wanted]: [EntryView<'_>; 1] =
        EffectRow2::view_of(&wanted_row).collect::<Vec<_>>().try_into().unwrap();
    let fixed = EffectRow2::view_of(&fixed_row);
    let greater = EffectRow2::view_of(&greater_row);

    assert!(wanted.find_cover_in(fixed, greater.clone(), &engine).await.is_some());
    assert!(wanted.find_cover_in(std::iter::empty(), greater, &engine).await.is_none());
}

// input: r - Yield[a] <= (r - Yield[a]) + (r - Yield[int32])
// premise: {}
// output: covered; one entry of r leaves out nothing r - Yield[a] may have
#[tokio::test]
async fn guarded_atom_is_covered_by_any_entry_of_its_family() {
    let (engine, f) = fixture().await;
    let r = poly(f.r, &engine);
    let yield_a = yield_of(poly(f.a, &engine), &engine);
    let yield_int = yield_of(int32(&engine), &engine);
    let wanted = minus(r.clone(), [yield_a.clone()], &engine).await;
    let greater = sum(
        [minus(r.clone(), [yield_a], &engine).await, minus(r, [yield_int], &engine).await],
        &engine,
    )
    .await;

    assert!(covers(&wanted, &greater, &engine).await);
}
