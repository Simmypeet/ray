use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
};

use qbice::storage::intern::Interned;
use rayc_qbice::TrackedEngine;

use super::Coverage;
use crate::{
    refined::Refined,
    ty::{
        Ty,
        effect_row::{
            EffectLabel, EffectRow2, Generator,
            effect_row2::{
                Family, Guard, LabelOrType,
                normalize::key_of,
                test::{atom, fixture, int32, int32_ref, label, poly, row},
            },
        },
        lifetime::Lifetime,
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

async fn is_covered_by(
    lesser: &Interned<Ty>,
    greater: &Interned<Ty>,
    engine: &TrackedEngine,
) -> bool {
    EffectRow2::is_covered_by(lesser, greater, engine).await
}

/// How `greater` covers the single entry of `wanted`.
async fn coverage<'g>(
    wanted: &Interned<Ty>,
    greater: &'g Interned<Ty>,
    engine: &TrackedEngine,
) -> Coverage<'g> {
    let [wanted] = EffectRow2::view_of(wanted).collect::<Vec<_>>().try_into().unwrap();
    wanted.is_covered_by(greater, engine).await
}

/// Coverage by the family whose representative is `generator`.
fn covered_by(generator: Generator) -> Coverage<'static> {
    Coverage::Covered(Cow::Owned(generator))
}

/// The row `(ty - guard) + ...` as one family, which the smart constructor
/// would join.
async fn unjoined(
    ty: Interned<Ty>,
    guards: impl IntoIterator<Item = Vec<EffectLabel>>,
    engine: &TrackedEngine,
) -> Interned<Ty> {
    raw([(atom(ty), guards.into_iter().collect())], engine).await
}

/// The row of `(generator, guards)` families as given, skipping the smart
/// constructor's normalization.
async fn raw(
    families: impl IntoIterator<Item = (Generator, Vec<Vec<EffectLabel>>)>,
    engine: &TrackedEngine,
) -> Interned<Ty> {
    let mut built = BTreeMap::new();
    for (generator, guards) in families {
        let key = key_of(&generator, engine).await;

        let mut family = Family { representative: generator, guards: BTreeSet::new() };
        for guard in guards {
            let mut exclusions = BTreeSet::new();
            for label in guard {
                exclusions.insert(Refined::new(label).erase_lifetimes(engine).await);
            }
            family.guards.insert(Guard { exclusions: engine.intern(exclusions) });
        }

        built.insert(key, engine.intern(family));
    }

    engine.intern(Ty::EffectRow2(EffectRow2 { families: engine.intern(built) }))
}

// input: {} <= r
// premise: {}
// output: covered
#[tokio::test]
async fn empty_row_is_covered_by_any_row() {
    let (engine, f) = fixture().await;

    let empty = row([], &engine).await;

    assert!(is_covered_by(&empty, &poly(f.r, &engine), &engine).await);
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

    assert!(is_covered_by(&small, &large, &engine).await);
    assert!(!is_covered_by(&large, &small, &engine).await);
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

    assert!(is_covered_by(&r, &r_and_s, &engine).await);
    assert!(!is_covered_by(&r, &s, &engine).await);
    assert!(!is_covered_by(&e, &r, &engine).await);
}

// input: r - E <= r and r <= r - E
// premise: {}
// output: covered, not covered
#[tokio::test]
async fn guarded_atom_is_covered_by_the_unguarded_atom() {
    let (engine, f) = fixture().await;
    let r = poly(f.r, &engine);
    let r_minus_e = minus(r.clone(), [label(E, [], &engine)], &engine).await;

    assert!(is_covered_by(&r_minus_e, &r, &engine).await);
    assert!(!is_covered_by(&r, &r_minus_e, &engine).await);
}

