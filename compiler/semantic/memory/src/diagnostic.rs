use bon::Builder;
use derive_more::From;
use qbice::{Decode, Encode, Identifiable, StableHash};
use rayc_diagnostic::{ByteIndex, Codable, Explain, Explanation, Highlight, Report};
use rayc_lexical::tree::RelativeSpan;
use rayc_qbice::TrackedEngine;
use rayc_solver::explain::UnsatisfiedPredicate;
use rayc_symbol::source_map::to_absolute_span;

#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode, Builder, Codable,
)]
pub struct UseAfterMove {
    use_span: RelativeSpan,
    move_spans: Vec<RelativeSpan>,
}

#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode, Builder, Codable,
)]
pub struct UseAfterPartialMove {
    use_span: RelativeSpan,
    move_spans: Vec<RelativeSpan>,
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode, Builder, Codable,
)]
pub struct UseBeforeInitialization {
    use_span: RelativeSpan,
}

/// An operation handler moves a value out of one of its captures.
///
/// The handlers of a `run` share their captures across every call, so no call
/// may move out of them, even if it puts a value back before returning.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode, Codable,
)]
pub struct MoveOutOfHandlerCapture {
    move_span: RelativeSpan,
    capture_span: RelativeSpan,
}

/// A value moved out of memory behind a reference (Rust E0507). The memory is
/// only borrowed, so it must still hold a value when the borrow ends.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode, Builder, Codable,
)]
pub struct MoveOutOfBorrow {
    move_span: RelativeSpan,
}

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
pub enum Diagnostic {
    UseAfterMove(UseAfterMove),
    UseAfterPartialMove(UseAfterPartialMove),
    UseBeforeInitialization(UseBeforeInitialization),
    MoveOutOfHandlerCapture(MoveOutOfHandlerCapture),
    MoveOutOfBorrow(MoveOutOfBorrow),

    UnsatisfiedDropPredicate(UnsatisfiedDropPredicate),
}

/// A value dropped at a site where its `Drop` instance, or a predicate of it,
/// does not hold.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode, Codable)]
pub struct UnsatisfiedDropPredicate(UnsatisfiedPredicate);

impl UnsatisfiedDropPredicate {
    pub(crate) const fn new(unsatisfied: UnsatisfiedPredicate) -> Self { Self(unsatisfied) }
}

impl Explain for UnsatisfiedDropPredicate {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        self.0.explain(engine).await
    }
}

async fn moved_value_explanation(
    engine: &TrackedEngine,
    use_span: &RelativeSpan,
    move_spans: &[RelativeSpan],
    partial: bool,
) -> Explanation<ByteIndex> {
    let related = futures::future::join_all(move_spans.iter().map(|span| async move {
        Highlight::builder()
            .span(engine.to_absolute_span(span).await)
            .message(if partial { "a component was moved here" } else { "value moved here" })
            .build()
    }))
    .await;

    Explanation::builder()
        .message(if partial { "use of partially moved value" } else { "use of moved value" })
        .primary_highlight(
            Highlight::builder()
                .span(engine.to_absolute_span(use_span).await)
                .message(if partial {
                    "value used here after one of its components was moved"
                } else {
                    "value used here after it was moved"
                })
                .build(),
        )
        .related(related)
        .build()
}

impl Explain for UseAfterMove {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        moved_value_explanation(engine, &self.use_span, &self.move_spans, false).await
    }
}

impl Explain for UseAfterPartialMove {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        moved_value_explanation(engine, &self.use_span, &self.move_spans, true).await
    }
}

impl Explain for UseBeforeInitialization {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        Explanation::builder()
            .message("use of value before initialization")
            .primary_highlight(
                Highlight::builder()
                    .span(engine.to_absolute_span(&self.use_span).await)
                    .message("value may be uninitialized here")
                    .build(),
            )
            .build()
    }
}

impl Explain for MoveOutOfHandlerCapture {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        Explanation::builder()
            .message("cannot move out of a value captured by an operation handler")
            .primary_highlight(
                Highlight::builder()
                    .span(engine.to_absolute_span(&self.move_span).await)
                    .message("value moved out here")
                    .build(),
            )
            .related(vec![
                Highlight::builder()
                    .span(engine.to_absolute_span(&self.capture_span).await)
                    .message("every call to the handler shares this captured value")
                    .build(),
            ])
            .build()
    }
}

impl Explain for MoveOutOfBorrow {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        Explanation::builder()
            .message("cannot move out of a borrow")
            .primary_highlight(
                Highlight::builder()
                    .span(engine.to_absolute_span(&self.move_span).await)
                    .message("value moved out of a reference here")
                    .build(),
            )
            .help_message("the value is only borrowed; borrow it instead of moving it")
            .build()
    }
}

impl UseAfterMove {
    pub(crate) const fn new(use_span: RelativeSpan, move_spans: Vec<RelativeSpan>) -> Self {
        Self { use_span, move_spans }
    }
}

impl UseAfterPartialMove {
    pub(crate) const fn new(use_span: RelativeSpan, move_spans: Vec<RelativeSpan>) -> Self {
        Self { use_span, move_spans }
    }
}

impl UseBeforeInitialization {
    pub(crate) const fn new(use_span: RelativeSpan) -> Self { Self { use_span } }
}

impl MoveOutOfHandlerCapture {
    pub(crate) const fn new(move_span: RelativeSpan, capture_span: RelativeSpan) -> Self {
        Self { move_span, capture_span }
    }
}
