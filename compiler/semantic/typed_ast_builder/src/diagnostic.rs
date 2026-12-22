use std::fmt::Write;

use bon::Builder;
use derive_more::From;
use qbice::{Decode, Encode, Identifiable, StableHash, storage::intern::Interned};
use rayc_diagnostic::{ByteIndex, Codable, Explain, Explanation, Highlight, Report};
use rayc_lexical::tree::RelativeSpan;
use rayc_qbice::TrackedEngine;
use rayc_solver::explain::{ExplainedGoal, UnsatisfiedLinearEffect, UnsatisfiedPredicate};
use rayc_symbol::{
    GlobalSymbolID,
    accessibility::Accessibility,
    name::{get_name, get_qualified_name},
    source_map::to_absolute_span,
    span::get_span,
    symbol_kind::get_symbol_kind,
};
use rayc_type::{
    constraint::ty_relate::TyRelate,
    poly_var::{GlobalPolyVarID, get_poly_var_map},
    ty::{Primitive, Ty},
};

use crate::tast_builder::constraint_solver::{EffectFlowSource, SubtypeSource};

#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode, Builder, Codable,
)]
pub struct UnboundName {
    name: Interned<str>,
    span: RelativeSpan,
}

impl Explain for UnboundName {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        let abs_span = engine.to_absolute_span(&self.span).await;

        Explanation::builder()
            .message(format!("unbound name `{}`", &*self.name))
            .primary_highlight(Highlight::builder().span(abs_span).build())
            .build()
    }
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode, Builder, Codable,
)]
pub struct SymbolNotCallable {
    name: GlobalSymbolID,
    span: RelativeSpan,
}

impl Explain for SymbolNotCallable {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        let qual_name = engine.get_qualified_name(self.name).await;
        let kind = engine.get_symbol_kind(self.name).await;

        let abs_span = engine.to_absolute_span(&self.span).await;

        Explanation::builder()
            .message(format!("symbol `{} {}` is not callable", kind.str(), qual_name))
            .primary_highlight(Highlight::builder().span(abs_span).build())
            .build()
    }
}

/// A path in an expression names a symbol that is not a value, such as a
/// function that is not called or an enum.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode, Builder, Codable,
)]
pub struct SymbolNotValue {
    symbol_id: GlobalSymbolID,
    span: RelativeSpan,
}

impl Explain for SymbolNotValue {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        let qual_name = engine.get_qualified_name(self.symbol_id).await;
        let kind = engine.get_symbol_kind(self.symbol_id).await;

        Explanation::builder()
            .message(format!("{} `{qual_name}` is not a value", kind.str()))
            .primary_highlight(
                Highlight::builder()
                    .span(engine.to_absolute_span(&self.span).await)
                    .message("expected a value")
                    .build(),
            )
            .build()
    }
}

/// A variant is constructed with arguments that do not match its payload:
/// one argument when it carries a payload, and no call at all when it does
/// not.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode, Builder, Codable,
)]
pub struct MismatchedVariantPayload {
    variant_id: GlobalSymbolID,

    /// Whether the variant declares a payload.
    has_payload: bool,

    /// The number of arguments the variant is called with, or `None` when it
    /// is not called.
    found: Option<usize>,

    span: RelativeSpan,
}

impl Explain for MismatchedVariantPayload {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        let qual_name = engine.get_qualified_name(self.variant_id).await;
        let name = engine.get_name(self.variant_id).await;

        let (message, help) = match (self.has_payload, self.found) {
            (true, None) => (
                format!("variant `{qual_name}` carries a payload"),
                format!("write `{}(value)` to construct it with its payload", &*name),
            ),
            (true, Some(found)) => (
                format!("variant `{qual_name}` expects 1 payload value, but {found} were provided"),
                format!(
                    "a payload of several values is a tuple: write `{}((first, second))`",
                    &*name
                ),
            ),
            (false, _) => (
                format!("variant `{qual_name}` carries no payload"),
                format!("write `{}` without parentheses to construct it", &*name),
            ),
        };

        Explanation::builder()
            .message(message)
            .primary_highlight(
                Highlight::builder().span(engine.to_absolute_span(&self.span).await).build(),
            )
            .help_message(help)
            .build()
    }
}

/// A field is accessed with type arguments, which only a symbol takes.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode, Builder, Codable,
)]
pub struct FieldTypeArguments {
    /// The arguments after the name of the field.
    span: RelativeSpan,
}

impl Explain for FieldTypeArguments {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        Explanation::builder()
            .message("a field takes no type arguments")
            .primary_highlight(
                Highlight::builder()
                    .span(engine.to_absolute_span(&self.span).await)
                    .message("remove these arguments")
                    .build(),
            )
            .build()
    }
}

/// The operand of a `coro` is not a call, so there is nothing to suspend.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode, Codable,
)]
pub struct CoroOperandNotCall {
    /// The operand of the `coro`.
    span: RelativeSpan,
}

impl CoroOperandNotCall {
    pub(crate) const fn new(span: RelativeSpan) -> Self { Self { span } }
}

impl Explain for CoroOperandNotCall {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        Explanation::builder()
            .message("`coro` expects a call")
            .primary_highlight(
                Highlight::builder()
                    .span(engine.to_absolute_span(&self.span).await)
                    .message("this is not a call")
                    .build(),
            )
            .help_message("write `coro f(arguments)` to suspend the call of `f` before it runs")
            .build()
    }
}

/// The operand of a `coro` is a call whose callee cannot be suspended yet.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode, Codable,
)]
pub struct UnsupportedCoroCallee {
    /// The call the `coro` is applied to.
    span: RelativeSpan,
}

impl UnsupportedCoroCallee {
    pub(crate) const fn new(span: RelativeSpan) -> Self { Self { span } }
}

impl Explain for UnsupportedCoroCallee {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        Explanation::builder()
            .message("`coro` is not supported on this call yet")
            .primary_highlight(
                Highlight::builder()
                    .span(engine.to_absolute_span(&self.span).await)
                    .message("a coroutine cannot be created from this call")
                    .build(),
            )
            .help_message("only a call of a named `def` or trait method can be suspended for now")
            .build()
    }
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode, Builder, Codable,
)]
pub struct MismatchedArgumentCount {
    calling_symbol: GlobalSymbolID,
    expected: usize,
    found: usize,
    span: RelativeSpan,

    /// The counts leave out the receiver of a method call.
    #[builder(default)]
    method: bool,
}

