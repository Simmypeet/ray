//! Resolves source type syntax into semantic types.

use qbice::{Decode, Encode, Identifiable, StableHash, storage::intern::Interned};
use rayc_diagnostic::{ByteIndex, Codable, Explain, Explanation, Highlight, Report};
use rayc_lexical::tree::RelativeSpan;
use rayc_qbice::TrackedEngine;
use rayc_symbol::{
    GlobalSymbolID,
    accessibility::{Accessibility, DeclaredAccessibility, get_declared_accessibility},
    name::{get_name, get_qualified_name},
    source_map::to_absolute_span,
    span::get_span,
    symbol_kind::{SymbolKind, get_symbol_kind},
};
use rayc_type::{accessibility::get_accessibility, ty::TyKind};

pub mod discovery;
pub mod obligation;
pub use obligation::{
    AgreementCheck, Obligation, PredicateConstraint, PredicateObligation, ReferenceWf,
    RelationOrigin, TraitRefCheck, UnsatisfiedRelationOutlives, WfCheck,
};
pub mod import;
pub mod inference;
pub mod lifetime;
pub mod path;
pub mod prefix;
pub use inference::GenInferWithSpan;
pub mod environment;
pub mod resolver;
pub mod ty;

/// A diagnostic emitted while resolving type syntax.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    StableHash,
    Encode,
    Decode,
    Identifiable,
    Report,
)]
pub enum Diagnostic {
    /// A `this` path used outside a trait body.
    InvalidThisPath(InvalidThisPath),
    /// A `super` path used in the root module.
    SuperPathInRootModule(SuperPathInRootModule),
    /// An associated type selected through a named trait without a dictionary.
    NamedTraitTypeProjection(NamedTraitTypeProjection),
    /// An instance associated type with no corresponding trait type
    /// declaration.
    MissingTraitTypeDeclaration(MissingTraitTypeDeclaration),
    /// A path resolving to something other than a value type.
    ExpectedValueType(ExpectedValueType),
    UnsupportedCallableType(UnsupportedCallableType),
    /// An effect row written with `+`, `-` or `~`.
    RequiresNewEffectSystem(RequiresNewEffectSystem),
    OpaqueEffectRowNotLast(OpaqueEffectRowNotLast),
    TooManyGivenArguments(TooManyGivenArguments),
    /// An explicit instance does not satisfy its given parameter.
    TraitRefCheck(TraitRefCheck),
    /// A path segment could not be found in its containing symbol.
    PathSegmentNotFound(PathSegmentNotFound),
    /// A path segment names a symbol that is not accessible from the site.
    InaccessibleSymbol(InaccessibleSymbol),
    /// Resolving omitted type arguments would require disallowed inference.
    TypeInferenceNotAllowed(TypeInferenceNotAllowed),
    /// Explicit type arguments were supplied to a symbol whose parameters are
    /// implicit.
    ExplicitTypeArgumentsNotAllowed(ExplicitTypeArgumentsNotAllowed),
    /// A type-argument list has the wrong number of arguments.
    TypeArgumentArityMismatch(TypeArgumentArityMismatch),
    /// A type has a different kind than its context requires.
    TypeKindMismatch(TypeKindMismatch),
    /// An effect-row label resolved to a symbol that is not an effect.
    ExpectedEffect(ExpectedEffect),
    /// A given parameter's reference resolved to a symbol that is not a trait.
    ExpectedTrait(ExpectedTrait),
    /// A marker implementation's reference resolved to a symbol that is not a
    /// marker.
    ExpectedMarker(ExpectedMarker),
    /// A given argument resolved to a symbol that is not an instance.
    ExpectedInstance(ExpectedInstance),
    /// A positional given argument appeared after a named argument.
    PositionalGivenArgumentAfterNamed(PositionalGivenArgumentAfterNamed),
    /// A named given argument does not correspond to a given parameter.
    GivenArgumentNotFound(GivenArgumentNotFound),
    /// A required given argument was not supplied.
    MissingGivenArgument(MissingGivenArgument),
    /// A given parameter was assigned more than once.
    DuplicateGivenArgument(DuplicateGivenArgument),
    /// An import names nothing that can be imported.
    InvalidImport(import::InvalidImport),
    /// A named lifetime is not declared.
    LifetimeNotFound(lifetime::LifetimeNotFound),
    /// A lifetime is elided where elision is not allowed.
    MissingLifetime(lifetime::MissingLifetime),
}

/// A path segment that is not a member of the preceding symbol.
#[derive(
    Debug,
    Clone,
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
pub struct PathSegmentNotFound {
    name: Interned<str>,
    span: RelativeSpan,
}