// input: r - Yield[int32] <= (Yield[a] - Yield[int32]) + (r - Yield[a])
// premise: the guarded Yield[a] isn't absorbed into r's guard
// output: covered by r; Yield[a] fills the hole r's guard leaves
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

    assert_eq!(coverage(&wanted, &greater, &engine).await, covered_by(atom(r)));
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

    assert!(!is_covered_by(&r, &greater, &engine).await);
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

    assert!(is_covered_by(&yield_int, &greater, &engine).await);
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

    assert!(!is_covered_by(&closed(yield_a, &engine).await, &greater, &engine).await);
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

    assert!(!is_covered_by(&r, &greater, &engine).await);
}

// input: r - Yield[int32] in (Yield[a] - Yield[int32]) +
//        (Yield[b] - Yield[int32]) + (r - Yield[a] - Yield[b])
// premise: the guarded labels aren't absorbed into r's guard
// output: covered by r; each label fills one of its holes
#[tokio::test]
async fn labels_fill_every_hole_of_the_match() {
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

    assert_eq!(coverage(&wanted, &greater, &engine).await, covered_by(atom(r)));
}

// input: r in {Yield[a]} + r
// premise: {}
// output: covered by r, which has no holes
#[tokio::test]
async fn unguarded_atom_covers_itself() {
    let (engine, f) = fixture().await;
    let r = poly(f.r, &engine);
    let greater =
        sum([closed(yield_of(poly(f.a, &engine), &engine), &engine).await, r.clone()], &engine)
            .await;

    assert_eq!(coverage(&r, &greater, &engine).await, covered_by(atom(r)));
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

    assert!(is_covered_by(&wanted, &greater, &engine).await);
}

// input: {Yield[&'static int32]} <= {Yield[&'_ int32]}
// premise: {}
// output: covered by the greater Yield[&'_ int32], for the caller to relate
#[tokio::test]
async fn covered_gives_the_greater_representative() {
    let (engine, _) = fixture().await;
    let lesser = yield_of(int32_ref(Lifetime::Static, &engine), &engine);
    let greater = yield_of(int32_ref(Lifetime::Erased, &engine), &engine);
    let wanted = closed(lesser, &engine).await;
    let greater_row = closed(greater.clone(), &engine).await;

    assert_eq!(
        coverage(&wanted, &greater_row, &engine).await,
        covered_by(Generator::Label(greater))
    );
}

// input: {Yield[int32]} <= ({Yield[int32]} - Yield[a]) +
//        ({Yield[a]} - Yield[&int32])
// premise: the fill asks for every Yield[a], not only at a = int32 where
//          Yield[&int32] can't be left out
// output: not covered, though it is; the fill is conservative
#[tokio::test]
async fn fill_asks_for_more_than_the_hole_needs() {
    let (engine, f) = fixture().await;
    let yield_int = yield_of(int32(&engine), &engine);
    let yield_a = yield_of(poly(f.a, &engine), &engine);
    let yield_ref = yield_of(int32_ref(Lifetime::Erased, &engine), &engine);
    let wanted = closed(yield_int.clone(), &engine).await;
    let greater = row(
        [
            (LabelOrType::Label(yield_int), vec![yield_a.clone()]),
            (LabelOrType::Label(yield_a), vec![yield_ref]),
        ],
        &engine,
    )
    .await;

    assert_eq!(coverage(&wanted, &greater, &engine).await, Coverage::NotCovered);
}

// input: r <= (r - E) + (r - F), unjoined
// premise: no label is left out by both entries
// output: covered by r
#[tokio::test]
async fn entries_of_a_family_cover_together() {
    let (engine, f) = fixture().await;
    let r = poly(f.r, &engine);
    let greater =
        unjoined(r.clone(), [vec![label(E, [], &engine)], vec![label(F, [], &engine)]], &engine)
            .await;

    assert_eq!(coverage(&r, &greater, &engine).await, covered_by(atom(r)));
}