impl Explain for MismatchedArgumentCount {
    async fn explain(&self, parameter: &TrackedEngine) -> Explanation<ByteIndex> {
        let qual_name = parameter.get_qualified_name(self.calling_symbol).await;

        let abs_span = parameter.to_absolute_span(&self.span).await;

        Explanation::builder()
            .message(format!(
                "{} `{}` expects {} arguments, but {} were provided",
                if self.method { "method" } else { "function" },
                qual_name,
                self.expected,
                self.found
            ))
            .primary_highlight(Highlight::builder().span(abs_span).build())
            .build()
    }
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode, Builder, Codable,
)]
pub struct MismatchedIndirectArgumentCount {
    expected: usize,
    found: usize,
    span: RelativeSpan,
}

impl Explain for MismatchedIndirectArgumentCount {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        let abs_span = engine.to_absolute_span(&self.span).await;

        Explanation::builder()
            .message(format!(
                "callable expects {} arguments, but {} were provided",
                self.expected, self.found
            ))
            .primary_highlight(Highlight::builder().span(abs_span).build())
            .build()
    }
}

/// The operand of a `handle` is not the call of a continuation, so there is
/// nothing to resume.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode, Codable,
)]
pub struct HandleOperandNotCall {
    /// The operand of the `handle`.
    span: RelativeSpan,
}

impl HandleOperandNotCall {
    pub(crate) const fn new(span: RelativeSpan) -> Self { Self { span } }
}

impl Explain for HandleOperandNotCall {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        Explanation::builder()
            .message("`handle` expects the call of a continuation")
            .primary_highlight(
                Highlight::builder()
                    .span(engine.to_absolute_span(&self.span).await)
                    .message("this does not resume a continuation")
                    .build(),
            )
            .help_message(
                "write `handle continuation(value)` to resume a coroutine with `value`, or \
                 `handle coro call()` to start one",
            )
            .build()
    }
}

/// The callee of the call that a `handle` resumes is not a continuation.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode, Codable)]
pub struct HandleOperandNotContinuation {
    ty: Interned<Ty>,

    /// The callee of the call.
    span: RelativeSpan,
}

impl HandleOperandNotContinuation {
    pub(crate) const fn new(ty: Interned<Ty>, span: RelativeSpan) -> Self { Self { ty, span } }
}

impl Explain for HandleOperandNotContinuation {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        let ty = self.ty.display(engine).await;
        Explanation::builder()
            .message(format!("`handle` expects a continuation to resume, but found `{ty}`"))
            .primary_highlight(
                Highlight::builder()
                    .span(engine.to_absolute_span(&self.span).await)
                    .message("this is not a `core.Continuation`")
                    .build(),
            )
            .build()
    }
}

/// A `handle` resumes its continuation with more than one value.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode, Codable,
)]
pub struct MismatchedResumeValueCount {
    found: usize,

    /// The arguments of the call the `handle` resumes.
    span: RelativeSpan,
}

impl MismatchedResumeValueCount {
    pub(crate) const fn new(found: usize, span: RelativeSpan) -> Self { Self { found, span } }
}

impl Explain for MismatchedResumeValueCount {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        Explanation::builder()
            .message(format!(
                "a continuation is resumed with one value, but {} were provided",
                self.found
            ))
            .primary_highlight(
                Highlight::builder().span(engine.to_absolute_span(&self.span).await).build(),
            )
            .help_message("`handle continuation()` resumes with `()`")
            .build()
    }
}

/// The operations of an effect that a `handle` handles, but has no clause
/// for.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode, Codable)]
pub struct MissingHandleClause {
    operations: Vec<GlobalSymbolID>,

    /// The effect the clauses are written for.
    span: RelativeSpan,
}

impl MissingHandleClause {
    pub(crate) const fn new(operations: Vec<GlobalSymbolID>, span: RelativeSpan) -> Self {
        Self { operations, span }
    }
}

impl Explain for MissingHandleClause {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        let mut operations = Vec::with_capacity(self.operations.len());
        for operation in &self.operations {
            operations.push(format!("`{}`", engine.get_qualified_name(*operation).await));
        }
        let operations = operations.join(", ");
        let (message, highlight) = if self.operations.len() == 1 {
            (
                format!("missing clause for effect operation {operations}"),
                format!("add a clause for {operations}"),
            )
        } else {
            (
                format!("missing clauses for effect operations {operations}"),
                format!("add clauses for {operations}"),
            )
        };

        Explanation::builder()
            .message(message)
            .primary_highlight(
                Highlight::builder()
                    .span(engine.to_absolute_span(&self.span).await)
                    .message(highlight)
                    .build(),
            )
            .help_message("a `handle` handles every operation of the effects it names")
            .build()
    }
}

/// A `handle` has clauses for a linear effect, which it can only forward.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode, Codable,
)]
pub struct HandledLinearEffect {
    effect: GlobalSymbolID,
    span: RelativeSpan,
}

impl HandledLinearEffect {
    pub(crate) const fn new(effect: GlobalSymbolID, span: RelativeSpan) -> Self {
        Self { effect, span }
    }
}

impl Explain for HandledLinearEffect {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        let effect = engine.get_qualified_name(self.effect).await;

        Explanation::builder()
            .message(format!("linear effect `{effect}` cannot be handled by `handle`"))
            .primary_highlight(
                Highlight::builder()
                    .span(engine.to_absolute_span(&self.span).await)
                    .message("a `handle` can only forward this effect")
                    .build(),
            )
            .help_message("handle it with `run ... with`, or remove its clauses to forward it")
            .build()
    }
}

/// The clause of a `handle` that is written more than once.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode)]
pub enum DuplicatedHandleClause {
    /// The clause of an effect operation.
    Operation(GlobalSymbolID),

    /// The `return` clause.
    Return,
}

/// A `handle` has more than one clause for the same operation, or more than
/// one `return` clause.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode, Codable,
)]
pub struct DuplicateHandleClause {
    clause: DuplicatedHandleClause,
    original_span: RelativeSpan,
    duplicate_span: RelativeSpan,
}

impl DuplicateHandleClause {
    pub(crate) const fn new(
        clause: DuplicatedHandleClause,
        original_span: RelativeSpan,
        duplicate_span: RelativeSpan,
    ) -> Self {
        Self { clause, original_span, duplicate_span }
    }
}

impl Explain for DuplicateHandleClause {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        let message = match self.clause {
            DuplicatedHandleClause::Operation(operation) => format!(
                "duplicate clause for effect operation `{}`",
                engine.get_qualified_name(operation).await
            ),
            DuplicatedHandleClause::Return => "duplicate `return` clause".to_owned(),
        };

        Explanation::builder()
            .message(message)
            .primary_highlight(
                Highlight::builder()
                    .span(engine.to_absolute_span(&self.duplicate_span).await)
                    .message("duplicate clause")
                    .build(),
            )
            .related(vec![
                Highlight::builder()
                    .span(engine.to_absolute_span(&self.original_span).await)
                    .message("the first clause is here")
                    .build(),
            ])
            .build()
    }
}

