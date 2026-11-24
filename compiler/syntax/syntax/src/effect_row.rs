//! Effect rows: `{ A, B | e }` terms joined by `+ row` and `- Label`, left to
//! right at one precedence.

use qbice::{Decode, Encode, StableHash};
use rayc_lexical::tree::DelimiterKind;
use rayc_parser::{
    abstract_tree,
    expect::Fragment,
    parser::{ParserExt, ast},
};

use crate::{Punctuation, path::Path};

abstract_tree::abstract_tree! {
    #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
    pub struct EffectRowTail {
        pub pipe: Punctuation = '|',
        pub variable: Path = ast::<Path>()
    }
}

abstract_tree::abstract_tree! {
    #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
    #{fragment = Fragment::Delimited(DelimiterKind::Brace)}
    pub struct ConcreteEffectRow {
        pub effects: #[multi] Path = ast::<Path>().repeat_with_separator(','),
        pub tail: EffectRowTail = ast::<EffectRowTail>().optional()
    }
}

abstract_tree::abstract_tree! {
    #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
    #{fragment = Fragment::Delimited(DelimiterKind::Parenthesis)}
    pub struct ParenthesizedEffectRow {
        pub effect_row: EffectRow = ast::<EffectRow>()
    }
}

abstract_tree::abstract_tree! {
    #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
    pub enum EffectRowTerm {
        ConcreteEffectRow(ConcreteEffectRow = ast::<ConcreteEffectRow>()),
        Parenthesized(ParenthesizedEffectRow = ast::<ParenthesizedEffectRow>()),
        Path(Path = ast::<Path>())
    }
}

impl EffectRowTerm {
    /// Returns the path the term is written as, if it is written as one.
    #[must_use]
    pub fn into_path(self) -> Option<Path> {
        match self {
            Self::Path(path) => Some(path),
            Self::ConcreteEffectRow(_) | Self::Parenthesized(_) => None,
        }
    }
}

abstract_tree::abstract_tree! {
    #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
    pub struct EffectRowUnion {
        pub plus: Punctuation = '+',
        pub term: EffectRowTerm = ast::<EffectRowTerm>()
    }
}

abstract_tree::abstract_tree! {
    #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
    pub struct EffectRowExclusion {
        pub minus: Punctuation = '-',
        pub label: Path = ast::<Path>()
    }
}

abstract_tree::abstract_tree! {
    #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
    pub enum EffectRowOperation {
        Union(EffectRowUnion = ast::<EffectRowUnion>()),
        Exclusion(EffectRowExclusion = ast::<EffectRowExclusion>())
    }
}

abstract_tree::abstract_tree! {
    #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
    pub struct EffectRow {
        pub term: EffectRowTerm = ast::<EffectRowTerm>(),
        pub operations: #[multi] EffectRowOperation = ast::<EffectRowOperation>().repeat()
    }
}

abstract_tree::abstract_tree! {
    #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
    pub struct EffectRowAnnotation {
        pub backslash: Punctuation = '\\',
        pub effect_row: EffectRow = ast::<EffectRow>()
    }
}