impl PathSegmentNotFound {
    const fn new(name: Interned<str>, span: RelativeSpan) -> Self { Self { name, span } }
}

impl Explain for PathSegmentNotFound {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        Explanation::builder()
            .primary_highlight(Highlight::new(
                engine.to_absolute_span(&self.span).await,
                Some(format!("symbol `{}` is not found", &*self.name)),
            ))
            .message(format!("symbol `{}` is not found", &*self.name))
            .build()
    }
}

/// A symbol referred to from a site it is not accessible from.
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
pub struct InaccessibleSymbol {
    symbol_id: GlobalSymbolID,
    span: RelativeSpan,
}

impl InaccessibleSymbol {
    /// Creates the diagnostic of `symbol_id` referred to at `span`.
    #[must_use]
    pub const fn new(symbol_id: GlobalSymbolID, span: RelativeSpan) -> Self {
        Self { symbol_id, span }
    }
}

impl Explain for InaccessibleSymbol {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        let name = engine.get_name(self.symbol_id).await;
        let kind = engine.get_symbol_kind(self.symbol_id).await;

        let declaration = match engine.get_span(self.symbol_id).await {
            Some(span) => vec![Highlight::new(
                engine.to_absolute_span(&span).await,
                Some(format!("`{}` is declared here", &*name)),
            )],
            None => Vec::new(),
        };
        let help_message = match engine.get_accessibility(self.symbol_id).await {
            Accessibility::Public => None,
            Accessibility::Scoped(scope) => {
                let scope = engine.get_qualified_name(scope).await;
                Some(match engine.get_declared_accessibility(self.symbol_id).await {
                    DeclaredAccessibility::Declared(_) => format!(
                        "`{}` is only accessible within `{scope}`; declare it with `pub` to make \
                         it public",
                        &*name
                    ),
                    DeclaredAccessibility::InheritedFromTraitMember => format!(
                        "`{}` has the accessibility of the trait member it implements, which is \
                         only accessible within `{scope}`",
                        &*name
                    ),
                })
            }
        };

        Explanation::builder()
            .primary_highlight(Highlight::new(
                engine.to_absolute_span(&self.span).await,
                Some(format!("`{}` is not accessible here", &*name)),
            ))
            .message(format!("{} `{}` is not accessible here", kind.str(), &*name))
            .related(declaration)
            .maybe_help_message(help_message)
            .build()
    }
}

/// A generic symbol whose omitted type arguments cannot be inferred here.
#[derive(
    Debug,
    Clone,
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
pub struct TypeInferenceNotAllowed {
    name: Interned<str>,
    span: RelativeSpan,
    expected: usize,
}

impl TypeInferenceNotAllowed {
    const fn new(name: Interned<str>, span: RelativeSpan, expected: usize) -> Self {
        Self { name, span, expected }
    }
}

impl Explain for TypeInferenceNotAllowed {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        Explanation::builder()
            .primary_highlight(Highlight::new(
                engine.to_absolute_span(&self.span).await,
                Some(format!("expected {} type arguments", self.expected)),
            ))
            .message(format!("type inference is not allowed for `{}` here", &*self.name))
            .help_message("provide all type arguments explicitly")
            .build()
    }
}

/// Explicit type arguments supplied to a symbol with implicit type parameters.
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
pub struct ExplicitTypeArgumentsNotAllowed {
    span: RelativeSpan,
}

impl ExplicitTypeArgumentsNotAllowed {
    const fn new(span: RelativeSpan) -> Self { Self { span } }
}

impl Explain for ExplicitTypeArgumentsNotAllowed {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        Explanation::builder()
            .primary_highlight(Highlight::new(
                engine.to_absolute_span(&self.span).await,
                Some("these type parameters are implicit".into()),
            ))
            .message("explicit type arguments are not allowed for a definition")
            .build()
    }
}

/// A type-argument list whose arity does not match its symbol's parameters.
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
pub struct TypeArgumentArityMismatch {
    span: RelativeSpan,
    expected: usize,
    actual: usize,
}

impl TypeArgumentArityMismatch {
    const fn new(span: RelativeSpan, expected: usize, actual: usize) -> Self {
        Self { span, expected, actual }
    }
}

impl Explain for TypeArgumentArityMismatch {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        Explanation::builder()
            .primary_highlight(Highlight::new(
                engine.to_absolute_span(&self.span).await,
                Some(format!("expected {}, found {}", self.expected, self.actual)),
            ))
            .message("type argument arity mismatch")
            .build()
    }
}