// input: r - Yield[a] <= (r - Yield[a] - E) + (r - Yield[b] - F)
// premise: Yield[a] and Yield[b] may coincide, so the smart constructor
//          doesn't join
// output: covered by r; E is in the second entry, the rest in the first
#[tokio::test]
async fn wanted_guard_lets_unjoined_entries_cover_together() {
    let (engine, f) = fixture().await;
    let r = poly(f.r, &engine);
    let yield_a = yield_of(poly(f.a, &engine), &engine);
    let yield_b = yield_of(poly(f.b, &engine), &engine);
    let wanted = minus(r.clone(), [yield_a.clone()], &engine).await;
    let greater = sum(
        [
            minus(r.clone(), [yield_a, label(E, [], &engine)], &engine).await,
            minus(r.clone(), [yield_b, label(F, [], &engine)], &engine).await,
        ],
        &engine,
    )
    .await;

    assert_eq!(coverage(&wanted, &greater, &engine).await, covered_by(atom(r)));
}

// input: r <= (r - Yield[a]) + (r - Yield[int32]) + (r - Yield[&int32]),
//        unjoined
// premise: Yield[a] may meet either, but Yield[int32] and Yield[&int32] are
//          apart
// output: covered by r
#[tokio::test]
async fn exclusions_that_cannot_all_coincide_leave_nothing_out() {
    let (engine, f) = fixture().await;
    let r = poly(f.r, &engine);
    let greater = unjoined(
        r.clone(),
        [
            vec![yield_of(poly(f.a, &engine), &engine)],
            vec![yield_of(int32(&engine), &engine)],
            vec![yield_of(int32_ref(Lifetime::Static, &engine), &engine)],
        ],
        &engine,
    )
    .await;

    assert_eq!(coverage(&r, &greater, &engine).await, covered_by(atom(r)));
}

// input: {Yield[int32]} <= {Yield[int32]} - Yield[&int32], unnormalized
// premise: the guard keeps an exclusion apart from its own label
// output: covered by Yield[int32]
#[tokio::test]
async fn exclusion_apart_from_the_label_is_no_hole() {
    let (engine, _) = fixture().await;
    let yield_int = yield_of(int32(&engine), &engine);
    let yield_ref = yield_of(int32_ref(Lifetime::Static, &engine), &engine);
    let greater =
        raw([(Generator::Label(yield_int.clone()), vec![vec![yield_ref]])], &engine).await;
    let wanted = closed(yield_int.clone(), &engine).await;

    assert_eq!(coverage(&wanted, &greater, &engine).await, covered_by(Generator::Label(yield_int)));
}

// input: r <= (r - Yield[int32]) + (Yield[int32] - Yield[a]) +
//        (Yield[a] - Yield[int32] - Yield[b]) + (Yield[a] - Yield[&int32]) +
//        Yield[b], unnormalized
// premise: filling Yield[int32] needs Yield[a], whose first entry leaves out
//          Yield[int32] again, which its sibling has
// output: covered by r
#[tokio::test]
async fn hole_filled_further_up_may_still_be_in_a_sibling() {
    let (engine, f) = fixture().await;
    let r = poly(f.r, &engine);
    let yield_int = yield_of(int32(&engine), &engine);
    let yield_ref = yield_of(int32_ref(Lifetime::Static, &engine), &engine);
    let yield_a = yield_of(poly(f.a, &engine), &engine);
    let yield_b = yield_of(poly(f.b, &engine), &engine);
    let greater = raw(
        [
            (atom(r.clone()), vec![vec![yield_int.clone()]]),
            (Generator::Label(yield_int.clone()), vec![vec![yield_a.clone()]]),
            (Generator::Label(yield_a), vec![vec![yield_int, yield_b.clone()], vec![yield_ref]]),
            (Generator::Label(yield_b), vec![vec![]]),
        ],
        &engine,
    )
    .await;

    assert_eq!(coverage(&r, &greater, &engine).await, covered_by(atom(r)));
}
