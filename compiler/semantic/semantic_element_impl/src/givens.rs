//! Builds the where-clause predicates visible at a symbol: as written, the
//! saturated equalities, and the normalized givens.

use derive_more::From;
use linkme::distributed_slice;
use qbice::{
    Decode, Encode, Identifiable, Query, StableHash, executor, program::Registration,
    storage::intern::Interned,
};
use rayc_diagnostic::{ByteIndex, Codable, Explain, Explanation, Highlight, Report};
use rayc_lexical::tree::RelativeSpan;
use rayc_qbice::{Config, RAY_PROGRAM, TrackedEngine};
use rayc_solver::outlives::OutlivesEnvironment;
use rayc_symbol::{
    GlobalSymbolID,
    parent::{get_parent_global, scope_walker},
    source_map::to_absolute_span,
    symbol_kind::get_symbol_kind,
};
use rayc_type::{
    constraint::outlives::OutlivesConstraints,
    refined::LifetimeErasable as _,
    rewrite::SaturatedEqualities,
    ty::Ty,
    where_clause::{
        AmbientKey, AssociatedTypeEquality, Givens, GivensKey, OutlivesPredicate, PredicateKind,
        get_where_clause_with_implied_bounds,
    },
};

use crate::{
    build::{Build, DiagnosticKey, Output},
    register_build,
};

#[executor(config = Config)]
async fn ambient_predicates_executor(
    &AmbientKey { symbol_id }: &AmbientKey,
    engine: &TrackedEngine,
) -> Interned<[PredicateKind]> {
    let mut predicates = Vec::new();
    let mut scopes = engine.scope_walker(symbol_id);

    while let Some(scope_id) = scopes.next().await {
        let scope_id = symbol_id.target_id.make_global(scope_id);
        if engine.get_symbol_kind(scope_id).await.has_where_clause() {
            predicates.extend(
                engine
                    .get_where_clause_with_implied_bounds(scope_id)
                    .await
                    .predicates()
                    .map(|predicate| predicate.kind().clone()),
            );
        }
    }

    engine.intern_unsized(predicates)
}

#[distributed_slice(RAY_PROGRAM)]
static AMBIENT_PREDICATES_EXECUTOR: Registration<Config> =
    Registration::new::<AmbientKey, AmbientPredicatesExecutor>();

/// A where-clause equality that implies two types are equal when they never
/// can be.
#[derive(Debug, Clone, PartialEq, Eq, StableHash, Encode, Decode, Identifiable, Codable)]
pub struct ConflictingEquality {
    span: RelativeSpan,
    implied: AssociatedTypeEquality,
}

impl Explain for ConflictingEquality {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        Explanation::builder()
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

/// Lifetime relations that a where-clause predicate needs its where clause to
/// state.
#[derive(Debug, Clone, PartialEq, Eq, StableHash, Encode, Decode, Identifiable)]
struct RequiredRelations {
    span: RelativeSpan,
    required: OutlivesConstraints,
}

/// The given equalities visible at a symbol, saturated, and the lifetime
/// relations its own where clause needs for them.
#[derive(Debug, Clone, PartialEq, Eq, StableHash, Encode, Decode, Identifiable)]
pub(crate) struct SaturatedGivens {
    equalities: Interned<SaturatedEqualities>,
    required: Interned<[RequiredRelations]>,
}

/// Retrieves the [`SaturatedGivens`] of a symbol, which [`GivensKey`] builds
/// on.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode, Query,
)]
#[value(SaturatedGivens)]
pub(crate) struct SaturatedGivensKey {
    pub(crate) symbol_id: GlobalSymbolID,
}

impl Build for SaturatedGivensKey {
    type Diagnostic = ConflictingEquality;

