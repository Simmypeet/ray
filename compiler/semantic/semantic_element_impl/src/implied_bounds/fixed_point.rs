use std::collections::{BTreeMap, btree_map::Entry};

use linkme::distributed_slice;
use qbice::{
    Decode, Encode, Identifiable, Query, StableHash, executor, program::Registration,
    storage::intern::Interned,
};
use rayc_hash::{FxHashMap, FxHashSet};
use rayc_lexical::tree::RelativeSpan;
use rayc_qbice::{Config, RAY_PROGRAM, TrackedEngine};
use rayc_symbol::{
    GlobalSymbolID, SymbolID,
    symbol_kind::{get_all_adt_ids, get_all_effect_ids},
};
use rayc_target::TargetID;
use rayc_type::{
    ty::Ty,
    where_clause::{OutlivesPredicate, Predicate, PredicateKind, PredicateOrigin},
};

use super::{collect::ImpliedCollector, header::get_header_obligations};

/// Types in an inferred bound past which inference drops it.
const MAX_BOUND_SIZE: usize = 64;

/// Inferred bounds of one owner past which inference drops new ones.
const MAX_BOUNDS: usize = 256;

/// The current inferred bounds of every struct, enum and effect of a target,
/// each with the span that first implied it.
pub(super) type InferredSets = FxHashMap<GlobalSymbolID, BTreeMap<PredicateKind, RelativeSpan>>;

/// The inferred bounds of one struct, enum or effect.
#[derive(Debug, Clone, PartialEq, Eq, StableHash, Encode, Decode, Identifiable)]
pub struct InferredBounds {
    predicates: Interned<[Predicate]>,

    /// Whether inference reached a fixed point before giving up.
    settled: bool,
}

impl InferredBounds {
    pub(super) fn predicates(&self) -> impl Iterator<Item = &Predicate> { self.predicates.iter() }

    pub(super) const fn is_settled(&self) -> bool { self.settled }
}

/// Retrieves the inferred bounds of every struct, enum and effect in a target.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode, Query,
)]
#[value(Interned<FxHashMap<SymbolID, Interned<InferredBounds>>>)]
struct InferredBoundsMapKey {
    target_id: TargetID,
}

/// A firewall: its readers are the projections of each owner's bounds, which
/// rerun when it changes, so that a reader of the bounds of an owner
/// recomputes only when those do.
#[executor(config = Config, style = qbice::ExecutionStyle::Firewall)]
async fn inferred_bounds_map_executor(
    &InferredBoundsMapKey { target_id }: &InferredBoundsMapKey,
    engine: &TrackedEngine,
) -> Interned<FxHashMap<SymbolID, Interned<InferredBounds>>> {
    // Start every struct, enum and effect in the target with no bounds.
    let adt_ids = engine.get_all_adt_ids(target_id).await;
    let effect_ids = engine.get_all_effect_ids(target_id).await;
    let owners = adt_ids
        .iter()
        .chain(effect_ids.iter())
        .map(|id| target_id.make_global(*id))
        .collect::<Vec<_>>();
    let mut sets = owners.iter().map(|owner| (*owner, BTreeMap::new())).collect::<InferredSets>();

    // Every step adds a bound, and the caps bound the sets, so this ends.
    let mut unsettled = FxHashSet::default();
    let mut grew = true;
    while grew {
        grew = false;
        for &owner in &owners {
            grew |= grow(owner, &mut sets, &mut unsettled, engine).await;
        }
    }

    engine.intern(
        sets.into_iter()
            .map(|(owner, set)| {
                let predicates = set
                    .into_iter()
                    .map(|(kind, span)| Predicate::new(kind, span, PredicateOrigin::Implied))
                    .collect::<Vec<_>>();
                let bounds = InferredBounds {
                    predicates: engine.intern_unsized(predicates),
                    settled: !unsettled.contains(&owner),
                };
                (owner.id, engine.intern(bounds))
            })
            .collect(),
    )
}

#[distributed_slice(RAY_PROGRAM)]
static INFERRED_BOUNDS_MAP_EXECUTOR: Registration<Config> =
    Registration::new::<InferredBoundsMapKey, InferredBoundsMapExecutor>();

/// The inferred bounds of one struct, enum or effect in the map of its target,
/// or `None` if the map has none for it.
///
/// A projection must not panic, even for a symbol that an edit removed.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode, Query,
)]
#[value(Option<Interned<InferredBounds>>)]
#[extend(by_val, name = get_inferred_bounds)]
pub(super) struct InferredBoundsProjection {
    symbol_id: GlobalSymbolID,
}