/// A clause of a `handle` names something other than an effect operation.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode, Codable,
)]
pub struct HandleClauseNotOperation {
    /// The path the clause names.
    span: RelativeSpan,
}

impl HandleClauseNotOperation {
    pub(crate) const fn new(span: RelativeSpan) -> Self { Self { span } }
}

impl Explain for HandleClauseNotOperation {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        Explanation::builder()
            .message("a clause of a `handle` expects an effect operation")
            .primary_highlight(
                Highlight::builder()
                    .span(engine.to_absolute_span(&self.span).await)
                    .message("this is not an effect operation")
                    .build(),
            )
            .help_message(
                "write the operation as it is performed, as in `Effect.operation(value) resume k:`",
            )
            .build()
    }
}

/// An operation clause of a `handle` does not bind the parameters of its
/// operation.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode, Codable,
)]
pub struct MismatchedHandleClauseParameterCount {
    operation: GlobalSymbolID,

    /// How many parameters the operation declares.
    operation_parameters: usize,
    found: usize,
    span: RelativeSpan,
}

impl MismatchedHandleClauseParameterCount {
    pub(crate) const fn new(
        operation: GlobalSymbolID,
        operation_parameters: usize,
        found: usize,
        span: RelativeSpan,
    ) -> Self {
        Self { operation, operation_parameters, found, span }
    }
}

impl Explain for MismatchedHandleClauseParameterCount {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        let operation = engine.get_qualified_name(self.operation).await;
        Explanation::builder()
            .message(format!(
                "clause for `{operation}` expects {} parameters, but {} were provided",
                self.operation_parameters, self.found
            ))
            .primary_highlight(
                Highlight::builder().span(engine.to_absolute_span(&self.span).await).build(),
            )
            .help_message(
                "a clause binds the parameters of its operation; `resume k` after them names the \
                 continuation of the rest of the coroutine",
            )
            .build()
    }
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode, Builder, Codable,
)]
pub struct EmbeddedNulString {
    span: RelativeSpan,
}

#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode, Builder, Codable,
)]
pub struct MissingEffectOperationHandler {
    operations: Vec<GlobalSymbolID>,
    span: RelativeSpan,
}

impl Explain for MissingEffectOperationHandler {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        let mut operations = Vec::with_capacity(self.operations.len());
        for operation in &self.operations {
            operations.push(format!("`{}`", engine.get_qualified_name(*operation).await));
        }
        let operations = operations.join(", ");
        let (message, highlight) = if self.operations.len() == 1 {
            (
                format!("missing handler for effect operation {operations}"),
                format!("add a handler for {operations}"),
            )
        } else {
            (
                format!("missing handlers for effect operations {operations}"),
                format!("add handlers for {operations}"),
            )
        };

        Explanation::builder()
            .message(message)
            .primary_highlight(
                Highlight::builder()
                    .span(engine.to_absolute_span(&self.span).await)
                    .message(highlight)
                    .build(),
            )
            .build()
    }
}

#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode, Builder, Codable,
)]
pub struct ExtraneousEffectOperationHandler {
    effect: GlobalSymbolID,
    name: Interned<str>,
    span: RelativeSpan,
}

impl Explain for ExtraneousEffectOperationHandler {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        let effect = engine.get_qualified_name(self.effect).await;
        Explanation::builder()
            .message(format!("effect `{effect}` has no operation named `{}`", &*self.name))
            .primary_highlight(
                Highlight::builder().span(engine.to_absolute_span(&self.span).await).build(),
            )
            .build()
    }
}

#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode, Builder, Codable,
)]
pub struct DuplicateEffectOperationHandler {
    name: Interned<str>,
    original_span: RelativeSpan,
    duplicate_span: RelativeSpan,
}

impl Explain for DuplicateEffectOperationHandler {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        Explanation::builder()
            .message(format!("duplicate handler for effect operation `{}`", &*self.name))
            .primary_highlight(
                Highlight::builder()
                    .span(engine.to_absolute_span(&self.duplicate_span).await)
                    .message("duplicate handler")
                    .build(),
            )
            .related(vec![
                Highlight::builder()
                    .span(engine.to_absolute_span(&self.original_span).await)
                    .message("the first handler is here")
                    .build(),
            ])
            .build()
    }
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode, Builder, Codable,
)]
pub struct MismatchedEffectOperationHandlerParameterCount {
    operation: GlobalSymbolID,
    expected: usize,
    found: usize,
    span: RelativeSpan,
}

impl Explain for MismatchedEffectOperationHandlerParameterCount {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        let operation = engine.get_qualified_name(self.operation).await;
        Explanation::builder()
            .message(format!(
                "handler for `{operation}` expects {} parameters, but {} were provided",
                self.expected, self.found
            ))
            .primary_highlight(
                Highlight::builder().span(engine.to_absolute_span(&self.span).await).build(),
            )
            .build()
    }
}

impl Explain for EmbeddedNulString {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        Explanation::builder()
            .message("a C string literal must not contain an embedded NUL byte")
            .primary_highlight(
                Highlight::builder().span(engine.to_absolute_span(&self.span).await).build(),
            )
            .build()
    }
}

/// A numeric literal whose value exceeds `u128`, so it fits in no type.
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode, Builder, Codable,
)]
pub struct NumericLiteralTooLarge {
    literal: Interned<str>,
    span: RelativeSpan,
}

impl Explain for NumericLiteralTooLarge {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        Explanation::builder()
            .message(format!(
                "the numeric literal `{}` is too large to fit in any numeric type",
                &*self.literal
            ))
            .primary_highlight(
                Highlight::builder().span(engine.to_absolute_span(&self.span).await).build(),
            )
            .build()
    }
}

/// A numeric literal whose value does not fit in its type, e.g. `300u8`.
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode, Builder, Codable,
)]
pub struct NumericLiteralOutOfRange {
    literal: Interned<str>,
    primitive: Primitive,
    max: Option<u128>,
    span: RelativeSpan,
}

impl Explain for NumericLiteralOutOfRange {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        let mut message = format!(
            "the numeric literal `{}` does not fit in type `{}`",
            &*self.literal,
            self.primitive.keyword()
        );
        if let Some(max) = self.max {
            let _ = write!(message, ", whose maximum value is {max}");
        }

        Explanation::builder()
            .message(message)
            .primary_highlight(
                Highlight::builder().span(engine.to_absolute_span(&self.span).await).build(),
            )
            .build()
    }
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode, Builder, Codable,
)]
pub struct TypeMustBeKnownAtThisPoint {
    span: RelativeSpan,
}

impl Explain for TypeMustBeKnownAtThisPoint {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        let abs_span = engine.to_absolute_span(&self.span).await;

