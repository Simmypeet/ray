use bon::Builder;
use derive_more::From;
use qbice::{Decode, Encode, Identifiable, StableHash};
use rayc_diagnostic::{ByteIndex, Codable, Explain, Explanation, Highlight, Report};
use rayc_lexical::tree::RelativeSpan;
use rayc_qbice::TrackedEngine;
use rayc_solver::explain::UnsatisfiedPredicate;
use rayc_symbol::source_map::to_absolute_span;

#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    StableHash,
    Encode,
    Decode,
    Identifiable,
    Builder,
    Codable,
)]
pub struct NotAllPathsReturnValue {
    span: RelativeSpan,
}

impl Explain for NotAllPathsReturnValue {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        Explanation::builder()
            .message("not all paths return a value")
            .primary_highlight(
                Highlight::builder()
                    .span(engine.to_absolute_span(&self.span).await)
                    .message("this function can reach its end without returning a value")
                    .build(),
            )
            .build()
    }
}

/// A marker predicate that depends on a coroutine does not hold once the saved
/// locals of the coroutine are known.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode, Codable)]
pub struct UnsatisfiedCoroutineMarker(UnsatisfiedPredicate);

impl UnsatisfiedCoroutineMarker {
    pub(crate) const fn new(unsatisfied: UnsatisfiedPredicate) -> Self { Self(unsatisfied) }
}

impl Explain for UnsatisfiedCoroutineMarker {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        self.0.explain(engine).await
    }
}

/// A diagnostic found while building the IR of a definition.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    StableHash,
    Encode,
    Decode,
    Identifiable,
    From,
    Report,
)]
#[allow(clippy::large_enum_variant)]
pub enum Diagnostic {
    NotAllPathsReturnValue(NotAllPathsReturnValue),
    Memory(rayc_memory::Diagnostic),

    UnsatisfiedCoroutineMarker(UnsatisfiedCoroutineMarker),
}