/// A type whose kind does not match the kind required by its context.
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
pub struct TypeKindMismatch {
    span: RelativeSpan,
    expected: TyKind,
    actual: TyKind,
}

impl TypeKindMismatch {
    const fn new(span: RelativeSpan, expected: TyKind, actual: TyKind) -> Self {
        Self { span, expected, actual }
    }
}

impl Explain for TypeKindMismatch {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        Explanation::builder()
            .primary_highlight(Highlight::new(
                engine.to_absolute_span(&self.span).await,
                Some(format!(
                    "expected {}, found {}",
                    self.expected.kind_name_with_article(),
                    self.actual.kind_name_with_article()
                )),
            ))
            .message("type kind mismatch")
            .build()
    }
}

/// A symbol used as an effect-row label that is not an effect.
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
pub struct ExpectedEffect {
    span: RelativeSpan,
    actual: SymbolKind,
}

impl ExpectedEffect {
    const fn new(span: RelativeSpan, actual: SymbolKind) -> Self { Self { span, actual } }
}

impl Explain for ExpectedEffect {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        Explanation::builder()
            .primary_highlight(Highlight::new(
                engine.to_absolute_span(&self.span).await,
                Some(format!("expected an effect, found {}", self.actual.str())),
            ))
            .message(format!("expected an effect, found {}", self.actual.str()))
            .build()
    }
}

/// A symbol used by a given parameter that is not a trait.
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
pub struct ExpectedTrait {
    span: RelativeSpan,
    actual: SymbolKind,
}

impl ExpectedTrait {
    const fn new(span: RelativeSpan, actual: SymbolKind) -> Self { Self { span, actual } }
}

impl Explain for ExpectedTrait {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        Explanation::builder()
            .primary_highlight(Highlight::new(
                engine.to_absolute_span(&self.span).await,
                Some(format!("expected a trait, found {}", self.actual.str())),
            ))
            .message(format!("expected a trait, found {}", self.actual.str()))
            .build()
    }
}

/// A symbol used by a marker implementation that is not a marker.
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
pub struct ExpectedMarker {
    span: RelativeSpan,
    actual: SymbolKind,
}

impl ExpectedMarker {
    const fn new(span: RelativeSpan, actual: SymbolKind) -> Self { Self { span, actual } }
}

impl Explain for ExpectedMarker {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        Explanation::builder()
            .primary_highlight(Highlight::new(
                engine.to_absolute_span(&self.span).await,
                Some(format!("expected a marker, found {}", self.actual.str())),
            ))
            .message(format!("expected a marker, found {}", self.actual.str()))
            .build()
    }
}

/// A symbol used as a given argument that is not an instance.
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
pub struct ExpectedInstance {
    span: RelativeSpan,
    actual: SymbolKind,
}

impl ExpectedInstance {
    const fn new(span: RelativeSpan, actual: SymbolKind) -> Self { Self { span, actual } }
}

impl Explain for ExpectedInstance {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        Explanation::builder()
            .primary_highlight(Highlight::new(
                engine.to_absolute_span(&self.span).await,
                Some(format!("expected an instance, found {}", self.actual.str())),
            ))
            .message(format!("expected an instance, found {}", self.actual.str()))
            .build()
    }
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
pub struct PositionalGivenArgumentAfterNamed {
    span: RelativeSpan,
}

impl Explain for PositionalGivenArgumentAfterNamed {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        Explanation::builder()
            .primary_highlight(Highlight::new(
                engine.to_absolute_span(&self.span).await,
                Some("this positional argument appears after a named argument".into()),
            ))
            .message("positional given arguments must appear before named arguments")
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
    Hash,
    StableHash,
    Encode,
    Decode,
    Identifiable,
    Codable,
)]
pub struct GivenArgumentNotFound {
    name: Interned<str>,
    span: RelativeSpan,
}

impl Explain for GivenArgumentNotFound {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        Explanation::builder()
            .primary_highlight(Highlight::new(
                engine.to_absolute_span(&self.span).await,
                Some(format!("given parameter `{}` is not found", &*self.name)),
            ))
            .message(format!("given parameter `{}` is not found", &*self.name))
            .build()
    }
}

/// A required given argument that was not supplied.
#[derive(
    Debug,
    Clone,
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
pub struct MissingGivenArgument {
    name: Interned<str>,
    span: RelativeSpan,
}

impl Explain for MissingGivenArgument {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        Explanation::builder()
            .primary_highlight(Highlight::new(
                engine.to_absolute_span(&self.span).await,
                Some(format!("supply the required given argument `{}`", &*self.name)),
            ))
            .message(format!("missing required given argument `{}`", &*self.name))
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
    Hash,
    StableHash,
    Encode,
    Decode,
    Identifiable,
    Codable,
)]
pub struct DuplicateGivenArgument {
    name: Interned<str>,
    original_span: RelativeSpan,
    duplicate_span: RelativeSpan,
}