        Explanation::builder()
            .message("type must be known at this point")
            .primary_highlight(
                Highlight::builder()
                    .span(abs_span)
                    .message("consider annotating the explicit type for this expression")
                    .build(),
            )
            .build()
    }
}

/// What a [`TypeAnnotationRequired`] diagnostic points at.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode)]
pub enum TypeAnnotationSubject {
    /// A name binding whose type can be annotated, such as a `let` variable.
    NameBinding(Interned<str>),

    /// A closure parameter, whose type cannot be annotated.
    ClosureParameter(Interned<str>),

    /// A type parameter that an instantiation site, such as a call or a struct
    /// initialization, leaves undetermined.
    TypeParameter(GlobalPolyVarID),

    /// An expression whose type flows into no name binding.
    Expression,
}

impl TypeAnnotationSubject {
    /// The noun phrase naming the subject in a rendered diagnostic.
    async fn description(&self, engine: &TrackedEngine) -> String {
        match self {
            Self::NameBinding(name) | Self::ClosureParameter(name) => {
                format!("the type of `{}`", &**name)
            }
            Self::TypeParameter(poly_var_id) => {
                let poly_var_map = engine.get_poly_var_map(poly_var_id.parent_id()).await;
                let poly_var = &poly_var_map[poly_var_id.id()];
                let owner = engine.get_qualified_name(poly_var_id.parent_id()).await;

                // A generated callable type has no name the program can refer
                // to.
                if poly_var.is_source() {
                    format!("the type parameter `{}` of `{owner}`", &**poly_var.name())
                } else {
                    format!("the callable type of a parameter of `{owner}`")
                }
            }
            Self::Expression => "the type of this expression".to_owned(),
        }
    }

    /// How the program can determine the type of the subject.
    async fn advice(&self, engine: &TrackedEngine) -> String {
        match self {
            Self::NameBinding(name) => format!("consider giving `{}` an explicit type", &**name),
            Self::ClosureParameter(_) => "the type of a closure parameter is inferred from how \
                                          the closure is called"
                .to_owned(),
            Self::TypeParameter(poly_var_id) => {
                let poly_var_map = engine.get_poly_var_map(poly_var_id.parent_id()).await;
                let owner = engine.get_qualified_name(poly_var_id.parent_id()).await;

                if poly_var_map[poly_var_id.id()].is_source() {
                    format!("consider providing the type arguments of `{owner}` explicitly")
                } else {
                    "the callable type is inferred from the argument passed for this parameter"
                        .to_owned()
                }
            }
            Self::Expression => {
                "consider binding this expression to a variable with an explicit type".to_owned()
            }
        }
    }

    /// Where the subject is declared, when that is elsewhere than the
    /// reported site.
    async fn declaration(&self, engine: &TrackedEngine) -> Option<Highlight<ByteIndex>> {
        match self {
            Self::TypeParameter(poly_var_id) => {
                let poly_var_map = engine.get_poly_var_map(poly_var_id.parent_id()).await;
                let poly_var = &poly_var_map[poly_var_id.id()];
                let message = if poly_var.is_source() {
                    "type parameter declared here"
                } else {
                    "callable parameter declared here"
                };

                Some(
                    Highlight::builder()
                        .span(engine.to_absolute_span(&poly_var.span()).await)
                        .message(message)
                        .build(),
                )
            }
            Self::NameBinding(_) | Self::ClosureParameter(_) | Self::Expression => None,
        }
    }
}

/// A type that the constraints did not determine, so the program must
/// annotate it explicitly.
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode, Builder, Codable,
)]
pub struct TypeAnnotationRequired {
    subject: TypeAnnotationSubject,

    /// The type of the subject, with the undetermined parts left as
    /// inferences.
    ty: Interned<Ty>,

    span: RelativeSpan,
}

impl Explain for TypeAnnotationRequired {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        let subject = self.subject.description(engine).await;
        let advice = self.subject.advice(engine).await;

        // A partially inferred type is shown, since it tells which part of the
        // type is missing.
        let help = if self.ty.as_inference().is_some() {
            advice
        } else {
            format!("{subject} is only known to be `{}`; {advice}", self.ty.display(engine).await)
        };

        Explanation::builder()
            .message("type annotation required")
            .primary_highlight(
                Highlight::builder()
                    .span(engine.to_absolute_span(&self.span).await)
                    .message(format!("cannot infer {subject}"))
                    .build(),
            )
            .related(self.subject.declaration(engine).await.into_iter().collect())
            .help_message(help)
            .build()
    }
}

#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode, Builder, Codable,
)]
pub struct ExpectedTupleType {
    ty: Interned<Ty>,
    span: RelativeSpan,
}

#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode, Builder, Codable,
)]
pub struct ExpectedStructType {
    ty: Interned<Ty>,
    span: RelativeSpan,
}

#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode, Builder, Codable,
)]
pub struct ExpectedPointerType {
    ty: Interned<Ty>,
    span: RelativeSpan,
}

impl Explain for ExpectedPointerType {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        let abs_span = engine.to_absolute_span(&self.span).await;

        Explanation::builder()
            .message(format!(
                "expected a pointer or reference type, but found `{}`",
                self.ty.display(engine).await
            ))
            .primary_highlight(Highlight::builder().span(abs_span).build())
            .build()
    }
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode, Builder, Codable,
)]
pub struct UnsafeCallOutsideUnsafe {
    callee: GlobalSymbolID,
    span: RelativeSpan,
}

impl Explain for UnsafeCallOutsideUnsafe {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        // An impl has no name of its own to qualify its methods with.
        let callee = engine.get_name(self.callee).await;
        Explanation::builder()
            .message(format!("call to unsafe function `{}` requires `unsafe`", &*callee))
            .primary_highlight(
                Highlight::builder()
                    .span(engine.to_absolute_span(&self.span).await)
                    .message("call to unsafe function")
                    .build(),
            )
            .help_message(
                "the function relies on guarantees it cannot check; wrap the call in `unsafe`",
            )
            .build()
    }
}

impl MethodNameUse {
    fn help(self, name: &str) -> String {
        match self {
            Self::AssociatedFunction => format!(
                "`{name}` is an associated function; call it through the type, without a receiver"
            ),
            Self::Field => format!(
                "`{name}` is a field; to call it, put its access in parentheses: \
                 `(value.{name})(...)`"
            ),
            Self::Nothing => "an extension method is only found when its name is declared in or \
                              imported into this module"
                .to_owned(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
pub enum LvalueOperation {
    Assignment,
    Reference,
    MutableReference,
}

impl LvalueOperation {
    #[must_use]
    pub const fn is_mutable(&self) -> bool {
        matches!(self, Self::MutableReference | Self::Assignment)
    }

    const fn description(self) -> &'static str {
        match self {
            Self::Assignment => "assignment",
            Self::Reference => "reference-of operation",
            Self::MutableReference => "mutable reference-of operation",
        }
    }
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode, Builder, Codable,
)]
pub struct ExpectedLvalue {
    operation: LvalueOperation,
    span: RelativeSpan,
}

impl Explain for ExpectedLvalue {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        let abs_span = engine.to_absolute_span(&self.span).await;

        Explanation::builder()
            .message(format!("{} requires an lvalue", self.operation.description()))
            .primary_highlight(
                Highlight::builder()
                    .span(abs_span)
                    .message("this expression is not addressable")
                    .build(),
            )
            .build()
    }
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode, Builder, Codable,
)]
pub struct ImmutableLvalue {
    operation: LvalueOperation,
    span: RelativeSpan,
}