    async fn execute(engine: &TrackedEngine, &Self { symbol_id }: &Self) -> Output<Self> {
        // Enclosing scopes come first, so a conflict blames the inner clause.
        let inherited = match engine.get_parent_global(symbol_id).await {
            Some(parent) => Some(engine.query(&Self { symbol_id: parent }).await.equalities),
            None => None,
        };

        if !engine.get_symbol_kind(symbol_id).await.has_where_clause() {
            let equalities =
                inherited.unwrap_or_else(|| engine.intern(SaturatedEqualities::default()));
            let required = engine.intern_unsized([]);
            return Output::new(SaturatedGivens { equalities, required }, engine);
        }

        let mut equalities = inherited
            .map_or_else(SaturatedEqualities::default, |equalities| equalities.as_ref().clone());

        let mut conflicts = Vec::new();
        let mut required_relations = Vec::new();

        for predicate in engine.get_where_clause_with_implied_bounds(symbol_id).await.predicates() {
            let Some(equality) = predicate.kind().as_equality() else { continue };
            let span = predicate.span();
            let (conflicted, required) = equalities.add(equality.clone(), engine).await;

            conflicts.extend(
                conflicted.into_iter().map(|implied| ConflictingEquality { span, implied }),
            );

            if !required.is_empty() {
                required_relations.push(RequiredRelations { span, required });
            }
        }

        let item = SaturatedGivens {
            equalities: engine.intern(equalities),
            required: engine.intern_unsized(required_relations),
        };

        Output::new_with(item, conflicts, Vec::new(), engine)
    }
}

register_build!(SaturatedGivensKey);

/// A predicate whose normalization, saturation or agreement relates lifetimes
/// that no where clause relates.
#[derive(Debug, Clone, PartialEq, Eq, StableHash, Encode, Decode, Identifiable, Codable)]
pub struct UnstatedLifetimeRelation {
    span: RelativeSpan,
    required: Vec<OutlivesPredicate>,
    cause: RelationCause,
}

/// What makes a predicate relate lifetimes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, StableHash, Encode, Decode)]
enum RelationCause {
    Equalities,
    Agreement,
}

impl RelationCause {
    fn explain(self, required: &str) -> String {
        match self {
            Self::Equalities => {
                format!("together with the given equalities, this requires {required}")
            }
            Self::Agreement => format!("this agreement requires {required}"),
        }
    }
}

impl Explain for UnstatedLifetimeRelation {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        let mut required = Vec::with_capacity(self.required.len());
        for predicate in &self.required {
            required.push(format!(
                "`{}: {}`",
                predicate.lesser().display(engine).await,
                predicate.greater().display(engine).await
            ));
        }
        required.sort();
        let required = required.join(" and ");

        Explanation::builder()
            .message("where-clause predicate relates lifetimes that the where clause doesn't")
            .primary_highlight(
                Highlight::builder()
                    .span(engine.to_absolute_span(&self.span).await)
                    .message(self.cause.explain(&required))
                    .build(),
            )
            .help_message(format!("add {required} to the where clause"))
            .build()
    }
}

/// A `@linear` effect that the given equalities reduce to something other
/// than a row variable or an associated effect.
#[derive(Debug, Clone, PartialEq, Eq, StableHash, Encode, Decode, Identifiable, Codable)]
pub struct ReducedLinearEffect {
    span: RelativeSpan,
    written: Interned<Ty>,
    reduced: Interned<Ty>,
}

impl Explain for ReducedLinearEffect {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        Explanation::builder()
            .message("a `@linear` effect must stay opaque under the given equalities")
            .primary_highlight(
                Highlight::builder()
                    .span(engine.to_absolute_span(&self.span).await)
                    .message(format!(
                        "the given equalities reduce `{}` to `{}`, which is not an effect \
                         variable or an associated effect",
                        self.written.display(engine).await,
                        self.reduced.display(engine).await,
                    ))
                    .build(),
            )
            .build()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, StableHash, Encode, Decode, Identifiable, From, Report)]
pub enum Diagnostic {
    UnstatedLifetimeRelation(UnstatedLifetimeRelation),
    ReducedLinearEffect(ReducedLinearEffect),
}

impl Build for GivensKey {
    type Diagnostic = Diagnostic;

