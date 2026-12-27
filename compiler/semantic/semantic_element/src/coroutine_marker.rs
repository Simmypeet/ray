use qbice::{Decode, Encode, StableHash};
use rayc_lexical::tree::RelativeSpan;
use rayc_symbol::GlobalSymbolID;
use rayc_type::where_clause::MarkerPredicate;

/// A marker predicate that is proved once the coroutine's saved locals are
/// known.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
pub struct CoroutineMarker {
    marker_predicate: MarkerPredicate,
    /// The span where the marker predicate is incurred, for diagnostics.
    span: RelativeSpan,
    /// The symbol ID that contains the where clause that incurred this marker
    /// predicate, for diagnostics.
    from_symbol_id: GlobalSymbolID,
}

impl CoroutineMarker {
    #[must_use]
    pub const fn new(
        marker_predicate: MarkerPredicate,
        span: RelativeSpan,
        from_symbol_id: GlobalSymbolID,
    ) -> Self {
        Self { marker_predicate, span, from_symbol_id }
    }

    /// Returns the marker predicate.
    #[must_use]
    pub const fn marker_predicate(&self) -> &MarkerPredicate { &self.marker_predicate }

    /// Returns the span where the marker predicate is incurred.
    #[must_use]
    pub const fn span(&self) -> RelativeSpan { self.span }

    /// Returns the symbol whose where clause incurred the marker predicate.
    #[must_use]
    pub const fn from_symbol_id(&self) -> GlobalSymbolID { self.from_symbol_id }
}