impl Explain for ImmutableLvalue {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        let abs_span = engine.to_absolute_span(&self.span).await;

        Explanation::builder()
            .message(format!("{} requires a mutable lvalue", self.operation.description()))
            .primary_highlight(
                Highlight::builder()
                    .span(abs_span)
                    .message("this destination is immutable")
                    .build(),
            )
            .build()
    }
}

impl Explain for ExpectedTupleType {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        let abs_span = engine.to_absolute_span(&self.span).await;

        Explanation::builder()
            .message(format!(
                "expected a tuple type, but found `{}`",
                self.ty.display(engine).await
            ))
            .primary_highlight(Highlight::builder().span(abs_span).build())
            .build()
    }
}

impl Explain for ExpectedStructType {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        let abs_span = engine.to_absolute_span(&self.span).await;

        Explanation::builder()
            .message(format!(
                "expected a struct type, but found `{}`",
                self.ty.display(engine).await
            ))
            .primary_highlight(Highlight::builder().span(abs_span).build())
            .build()
    }
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode, Builder, Codable,
)]
pub struct OutOfBoundsTupleIndex {
    span: RelativeSpan,

    /// The index, or `None` if it is too large to fit in a `usize`.
    index: Option<usize>,
    tuple_len: usize,
}

impl Explain for OutOfBoundsTupleIndex {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        let abs_span = engine.to_absolute_span(&self.span).await;
        let index = self.index.map_or_else(String::new, |index| format!(" {index}"));

        Explanation::builder()
            .message(format!(
                "tuple index{index} is out of bounds for tuple of length {}",
                self.tuple_len
            ))
            .primary_highlight(Highlight::builder().span(abs_span).build())
            .build()
    }
}

#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode, Builder, Codable,
)]
pub struct DuplicateNameBinding {
    existing_name_binding: RelativeSpan,
    new_name_binding: RelativeSpan,
    new_name: Interned<str>,
}

impl Explain for DuplicateNameBinding {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        let existing_abs_span = engine.to_absolute_span(&self.existing_name_binding).await;
        let new_abs_span = engine.to_absolute_span(&self.new_name_binding).await;

        Explanation::builder()
            .message(format!("duplicate name binding for `{}`", &*self.new_name))
            .primary_highlight(
                Highlight::builder()
                    .span(new_abs_span)
                    .message("this name binding is a duplicate")
                    .build(),
            )
            .related(vec![
                Highlight::builder()
                    .span(existing_abs_span)
                    .message("the existing name binding is here")
                    .build(),
            ])
            .build()
    }
}

#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode, Builder, Codable,
)]
pub struct DuplicateStructFieldInitialization {
    name: Interned<str>,
    original_span: RelativeSpan,
    duplicate_span: RelativeSpan,
}

impl Explain for DuplicateStructFieldInitialization {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        Explanation::builder()
            .message(format!("duplicate initialization for struct field `{}`", &*self.name))
            .primary_highlight(
                Highlight::builder()
                    .span(engine.to_absolute_span(&self.duplicate_span).await)
                    .message("this field is initialized more than once")
                    .build(),
            )
            .related(vec![
                Highlight::builder()
                    .span(engine.to_absolute_span(&self.original_span).await)
                    .message("the first initialization is here")
                    .build(),
            ])
            .build()
    }
}

#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode, Builder, Codable,
)]
pub struct UnknownStructField {
    struct_id: GlobalSymbolID,
    name: Interned<str>,
    span: RelativeSpan,
}

impl Explain for UnknownStructField {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        let struct_name = engine.get_qualified_name(self.struct_id).await;
        Explanation::builder()
            .message(format!("struct `{struct_name}` has no field named `{}`", &*self.name))
            .primary_highlight(
                Highlight::builder()
                    .span(engine.to_absolute_span(&self.span).await)
                    .message("unknown struct field")
                    .build(),
            )
            .build()
    }
}

/// A method call whose name names no method of the receiver's type.
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode, Builder, Codable,
)]
pub struct NoSuchMethod {
    ty: Interned<Ty>,
    name: Interned<str>,
    span: RelativeSpan,
    named: MethodNameUse,
}

/// What the name of a method call names instead of a method.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
pub enum MethodNameUse {
    /// An associated function, which takes no `self`.
    AssociatedFunction,
    Field,
    Nothing,
}

impl Explain for NoSuchMethod {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        Explanation::builder()
            .message(format!(
                "no method named `{}` for type `{}`",
                &*self.name,
                self.ty.display(engine).await
            ))
            .primary_highlight(
                Highlight::builder()
                    .span(engine.to_absolute_span(&self.span).await)
                    .message("method not found")
                    .build(),
            )
            .help_message(self.named.help(&self.name))
            .build()
    }
}

/// A method call whose only method is not accessible from the call.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode, Builder, Codable,
)]
pub struct InaccessibleMethod {
    method_id: GlobalSymbolID,
    span: RelativeSpan,
}

impl Explain for InaccessibleMethod {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        let name = engine.get_name(self.method_id).await;
        let mut related = Vec::new();
        if let Some(span) = engine.get_span(self.method_id).await {
            related.push(
                Highlight::builder()
                    .span(engine.to_absolute_span(&span).await)
                    .message("the method is declared here")
                    .build(),
            );
        }

        Explanation::builder()
            .message(format!("method `{}` is private", &*name))
            .primary_highlight(
                Highlight::builder().span(engine.to_absolute_span(&self.span).await).build(),
            )
            .related(related)
            .build()
    }
}

/// A method call whose name names more than one method of the receiver's
/// type.
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode, Builder, Codable,
)]
pub struct AmbiguousMethodCall {
    name: Interned<str>,
    span: RelativeSpan,
    candidates: Vec<GlobalSymbolID>,
}

impl Explain for AmbiguousMethodCall {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        let mut related = Vec::new();
        for candidate in &self.candidates {
            if let Some(span) = engine.get_span(*candidate).await {
                related.push(
                    Highlight::builder()
                        .span(engine.to_absolute_span(&span).await)
                        .message("a candidate is declared here")
                        .build(),
                );
            }
        }