    async fn execute(engine: &TrackedEngine, &Self { symbol_id }: &Self) -> Output<Self> {
        let saturated = engine.query(&SaturatedGivensKey { symbol_id }).await;
        let equalities = &saturated.equalities;

        // Normalize every visible predicate. A given is a fact only once the
        // relations behind its normalization follow from other facts.
        let mut givens = Givens::default();
        let mut facts = Vec::new();
        let mut conditional_facts = Vec::new();
        let mut linear_errors = Vec::new();
        let mut requirements = saturated
            .required
            .iter()
            .map(|relations| {
                (relations.span, relations.required.clone(), RelationCause::Equalities)
            })
            .collect::<Vec<_>>();

        // Walks the scopes itself rather than reading `AmbientKey`, which
        // drops the spans.
        let mut scopes = engine.scope_walker(symbol_id);
        while let Some(scope_id) = scopes.next().await {
            let scope_id = symbol_id.target_id.make_global(scope_id);

            if !engine.get_symbol_kind(scope_id).await.has_where_clause() {
                continue;
            }

            for predicate in
                engine.get_where_clause_with_implied_bounds(scope_id).await.predicates()
            {
                if predicate.kind().is_equality() {
                    continue;
                }

                let (mut given, matched, conditional) =
                    equalities.normalize(predicate.kind(), engine).await;

                // reduction may expose a concrete row or new lifetimes
                if let (Some(written), Some(linear)) =
                    (predicate.kind().as_linear_effect(), given.as_linear_effect())
                {
                    if !linear.is_opaque() {
                        linear_errors.push(ReducedLinearEffect {
                            span: predicate.span(),
                            written: written.effect().clone(),
                            reduced: linear.effect().clone(),
                        });
                        continue;
                    }
                    given = PredicateKind::LinearEffect(
                        linear.erase_lifetime(engine).await.into_inner(),
                    );
                }

                let premises = matched.clone().union(conditional);

                if let Some(outlives) = given.as_outlives() {
                    if premises.is_empty() {
                        facts.push(outlives.clone());
                    } else {
                        conditional_facts.push((outlives.clone(), premises));
                    }
                }

                if !matched.is_empty() {
                    requirements.push((predicate.span(), matched, RelationCause::Equalities));
                }

                // an implied agreement is checked at the `+` that implies it
                // REVIEW: hmm?
                let required = givens.push(given, engine).await;
                if !required.is_empty() {
                    requirements.push((predicate.span(), required, RelationCause::Agreement));
                }
            }
        }

        for equality in equalities.associated_type_equalities() {
            let equality = PredicateKind::AssociatedTypeEquality(equality.clone());
            givens.push(equality, engine).await;
        }

        let environment =
            OutlivesEnvironment::with_conditional_facts(facts, conditional_facts, engine).await;

        let unstated = requirements.into_iter().filter_map(|(span, constraints, cause)| {
            let required = constraints
                .iter()
                .filter(|required| {
                    !environment.region_outlives(required.lesser(), required.greater())
                })
                .cloned()
                .collect::<Vec<_>>();

            (!required.is_empty()).then_some(UnstatedLifetimeRelation { span, required, cause })
        });
        let found =
            unstated.map(Diagnostic::from).chain(linear_errors.into_iter().map(Diagnostic::from));

        // An enclosing scope reports what it sees itself.
        let mut reported = Vec::new();
        let mut ancestor = engine.get_parent_global(symbol_id).await;

        while let Some(ancestor_id) = ancestor {
            let key = Self { symbol_id: ancestor_id };
            reported.extend(engine.query(&DiagnosticKey::new(key)).await.iter().cloned());
            ancestor = engine.get_parent_global(ancestor_id).await;
        }

        let introduced =
            found.filter(|diagnostic| !reported.contains(diagnostic)).collect::<Vec<_>>();

        // The givens drop the premises: every unproven one is reported here or
        // by an ancestor, so they all hold in an error-free program.
        Output::new_with(engine.intern(givens), introduced, Vec::new(), engine)
    }
}

register_build!(GivensKey);