#[executor(config = Config, style = qbice::ExecutionStyle::Projection)]
async fn inferred_bounds_projection_executor(
    &InferredBoundsProjection { symbol_id }: &InferredBoundsProjection,
    engine: &TrackedEngine,
) -> Option<Interned<InferredBounds>> {
    let map = engine.query(&InferredBoundsMapKey { target_id: symbol_id.target_id }).await;
    map.get(&symbol_id.id).cloned()
}

#[distributed_slice(RAY_PROGRAM)]
static INFERRED_BOUNDS_PROJECTION_EXECUTOR: Registration<Config> =
    Registration::new::<InferredBoundsProjection, InferredBoundsProjectionExecutor>();

/// Adds to the set of `owner` the bounds its header implies under the current
/// sets, marking it unsettled when a cap drops one. Returns whether it grew.
async fn grow(
    owner: GlobalSymbolID,
    sets: &mut InferredSets,
    unsettled: &mut FxHashSet<GlobalSymbolID>,
    engine: &TrackedEngine,
) -> bool {
    // a full set cannot grow, so skip recollecting it
    if sets[&owner].len() == MAX_BOUNDS {
        return false;
    }

    let obligations = engine.get_header_obligations(owner).await;
    let mut collector = ImpliedCollector::in_fixed_point(engine, owner.target_id, sets);
    for obligation in obligations.iter() {
        collector.collect(obligation).await;
    }
    let implied = collector.into_parts();

    let set = sets.get_mut(&owner).expect("every owner has a set");
    let mut set_len = set.len();
    let mut grew = false;

    for (kind, span) in implied {
        for part in inferable_parts(kind, owner, engine).await {
            let size = bound_size(&part);
            let Entry::Vacant(entry) = set.entry(part) else { continue };

            // A recursive use with ever-larger arguments would grow it forever.
            if size > MAX_BOUND_SIZE || set_len == MAX_BOUNDS {
                unsettled.insert(owner);
                continue;
            }

            entry.insert(span);
            set_len += 1;
            grew = true;
        }
    }

    grew
}

/// Reduces an implied predicate to the parts that `owner` can state over its
/// own variables and that do not hold trivially.
async fn inferable_parts(
    kind: PredicateKind,
    owner: GlobalSymbolID,
    engine: &TrackedEngine,
) -> Vec<PredicateKind> {
    match kind {
        // `&'b int32: 'a` becomes `'b: 'a`.
        PredicateKind::Outlives(predicate) => {
            let components = Ty::outlives_components(predicate.lesser(), engine).await;
            components
                .into_iter()
                .map(|component| {
                    OutlivesPredicate::new(component.ty().clone(), predicate.greater().clone())
                })
                .filter(|predicate| is_inferable_outlives(predicate, owner))
                .map(PredicateKind::Outlives)
                .collect()
        }

        PredicateKind::Agreement(predicate) => {
            let operands = [predicate.left(), predicate.right()];
            let inferable = predicate.left() != predicate.right()
                && operands.iter().all(|ty| !ty.contains_error() && mentions_only_own(ty, owner));
            if inferable { vec![PredicateKind::Agreement(predicate)] } else { Vec::new() }
        }

        PredicateKind::Marker(_)
        | PredicateKind::AssociatedTypeEquality(_)
        | PredicateKind::LinearEffect(_) => Vec::new(),
    }
}

/// Returns the number of types in an inferred bound.
fn bound_size(kind: &PredicateKind) -> usize {
    let size = |ty: &Ty| ty.recursive_iter().count();
    match kind {
        PredicateKind::Outlives(predicate) => size(predicate.lesser()) + size(predicate.greater()),
        PredicateKind::Agreement(predicate) => size(predicate.left()) + size(predicate.right()),
        PredicateKind::AssociatedTypeEquality(equality) => {
            size(equality.left()) + size(equality.right())
        }
        PredicateKind::Marker(predicate) => size(predicate.implementor()),
        PredicateKind::LinearEffect(predicate) => size(predicate.effect()),
    }
}

/// Returns whether a decomposed outlives requirement can be stated over the
/// owner's own variables and does not hold trivially.
fn is_inferable_outlives(predicate: &OutlivesPredicate, owner: GlobalSymbolID) -> bool {
    let subject = predicate.lesser();
    let bound = predicate.greater();

    // `'a: 'a` holds trivially, and erased or erroneous lifetimes are never
    // checked here.
    if subject == bound || !subject.is_checked_lifetime() || !bound.is_checked_lifetime() {
        return false;
    }

    mentions_only_own(subject, owner) && mentions_only_own(bound, owner)
}

fn mentions_only_own(ty: &Ty, owner: GlobalSymbolID) -> bool {
    ty.recursive_iter().all(|ty| ty.as_poly_var().is_none_or(|id| id.parent_id() == owner))
}