        Explanation::builder()
            .message(format!("the method call `{}` is ambiguous", &*self.name))
            .primary_highlight(
                Highlight::builder().span(engine.to_absolute_span(&self.span).await).build(),
            )
            .related(related)
            .help_message("import one of them under another name with `as` and call that name")
            .build()
    }
}

/// A struct field accessed or initialized from a site it is not accessible
/// from.
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode, Builder, Codable,
)]
pub struct InaccessibleStructField {
    struct_id: GlobalSymbolID,
    name: Interned<str>,
    span: RelativeSpan,
    field_span: RelativeSpan,
    accessibility: Accessibility,
}

impl Explain for InaccessibleStructField {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        let struct_name = engine.get_qualified_name(self.struct_id).await;
        let help_message = match self.accessibility {
            Accessibility::Public => None,
            Accessibility::Scoped(scope) => Some(format!(
                "`{}` is only accessible within `{}`; declare it with `pub` to make it public",
                &*self.name,
                engine.get_qualified_name(scope).await
            )),
        };

        Explanation::builder()
            .message(format!(
                "field `{}` of struct `{struct_name}` is not accessible here",
                &*self.name
            ))
            .primary_highlight(
                Highlight::builder()
                    .span(engine.to_absolute_span(&self.span).await)
                    .message(format!("`{}` is not accessible here", &*self.name))
                    .build(),
            )
            .related(vec![
                Highlight::builder()
                    .span(engine.to_absolute_span(&self.field_span).await)
                    .message(format!("`{}` is declared here", &*self.name))
                    .build(),
            ])
            .maybe_help_message(help_message)
            .build()
    }
}

#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode, Builder, Codable,
)]
pub struct MissingStructFieldInitialization {
    struct_id: GlobalSymbolID,
    name: Interned<str>,
    initialization_span: RelativeSpan,
    field_span: RelativeSpan,
}

impl Explain for MissingStructFieldInitialization {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        let struct_name = engine.get_qualified_name(self.struct_id).await;
        Explanation::builder()
            .message(format!(
                "missing initialization for field `{}` of struct `{struct_name}`",
                &*self.name
            ))
            .primary_highlight(
                Highlight::builder()
                    .span(engine.to_absolute_span(&self.initialization_span).await)
                    .message("this field must be initialized")
                    .build(),
            )
            .related(vec![
                Highlight::builder()
                    .span(engine.to_absolute_span(&self.field_span).await)
                    .message("field declared here")
                    .build(),
            ])
            .build()
    }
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
pub enum StructInitializationDiagnostic {
    DuplicateField(DuplicateStructFieldInitialization),
    UnknownField(UnknownStructField),
    MissingField(MissingStructFieldInitialization),
}

#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode, Builder, Codable,
)]
pub struct ResidualSubtype {
    span: RelativeSpan,
    source: SubtypeSource,
    subype: TyRelate,
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode, Codable,
)]
pub struct BreakOutsideLoop(RelativeSpan);

impl BreakOutsideLoop {
    #[must_use]
    pub const fn new(span: RelativeSpan) -> Self { Self(span) }
}

impl Explain for BreakOutsideLoop {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        Explanation::builder()
            .message("`break` can only be used inside a loop")
            .primary_highlight(
                Highlight::builder().span(engine.to_absolute_span(&self.0).await).build(),
            )
            .build()
    }
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode, Codable,
)]
pub struct ReturnInsideClosure(RelativeSpan);

impl ReturnInsideClosure {
    #[must_use]
    pub const fn new(span: RelativeSpan) -> Self { Self(span) }
}

impl Explain for ReturnInsideClosure {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        Explanation::builder()
            .message("`return` cannot be used inside a closure")
            .primary_highlight(
                Highlight::builder().span(engine.to_absolute_span(&self.0).await).build(),
            )
            .build()
    }
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode, Codable,
)]
pub struct ContinueOutsideLoop(RelativeSpan);

impl ContinueOutsideLoop {
    #[must_use]
    pub const fn new(span: RelativeSpan) -> Self { Self(span) }
}

impl Explain for ContinueOutsideLoop {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        Explanation::builder()
            .message("`continue` can only be used inside a loop")
            .primary_highlight(
                Highlight::builder().span(engine.to_absolute_span(&self.0).await).build(),
            )
            .build()
    }
}

#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode, Builder, Codable,
)]
pub struct ConflictingInstance {
    span: RelativeSpan,
    trait_ref: rayc_type::trait_ref::TraitRef,
    error: rayc_solver::ty_relate::Error,
}

impl Explain for ConflictingInstance {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        use rayc_solver::ty_relate::Error;

        let message = match &self.error {
            Error::Conflicted => "conflicting implicit instance",
            Error::OccursCheckFailed => "implicit instance fails the occurs check",
        };

        Explanation::builder()
            .message(format!("{message}: `{}`", self.trait_ref.display(engine).await))
            .primary_highlight(
                Highlight::builder().span(engine.to_absolute_span(&self.span).await).build(),
            )
            .build()
    }
}

impl Explain for ResidualSubtype {
    async fn explain(&self, parameter: &TrackedEngine) -> Explanation<ByteIndex> {
        let header_msg = match &self.source {
            SubtypeSource::FunctionCall => "mismatched argument types in function call",
            SubtypeSource::ClosureCaptures => "incompatible closure capture types",
            SubtypeSource::VariableAssignment => "mismatched types in variable assignment",
            SubtypeSource::BinaryOperator => "mismatched types in binary operation",
            SubtypeSource::IfCondition => "if expression condition must be `bool`",
            SubtypeSource::WhileCondition => "while loop condition must be `bool`",
            SubtypeSource::IfBranch => "mismatched types in if expression branches",
            SubtypeSource::ReturnType => "mismatched types in return expression",
            SubtypeSource::StructFieldInitialization => {
                "mismatched type in struct field initializer"
            }
            SubtypeSource::VariantPayload => "mismatched type in variant payload",
            SubtypeSource::HandleContinuation => "`handle` expects a continuation to resume",
            SubtypeSource::HandleResumeValue => {
                "mismatched type of the value a coroutine is resumed with"
            }
            SubtypeSource::HandleClause => "mismatched types in `handle` clauses",
            SubtypeSource::MatchArm => "mismatched types in `match` arms",
            SubtypeSource::ImplSelfType => "the method does not apply to this type",
        };

        let found = self.subype.lesser();
        let expected = self.subype.greater();

        let expected_display = expected.display(parameter).await;
        let found_display = found.display(parameter).await;
        let mismatch_str = format!("expected `{expected_display}`, but found `{found_display}`");
        let abs_span = parameter.to_absolute_span(&self.span).await;

        Explanation::builder()
            .message(format!("{header_msg}: {mismatch_str}"))
            .primary_highlight(Highlight::builder().span(abs_span).build())
            .build()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode, Builder)]