impl Explain for DuplicateGivenArgument {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        Explanation::builder()
            .primary_highlight(
                Highlight::builder()
                    .span(engine.to_absolute_span(&self.duplicate_span).await)
                    .message("this given argument is duplicated")
                    .build(),
            )
            .related(vec![
                Highlight::builder()
                    .span(engine.to_absolute_span(&self.original_span).await)
                    .message("the first argument is here")
                    .build(),
            ])
            .message(format!("duplicate given argument `{}`", &*self.name))
            .build()
    }
}

/// A `this` path used outside a trait body.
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
pub struct InvalidThisPath {
    span: RelativeSpan,
}

impl InvalidThisPath {
    const fn new(span: RelativeSpan) -> Self { Self { span } }
}

impl Explain for InvalidThisPath {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        Explanation::builder()
            .message("`this` is only valid within a trait body")
            .primary_highlight(Highlight::new(engine.to_absolute_span(&self.span).await, None))
            .build()
    }
}

/// A `super` path used in the root module, which has no parent module.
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
pub struct SuperPathInRootModule {
    span: RelativeSpan,
}

impl SuperPathInRootModule {
    const fn new(span: RelativeSpan) -> Self { Self { span } }
}

impl Explain for SuperPathInRootModule {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        Explanation::builder()
            .message("`super` cannot be used in the root module, which has no parent module")
            .primary_highlight(Highlight::new(engine.to_absolute_span(&self.span).await, None))
            .build()
    }
}

/// An associated type selected through a named trait without a dictionary.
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
pub struct NamedTraitTypeProjection {
    span: RelativeSpan,
}

impl NamedTraitTypeProjection {
    const fn new(span: RelativeSpan) -> Self { Self { span } }
}

impl Explain for NamedTraitTypeProjection {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        Explanation::builder()
            .message("an associated type requires an instance dictionary, not a named trait")
            .primary_highlight(Highlight::new(engine.to_absolute_span(&self.span).await, None))
            .build()
    }
}

/// An instance associated type with no corresponding trait type declaration.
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
pub struct MissingTraitTypeDeclaration {
    span: RelativeSpan,
}

impl MissingTraitTypeDeclaration {
    const fn new(span: RelativeSpan) -> Self { Self { span } }
}

impl Explain for MissingTraitTypeDeclaration {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        Explanation::builder()
            .message("associated type has no matching trait type declaration")
            .primary_highlight(Highlight::new(engine.to_absolute_span(&self.span).await, None))
            .build()
    }
}

/// A path resolving to something other than a value type.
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
pub struct ExpectedValueType {
    span: RelativeSpan,
}

impl ExpectedValueType {
    const fn new(span: RelativeSpan) -> Self { Self { span } }
}

impl Explain for ExpectedValueType {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        Explanation::builder()
            .message("expected a value type or an associated type projection")
            .primary_highlight(Highlight::new(engine.to_absolute_span(&self.span).await, None))
            .build()
    }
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
pub struct UnsupportedCallableType {
    span: RelativeSpan,
}
impl Explain for UnsupportedCallableType {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        Explanation::builder()
            .message(
                "callable syntax is only supported as a complete parameter type on ordinary \
                 definitions",
            )
            .primary_highlight(Highlight::new(engine.to_absolute_span(&self.span).await, None))
            .build()
    }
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
pub struct RequiresNewEffectSystem {
    span: RelativeSpan,
}

impl Explain for RequiresNewEffectSystem {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        Explanation::builder()
            .message("`-` and `~` on effect rows requires the new effect system")
            .primary_highlight(Highlight::new(engine.to_absolute_span(&self.span).await, None))
            .build()
    }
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
pub struct OpaqueEffectRowNotLast {
    span: RelativeSpan,
}

impl Explain for OpaqueEffectRowNotLast {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        Explanation::builder()
            .message(
                "only the last term of an effect row can be an opaque row without the new effect \
                 system",
            )
            .primary_highlight(Highlight::new(engine.to_absolute_span(&self.span).await, None))
            .build()
    }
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
pub struct TooManyGivenArguments {
    span: RelativeSpan,
    expected: usize,
}
impl Explain for TooManyGivenArguments {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        Explanation::builder()
            .message(format!("only {} explicit given arguments are accepted", self.expected))
            .primary_highlight(Highlight::new(engine.to_absolute_span(&self.span).await, None))
            .build()
    }
}
