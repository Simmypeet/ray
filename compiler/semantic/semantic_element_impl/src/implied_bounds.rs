use qbice::{Decode, Encode, Identifiable, StableHash};
use rayc_diagnostic::{ByteIndex, Highlight, Rendered, Report};
use rayc_qbice::TrackedEngine;
use rayc_resolution::Obligation;
use rayc_symbol::{
    GlobalSymbolID,
    name::get_qualified_name,
    source_map::to_absolute_span,
    span::get_span,
    symbol_kind::{SymbolKind, get_symbol_kind},
};
use rayc_type::where_clause::{Predicate, PredicateOrigin};

use self::{
    collect::ImpliedCollector, fixed_point::get_inferred_bounds, header::get_header_obligations,
};

mod collect;
mod fixed_point;
mod header;

/// How a kind of declaration gets its implied bounds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Source {
    /// Read off its own header in one pass.
    Header,

    /// Inferred with every struct, enum and effect of its target.
    Inferred,
}

impl Source {
    const fn of(kind: SymbolKind) -> Option<Self> {
        match kind {
            SymbolKind::Def
            | SymbolKind::TraitDef
            | SymbolKind::InstanceDef
            | SymbolKind::Instance => Some(Self::Header),

            SymbolKind::Struct | SymbolKind::Enum | SymbolKind::Effect => Some(Self::Inferred),

            // An operation's bounds belong to its effect.
            SymbolKind::EffectOperation
            | SymbolKind::ExternDef
            | SymbolKind::InstanceType
            | SymbolKind::Marker
            | SymbolKind::MarkerImplementation
            | SymbolKind::Module
            | SymbolKind::Trait
            | SymbolKind::TraitType
            | SymbolKind::Variant => None,
        }
    }
}

/// Returns the bounds implied by a declaration's well-formedness.
pub async fn implied_bounds(symbol_id: GlobalSymbolID, engine: &TrackedEngine) -> Vec<Predicate> {
    match Source::of(engine.get_symbol_kind(symbol_id).await) {
        Some(Source::Header) => {
            let obligations = engine.get_header_obligations(symbol_id).await;
            let mut collector = ImpliedCollector::new(engine);
            for obligation in obligations.iter() {
                collector.collect(obligation).await;
            }
            collector
                .into_parts()
                .into_iter()
                .map(|(kind, span)| Predicate::new(kind, span, PredicateOrigin::Implied))
                .collect()
        }

        Some(Source::Inferred) => engine
            .get_inferred_bounds(symbol_id)
            .await
            .expect("every struct, enum and effect has inferred bounds")
            .predicates()
            .cloned()
            .collect(),

        None => Vec::new(),
    }
}

/// Returns the diagnostic for a struct, enum or effect whose implied bounds
/// never settled.
pub async fn unsettled_implied_bounds(
    symbol_id: GlobalSymbolID,
    engine: &TrackedEngine,
) -> Option<UnsettledImpliedBounds> {
    let kind = engine.get_symbol_kind(symbol_id).await;
    if Source::of(kind) != Some(Source::Inferred) {
        return None;
    }

    let bounds = engine.get_inferred_bounds(symbol_id).await?;
    (!bounds.is_settled()).then_some(UnsettledImpliedBounds { symbol_id })
}

/// Returns whether an obligation checks the where clause of a symbol whose
/// implied bounds never settled.
pub async fn names_unsettled(obligation: &Obligation, engine: &TrackedEngine) -> bool {
    match obligation {
        Obligation::WfCheck(check) => {
            unsettled_implied_bounds(check.symbol_id(), engine).await.is_some()
        }
        Obligation::TraitRefCheck(_) | Obligation::ReferenceWf(_) | Obligation::Agreement(_) => {
            false
        }
    }
}

/// Inference of a struct's, enum's or effect's implied bounds gave up while
/// they still grew.
#[derive(Debug, Clone, Copy, PartialEq, Eq, StableHash, Encode, Decode, Identifiable)]
pub struct UnsettledImpliedBounds {
    symbol_id: GlobalSymbolID,
}

impl Report for UnsettledImpliedBounds {
    async fn report(&self, engine: &TrackedEngine) -> Rendered<ByteIndex> {
        let name = engine.get_qualified_name(self.symbol_id).await;
        let span = engine.get_span(self.symbol_id).await.expect("an inferred owner has a span");

        Rendered::builder()
            .message(format!("the implied bounds of `{name}` do not settle"))
            .primary_highlight(Highlight::new(
                engine.to_absolute_span(&span).await,
                Some("its implied bounds keep growing".to_owned()),
            ))
            .help_message("a recursive use with ever-larger arguments keeps growing them")
            .build()
    }
}