pub struct EffectFlowSite {
    effect_row: Interned<Ty>,
    span: RelativeSpan,
    source: EffectFlowSource,
}

#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode, Builder, Codable,
)]
pub struct IncompatibleEffectRows {
    primary_span: RelativeSpan,
    lesser: Interned<Ty>,
    greater: Interned<Ty>,
    source: EffectFlowSource,
    related_sites: Vec<EffectFlowSite>,
}

impl Explain for IncompatibleEffectRows {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        let lesser = self.lesser.display(engine).await;
        let greater = self.greater.display(engine).await;
        let message = match &self.source {
            EffectFlowSource::EffectSharing => {
                format!("incompatible effect rows `{lesser}` and `{greater}`")
            }
            EffectFlowSource::EffectIntroduction { original_effect } => {
                let original_effect = original_effect.display(engine).await;
                format!("effect `{original_effect}` cannot be introduced into `{greater}`")
            }
            EffectFlowSource::HandledEffect { handled } => {
                let handled = handled.display(engine).await;
                format!(
                    "cannot handle `{handled}`: it is not visible in `{lesser}`, the effect the \
                     coroutine has left to handle"
                )
            }
        };

        let primary_message = match self.source {
            EffectFlowSource::EffectSharing => "these effect rows cannot be composed",
            EffectFlowSource::EffectIntroduction { .. } => {
                "this expression introduces an incompatible effect"
            }
            EffectFlowSource::HandledEffect { .. } => {
                "the coroutine is not known to perform this effect"
            }
        };

        let mut related = Vec::with_capacity(self.related_sites.len());
        for site in &self.related_sites {
            let effect_row = site.effect_row.display(engine).await;
            let message = match &site.source {
                EffectFlowSource::EffectIntroduction { original_effect } => {
                    let original_effect = original_effect.display(engine).await;
                    format!("effect `{original_effect}` introduced here")
                }
                EffectFlowSource::EffectSharing => {
                    format!("effect row `{effect_row}` is composed here")
                }
                EffectFlowSource::HandledEffect { handled } => {
                    let handled = handled.display(engine).await;
                    format!("effect `{handled}` is handled here")
                }
            };

            related.push(
                Highlight::builder()
                    .span(engine.to_absolute_span(&site.span).await)
                    .message(message)
                    .build(),
            );
        }

        Explanation::builder()
            .message(message)
            .primary_highlight(
                Highlight::builder()
                    .span(engine.to_absolute_span(&self.primary_span).await)
                    .message(primary_message)
                    .build(),
            )
            .related(related)
            .build()
    }
}

/// Effects that inference ended without knowing whether they're allowed.
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode, Builder, Codable,
)]
pub struct UndecidedEffect {
    lesser: Interned<Ty>,

    /// The labels handled on the way, as a row.
    handlers: Interned<Ty>,

    greater: Interned<Ty>,

    /// Whether types are unknown, rather than which row the effects go to.
    unknown_types: bool,

    span: RelativeSpan,
}

impl Explain for UndecidedEffect {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        let lesser = self.lesser.display(engine).await;
        let greater = self.greater.display(engine).await;

        let message = if self.handlers.contains_non_lifetime_inference() {
            let handlers = self.handlers.display(engine).await;
            format!("cannot infer whether `{handlers}` handles effect `{lesser}`")
        } else {
            format!("cannot infer whether effect `{lesser}` is allowed in `{greater}`")
        };

        Explanation::builder()
            .message(message)
            .primary_highlight(
                Highlight::builder()
                    .span(engine.to_absolute_span(&self.span).await)
                    .message("the effects here are not known well enough")
                    .build(),
            )
            .help_message(if self.unknown_types {
                "consider writing the type arguments of the effects explicitly"
            } else {
                "the effects could go to more than one effect row; consider writing the rows \
                 explicitly"
            })
            .build()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
pub enum PatternTest {
    Tuple,
    Variant,
}

#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode, Builder, Codable,
)]
pub struct IncompatiblePatternTest {
    pattern_test: PatternTest,
    found_ty: Interned<Ty>,
    pattern_span: RelativeSpan,
}

impl Explain for IncompatiblePatternTest {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        let found_ty = self.found_ty.display(engine).await;
        let message = match self.pattern_test {
            PatternTest::Tuple => {
                format!("type `{found_ty}` cannot be used to pattern-match a tuple")
            }
            PatternTest::Variant => {
                format!("type `{found_ty}` cannot be used to pattern-match as an enum variant")
            }
        };

        Explanation::builder()
            .message(message)
            .primary_highlight(
                Highlight::builder()
                    .span(engine.to_absolute_span(&self.pattern_span).await)
                    .message("this pattern cannot match this value")
                    .build(),
            )
            .build()
    }
}

#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode, Builder, Codable,
)]
pub struct IncompatibleTuplePatternLength {
    pattern_len: usize,
    found_len: usize,
    ty: Interned<Ty>,
    pattern_span: RelativeSpan,
}

impl Explain for IncompatibleTuplePatternLength {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        let ty = self.ty.display(engine).await;
        let message = format!(
            "tuple pattern has {} elements, but the tuple type `{ty}` has {} elements",
            self.pattern_len, self.found_len
        );

        Explanation::builder()
            .message(message)
            .primary_highlight(
                Highlight::builder()
                    .span(engine.to_absolute_span(&self.pattern_span).await)
                    .message("this pattern does not match this tuple type")
                    .build(),
            )
            .build()
    }
}

#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode, Builder, Codable,
)]
pub struct UnknownVariantNameInPatternMatching {
    variant_name: Interned<str>,
    enum_id: GlobalSymbolID,
    pattern_span: RelativeSpan,
}

impl Explain for UnknownVariantNameInPatternMatching {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        let enum_name = engine.get_qualified_name(self.enum_id).await;
        let message = format!("enum `{enum_name}` has no variant named `{}`", &*self.variant_name);

        Explanation::builder()
            .message(message)
            .primary_highlight(
                Highlight::builder()
                    .span(engine.to_absolute_span(&self.pattern_span).await)
                    .message("unknown variant name in pattern matching")
                    .build(),
            )
            .build()
    }
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode, Builder, Codable,
)]
pub struct MismatchedVariantBidingExpectation {
    pattern_span: RelativeSpan,
    variant_id: GlobalSymbolID,
    variant_expects_payload: bool,
    provided_payload: bool,
}

impl Explain for MismatchedVariantBidingExpectation {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        let variant_name = engine.get_qualified_name(self.variant_id).await;
        let message = if self.variant_expects_payload && !self.provided_payload {
            format!(
                "variant `{variant_name}` expects a pattern for its payload, but none was provided"
            )
        } else if !self.variant_expects_payload && self.provided_payload {
            format!(
                "variant `{variant_name}` does not expect a pattern for its payload, but one was \
                 provided"
            )
        } else {
            format!("variant `{variant_name}` has a mismatched payload expectation")
        };

