use std::{collections::HashMap, sync::Arc};

use qbice::storage::intern::Interned;
use rayc_lexical::tree::{OffsetMode, RelativeLocation, RelativeSpan};
use rayc_qbice::{Engine, InMemoryFactory, PrecomputedExecutor, TrackedEngine};
use rayc_symbol::{GlobalSymbolID, SymbolID};
use rayc_target::TargetID;

use super::{EffectAtom, EffectRow2, Generator, LabelOrType};
use crate::{
    poly_var::{GlobalPolyVarID, PolyVar, PolyVarMap},
    refined::Refined,
    ty::{
        Integer, Mutability, Primitive, Ty,
        args::Args,
        effect_row::{EffectLabel, ErasedLabel},
        lifetime::Lifetime,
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

pub(super) fn effect_id(id: u128) -> GlobalSymbolID {
    TargetID::TEST.make_global(SymbolID::from_u128(id))
}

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

pub(super) fn int32_ref(lifetime: Lifetime, engine: &TrackedEngine) -> Interned<Ty> {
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
    terms: impl IntoIterator<Item = (LabelOrType, Vec<EffectLabel>)>,
    engine: &TrackedEngine,
) -> Interned<Ty> {
    EffectRow2::new_effect_row(erased(terms, engine).await, engine).await
}

/// Terms with their exclusions' lifetimes erased.
pub(super) async fn erased(
    terms: impl IntoIterator<Item = (LabelOrType, Vec<EffectLabel>)>,
    engine: &TrackedEngine,
) -> Vec<(LabelOrType, Vec<ErasedLabel>)> {
    let mut erased = Vec::new();
    for (term, exclusions) in terms {
        let mut erased_exclusions = Vec::with_capacity(exclusions.len());
        for label in exclusions {
            erased_exclusions.push(Refined::new(label).erase_lifetimes(engine).await);
        }
        erased.push((term, erased_exclusions));
    }

    erased
}

/// Normalizes `(generator, exclusions)` pairs into a multiset representation,
/// so comparisons ignore entry and exclusion order but still see duplicates.
pub(super) fn normalized(
    entries: impl IntoIterator<Item = (Generator, Vec<EffectLabel>)>,
) -> Vec<(Generator, Vec<EffectLabel>)> {
    let mut entries = entries
        .into_iter()
        .map(|(generator, mut exclusions)| {
            exclusions.sort();
            (generator, exclusions)
        })
        .collect::<Vec<_>>();
    entries.sort();
    entries
}

/// The entries of a constructed row as `(generator, exclusions)` pairs,
/// independent of the row's internal order.
pub(super) fn entries_of(ty: &Interned<Ty>) -> Vec<(Generator, Vec<EffectLabel>)> {
    let Ty::EffectRow2(row) = &**ty else {
        panic!("expected an effect row, found {ty:?}");
    };
    normalized(row.entries().map(|(generator, labels)| {
        (generator.clone(), labels.iter().map(|l| (**l).clone()).collect())
    }))
}

/// Asserts that `ty` is a row holding exactly `expected`, in any order.
#[track_caller]
pub(super) fn assert_entries(
    ty: &Interned<Ty>,
    expected: impl IntoIterator<Item = (Generator, Vec<EffectLabel>)>,
) {
    assert_eq!(entries_of(ty), normalized(expected));
}

pub(super) fn atom(ty: Interned<Ty>) -> Generator { Generator::Atom(EffectAtom(ty)) }
