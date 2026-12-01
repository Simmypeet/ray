use qbice::{Decode, Encode, Identifiable, StableHash};
use rayc_diagnostic::{ByteIndex, Codable, Explain, Explanation, Highlight};
use rayc_lexical::tree::RelativeSpan;
use rayc_qbice::TrackedEngine;
use rayc_symbol::source_map::to_absolute_span;

#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    StableHash,
    Encode,
    Decode,
    Identifiable,
)]
pub enum InvalidExternSignatureKind {
    Polymorphic,
    UnitParameter,
    UnsupportedParameter,
    UnsupportedReturn,
}

#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    StableHash,
    Encode,
    Decode,
    Identifiable,
    Codable,
)]
pub struct InvalidExternSignature {
    kind: InvalidExternSignatureKind,
    span: RelativeSpan,
}

impl InvalidExternSignature {
    pub(crate) const fn new(kind: InvalidExternSignatureKind, span: RelativeSpan) -> Self {
        Self { kind, span }
    }
}

impl Explain for InvalidExternSignature {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        let message = match self.kind {
            InvalidExternSignatureKind::Polymorphic => "an extern definition cannot be polymorphic",
            InvalidExternSignatureKind::UnitParameter => {
                "unit is not allowed in an extern parameter"
            }
            InvalidExternSignatureKind::UnsupportedParameter => {
                "this type is not supported in an extern parameter"
            }
            InvalidExternSignatureKind::UnsupportedReturn => {
                "this type is not supported as an extern return type"
            }
        };
        Explanation::builder()
            .message(message)
            .primary_highlight(Highlight::new(engine.to_absolute_span(&self.span).await, None))
            .build()
    }
}
