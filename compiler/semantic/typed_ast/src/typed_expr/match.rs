use qbice::{Decode, Encode, StableHash};
use rayc_lexical::tree::RelativeSpan;
use rayc_symbol::GlobalSymbolID;

use crate::name_binding::PatternProjection;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
pub struct VariantCheck {
    variant_id: GlobalSymbolID,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
pub enum CheckKind {
    Variant(VariantCheck),
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
pub struct Check {
    kind: CheckKind,
    projections: Vec<PatternProjection>,
    pattern_span: RelativeSpan,
}

impl Check {
    #[must_use]
    pub const fn new_variant_check(
        variant_id: GlobalSymbolID,
        projections: Vec<PatternProjection>,
        pattern_span: RelativeSpan,
    ) -> Self {
        Self { kind: CheckKind::Variant(VariantCheck { variant_id }), projections, pattern_span }
    }

    #[must_use]
    pub const fn pattern_span(&self) -> RelativeSpan { self.pattern_span }
}