        Explanation::builder()
            .message(message)
            .primary_highlight(
                Highlight::builder()
                    .span(engine.to_absolute_span(&self.pattern_span).await)
                    .message("mismatched variant binding expectation")
                    .build(),
            )
            .build()
    }
}

#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode, Builder, Codable,
)]
pub struct UnexpectedRefutablePattern {
    pattern_span: RelativeSpan,
    refutable_patterns: Vec<RelativeSpan>,
}

impl Explain for UnexpectedRefutablePattern {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        let mut related = Vec::with_capacity(self.refutable_patterns.len());
        for refutable in &self.refutable_patterns {
            related
                .push(Highlight::builder().span(engine.to_absolute_span(refutable).await).build());
        }

        Explanation::builder()
            .message("refutable patterns are not allowed here")
            .primary_highlight(
                Highlight::builder()
                    .span(engine.to_absolute_span(&self.pattern_span).await)
                    .build(),
            )
            .related(related)
            .build()
    }
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode, Builder, Codable,
)]
pub struct NonExhaustiveMatch {
    match_span: RelativeSpan,
}

impl Explain for NonExhaustiveMatch {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        Explanation::builder()
            .message("match expression is not exhaustive")
            .primary_highlight(
                Highlight::builder().span(engine.to_absolute_span(&self.match_span).await).build(),
            )
            .help_message("consider adding a wildcard arm to handle all remaining cases")
            .build()
    }
}

/// An implicit given of a call or a path that no instance satisfies.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode, Codable)]
pub struct UnsatisfiedGoal(ExplainedGoal);

impl UnsatisfiedGoal {
    pub(crate) const fn new(unsatisfied: ExplainedGoal) -> Self { Self(unsatisfied) }
}

impl Explain for UnsatisfiedGoal {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        self.0.explain(engine).await
    }
}

/// A handler of a linear effect that performs a non-linear effect.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode, Codable)]
pub struct NonLinearOperationHandler(UnsatisfiedLinearEffect);

impl NonLinearOperationHandler {
    pub(crate) const fn new(unsatisfied: UnsatisfiedLinearEffect) -> Self { Self(unsatisfied) }
}

impl Explain for NonLinearOperationHandler {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        self.0.explain(engine).await
    }
}

/// A where-clause predicate of a resolved symbol that does not hold.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode, Codable)]
pub struct UnsatisfiedWhereClauseObligation(UnsatisfiedPredicate);

impl UnsatisfiedWhereClauseObligation {
    pub(crate) const fn new(unsatisfied: UnsatisfiedPredicate) -> Self { Self(unsatisfied) }
}

impl Explain for UnsatisfiedWhereClauseObligation {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        self.0.explain(engine).await
    }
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
    UnsatisfiedGoal(UnsatisfiedGoal),
    UnsatisfiedWhereClauseObligation(UnsatisfiedWhereClauseObligation),
    ConflictingInstance(ConflictingInstance),
    Resolution(rayc_resolution::Diagnostic),
    UnboundName(UnboundName),
    SymbolNotCallable(SymbolNotCallable),
    SymbolNotValue(SymbolNotValue),
    MismatchedVariantPayload(MismatchedVariantPayload),
    FieldTypeArguments(FieldTypeArguments),
    CoroOperandNotCall(CoroOperandNotCall),
    UnsupportedCoroCallee(UnsupportedCoroCallee),
    MismatchedArgumentCount(MismatchedArgumentCount),
    MismatchedIndirectArgumentCount(MismatchedIndirectArgumentCount),
    HandleOperandNotCall(HandleOperandNotCall),
    HandleClauseNotOperation(HandleClauseNotOperation),
    HandleOperandNotContinuation(HandleOperandNotContinuation),
    MismatchedResumeValueCount(MismatchedResumeValueCount),
    MissingHandleClause(MissingHandleClause),
    HandledLinearEffect(HandledLinearEffect),
    DuplicateHandleClause(DuplicateHandleClause),
    MismatchedHandleClauseParameterCount(MismatchedHandleClauseParameterCount),
    TypeMustBeKnownAtThisPoint(TypeMustBeKnownAtThisPoint),
    TypeAnnotationRequired(TypeAnnotationRequired),
    ExpectedTupleType(ExpectedTupleType),
    ExpectedStructType(ExpectedStructType),
    ExpectedPointerType(ExpectedPointerType),
    UnsafeCallOutsideUnsafe(UnsafeCallOutsideUnsafe),
    ExpectedLvalue(ExpectedLvalue),
    ImmutableLvalue(ImmutableLvalue),
    OutOfBoundsTupleIndex(OutOfBoundsTupleIndex),
    DuplicateNameBinding(DuplicateNameBinding),
    StructInitialization(StructInitializationDiagnostic),
    UnknownStructField(UnknownStructField),
    InaccessibleStructField(InaccessibleStructField),
    NoSuchMethod(NoSuchMethod),
    InaccessibleMethod(InaccessibleMethod),
    AmbiguousMethodCall(AmbiguousMethodCall),
    BreakOutsideLoop(BreakOutsideLoop),
    ContinueOutsideLoop(ContinueOutsideLoop),
    ReturnInsideClosure(ReturnInsideClosure),
    ResidualSubtype(ResidualSubtype),
    IncompatibleEffectRows(IncompatibleEffectRows),
    EffectRowsMayNotAgree(rayc_resolution::AgreementCheck),
    UndecidedEffect(UndecidedEffect),
    EmbeddedNulString(EmbeddedNulString),
    NumericLiteralOutOfRange(NumericLiteralOutOfRange),
    NumericLiteralTooLarge(NumericLiteralTooLarge),
    MissingEffectOperationHandler(MissingEffectOperationHandler),
    NonLinearOperationHandler(NonLinearOperationHandler),
    ExtraneousEffectOperationHandler(ExtraneousEffectOperationHandler),
    DuplicateEffectOperationHandler(DuplicateEffectOperationHandler),
    MismatchedEffectOperationHandlerParameterCount(MismatchedEffectOperationHandlerParameterCount),
    IncompatiblePatternTest(IncompatiblePatternTest),
    IncompatibleTuplePatternLength(IncompatibleTuplePatternLength),
    UnknownVariantNameInPatternMatching(UnknownVariantNameInPatternMatching),
    MismatchedVariantBidingExpectation(MismatchedVariantBidingExpectation),
    UnexpectedRefutablePattern(UnexpectedRefutablePattern),
    NonExhaustiveMatch(NonExhaustiveMatch),
}
