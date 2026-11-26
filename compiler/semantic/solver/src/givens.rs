//! Cached where-clause predicates visible at a solver's declaration site.

use linkme::distributed_slice;
use qbice::{
    Decode, Encode, Identifiable, Query, StableHash, executor, program::Registration,
    storage::intern::Interned,
};
use rayc_diagnostic::{ByteIndex, Highlight, Rendered, Report};
use rayc_lexical::tree::RelativeSpan;
use rayc_qbice::{Config, RAY_PROGRAM, TrackedEngine};
use rayc_symbol::{
    GlobalSymbolID,
    parent::{get_parent_global, scope_walker},
    source_map::to_absolute_span,
    symbol_kind::get_symbol_kind,
};
use rayc_type::{
    reduce::GivenEqualities,
    where_clause::{AssociatedTypeEquality, PredicateKind, get_where_clause},
};

/// Collects predicates from the site outward, so nearer scopes take
/// precedence during reduction.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode, Query,
)]
#[value(Interned<[PredicateKind]>)]
#[extend(by_val, name = get_givens)]
pub struct Key {
    pub site: GlobalSymbolID,
}

#[executor(config = Config)]
pub async fn givens_executor(
    &Key { site }: &Key,
    engine: &TrackedEngine,
) -> Interned<[PredicateKind]> {
    // Track the scope hierarchy and each applicable clause as query
    // dependencies.
    let mut givens = Vec::new();
    let mut scopes = engine.scope_walker(site);
    while let Some(symbol_id) = scopes.next().await {
        let symbol_id = site.target_id.make_global(symbol_id);
        if engine.get_symbol_kind(symbol_id).await.has_where_clause() {
            givens.extend(
                engine
                    .get_where_clause(symbol_id)
                    .await
                    .predicates()
                    .map(|predicate| predicate.kind().clone()),
            );
        }
    }
    engine.intern_unsized(givens)
}

#[distributed_slice(RAY_PROGRAM)]
static GIVENS_EXECUTOR: Registration<Config> = Registration::new::<Key, GivensExecutor>();

/// The given equalities at a site, saturated into rewrite rules for
/// normalization, and those its own where clause made conflict.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode, Query,
)]
#[value(SiteEqualities)]
#[extend(by_val, name = get_site_equalities)]
pub struct EqualitiesKey {
    pub site: GlobalSymbolID,
}

/// The value of [`EqualitiesKey`].
#[derive(Debug, Clone, PartialEq, Eq, StableHash, Encode, Decode)]
pub struct SiteEqualities {
    equalities: Interned<GivenEqualities>,
    conflicts: Interned<[ConflictingEquality]>,
}

impl SiteEqualities {
    #[must_use]
    pub const fn equalities(&self) -> &Interned<GivenEqualities> { &self.equalities }

    /// The conflicts that the site's own where clause introduces.
    #[must_use]
    pub fn conflicts(&self) -> impl ExactSizeIterator<Item = &ConflictingEquality> {
        self.conflicts.iter()
    }
}

/// A where-clause equality that implies two types are equal when they never
/// can be.
#[derive(Debug, Clone, PartialEq, Eq, StableHash, Encode, Decode, Identifiable)]
pub struct ConflictingEquality {
    span: RelativeSpan,
    implied: AssociatedTypeEquality,
}

impl Report for ConflictingEquality {
    async fn report(&self, engine: &TrackedEngine) -> Rendered<ByteIndex> {
        Rendered::builder()
            .message("conflicting type equality in where clause")
            .primary_highlight(
                Highlight::builder()
                    .span(engine.to_absolute_span(&self.span).await)
                    .message(format!(
                        "this implies that `{}` equals `{}`, which can never hold",
                        self.implied.left().display(engine).await,
                        self.implied.right().display(engine).await,
                    ))
                    .build(),
            )
            .build()
    }
}

#[executor(config = Config)]
pub async fn equalities_executor(
    &EqualitiesKey { site }: &EqualitiesKey,
    engine: &TrackedEngine,
) -> SiteEqualities {
    // Enclosing scopes come first, so a conflict blames the inner clause.
    let inherited = match engine.get_parent_global(site).await {
        Some(parent) => Some(engine.get_site_equalities(parent).await.equalities),
        None => None,
    };
    if !engine.get_symbol_kind(site).await.has_where_clause() {
        return SiteEqualities {
            equalities: inherited.unwrap_or_else(|| engine.intern(GivenEqualities::default())),
            conflicts: engine.intern_unsized([]),
        };
    }

    let mut equalities =
        inherited.map_or_else(GivenEqualities::default, |equalities| equalities.as_ref().clone());

    let mut conflicts = Vec::new();

    for predicate in engine.get_where_clause(site).await.predicates() {
        let Some(equality) = predicate.kind().as_equality() else { continue };
        conflicts.extend(
            equalities
                .add(equality.clone(), engine)
                .await
                .into_iter()
                .map(|implied| ConflictingEquality { span: predicate.span(), implied }),
        );
    }

    SiteEqualities {
        equalities: engine.intern(equalities),
        conflicts: engine.intern_unsized(conflicts),
    }
}

/// Saturates the equalities among `givens`; see [`GivenEqualities::saturate`].
pub(crate) fn saturate_equalities<'x>(
    givens: &'x [PredicateKind],
    engine: &'x TrackedEngine,
) -> impl Future<Output = GivenEqualities> + Send + 'x {
    GivenEqualities::saturate(givens.iter().filter_map(PredicateKind::as_equality).cloned(), engine)
}

#[distributed_slice(RAY_PROGRAM)]
static EQUALITIES_EXECUTOR: Registration<Config> =
    Registration::new::<EqualitiesKey, EqualitiesExecutor>();
