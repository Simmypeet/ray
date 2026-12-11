use qbice::{Decode, Encode, StableHash};
use rayc_lexical::{
    token,
    tree::{DelimiterKind, RelativeLocation, RelativeSpan},
};
use rayc_parser::{
    abstract_tree,
    expect::{self, Fragment},
    parser::{ParserExt, ast},
};
use rayc_source_file::SourceElement;

use crate::{Identifier, Keyword, Punctuation, given::GivenArguments, r#type::Type};

abstract_tree::abstract_tree! {
    #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
    #{fragment = Fragment::Delimited(DelimiterKind::Bracket)}
    pub struct PathArguments {
        pub type_arguments: #[multi] Type = ast::<Type>()
            .repeat_with_separator_and_terminator(',', ';'),
        pub given_arguments: GivenArguments = ast::<GivenArguments>().optional()
    }
}

abstract_tree::abstract_tree! {
    #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
    pub struct PathSegment {
        pub identifier: Identifier = expect::Identifier,
        pub arguments: PathArguments = ast::<PathArguments>().optional()
    }
}

impl PathSegment {
    /// Returns the name of this segment with its arguments.
    #[must_use]
    pub fn name_with_arguments(&self) -> Option<NameWithArguments> {
        Some(NameWithArguments::new(self.identifier()?, self.arguments()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NameWithArguments {
    identifier: Identifier,
    arguments: Option<PathArguments>,
}

impl NameWithArguments {
    const fn new(identifier: Identifier, arguments: Option<PathArguments>) -> Self {
        Self { identifier, arguments }
    }

    #[must_use]
    pub const fn identifier(&self) -> &Identifier { &self.identifier }

    #[must_use]
    pub const fn arguments(&self) -> Option<&PathArguments> { self.arguments.as_ref() }

    /// Returns the span of the name and its arguments.
    #[must_use]
    pub fn span(&self) -> RelativeSpan {
        self.arguments
            .as_ref()
            .map_or(self.identifier.span, |arguments| self.identifier.span.join(&arguments.span()))
    }

    /// Returns whether this explicitly supplies type arguments.
    #[must_use]
    pub fn has_explicit_type_arguments(&self) -> bool {
        self.arguments.as_ref().is_some_and(|arguments| arguments.type_arguments().next().is_some())
    }

    /// Returns the explicitly supplied given arguments.
    #[must_use]
    pub fn supplied_given_arguments(&self) -> Option<GivenArguments> {
        self.arguments.as_ref().and_then(PathArguments::given_arguments)
    }
}

abstract_tree::abstract_tree! {
    #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
    pub enum PathRoot {
        This(Keyword = expect::Keyword::This),
        Target(Keyword = expect::Keyword::Target),
        Super(Keyword = expect::Keyword::Super),
        Segment(PathSegment = ast::<PathSegment>())
    }
}

impl PathRoot {
    /// Returns the span of the root without the arguments of its segment: its
    /// keyword, or the name of its segment.
    #[must_use]
    pub fn span_without_arguments(&self) -> Option<RelativeSpan> {
        match self {
            Self::This(keyword) | Self::Target(keyword) | Self::Super(keyword) => {
                Some(keyword.span)
            }
            Self::Segment(segment) => Some(segment.identifier()?.span),
        }
    }
}

abstract_tree::abstract_tree! {
    #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
    pub struct PathContinuation {
        pub dot: Punctuation = '.',
        // a dangling `.` is kept without a segment, so that the segment after
        // it can be completed; a `.` followed by a tuple index or a place
        // operator ends the path instead, so that the path of an expression
        // leaves `x.0` and `x.*` to its postfix operators
        pub segment: PathSegment = ast::<PathSegment>()
            .recoverable_unless(PathContinuation::ends_path)
    }
}

impl PathContinuation {
    /// Returns whether `token`, right after a `.`, ends the path before that
    /// `.`: a tuple index, or a place operator such as `&` or `*`.
    fn ends_path(token: &token::Kind<RelativeLocation>) -> bool {
        token.kind.is_numeric()
            || token
                .kind
                .as_punctuation()
                .is_some_and(|punctuation| matches!(punctuation.0, '&' | '*'))
    }

    /// Returns the span of the continuation without the arguments of its
    /// segment: its `.` and the name after it, if any.
    #[must_use]
    pub fn span_without_arguments(&self) -> Option<RelativeSpan> {
        let dot = self.dot()?.span;
        let name = self.segment().and_then(|segment| segment.identifier());
        Some(name.map_or(dot, |name| dot.join(&name.span)))
    }
}

abstract_tree::abstract_tree! {
    #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
    pub struct Path {
        pub root: PathRoot = ast::<PathRoot>(),
        pub rest: #[multi] PathContinuation = ast::<PathContinuation>().repeat()
    }
}

impl Path {
    /// Check if the path is simply `_`
    #[must_use]
    pub fn is_elided(&self) -> bool {
        if self.rest().next().is_some() {
            return false;
        }

        self.root_name().is_some_and(|x| &*x.kind.0 == "_")
    }

    /// Returns ordinary segments, including an ordinary root.
    pub fn segments(&self) -> impl Iterator<Item = PathSegment> {
        let root = match self.root() {
            Some(PathRoot::Segment(segment)) => Some(segment),
            Some(PathRoot::This(_) | PathRoot::Target(_) | PathRoot::Super(_)) | None => None,
        };
        root.into_iter().chain(self.rest().filter_map(|part| part.segment()))
    }

    /// Returns the name of the first segment if it is an ordinary segment
    /// without arguments, which is how an expression names a local: `x` in
    /// `x.field`.
    #[must_use]
    pub fn root_name(&self) -> Option<Identifier> {
        let Some(PathRoot::Segment(segment)) = self.root() else {
            return None;
        };

        if segment.arguments().is_some() {
            return None;
        }

        segment.identifier()
    }

    /// Returns the `Identifier` if the `Path` is a simple path with a single
    /// segment and no type or given arguments.
    #[must_use]
    pub fn bare_identifier(&self) -> Option<Identifier> {
        if !matches!(self.root(), Some(PathRoot::Segment(_))) {
            return None;
        }
        let mut segments = self.segments();
        let first = segments.next()?;

        // if there's next segment, then this is not a simple path
        if segments.next().is_some() {
            return None;
        }

        // if the first segment has arguments, then this is not a simple path
        if first.arguments().is_some() {
            return None;
        }

        first.identifier()
    }
}
