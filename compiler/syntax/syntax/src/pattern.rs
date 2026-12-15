use qbice::{Decode, Encode, StableHash};
use rayc_lexical::tree::DelimiterKind;
use rayc_parser::{
    abstract_tree,
    expect::{self, Ext, Fragment},
    parser::{ParserExt, ast},
};

use crate::{Identifier, Keyword, Punctuation};

abstract_tree::abstract_tree! {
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
        Decode
    )]
    pub struct Name {
        pub mut_keyword: Keyword = expect::Keyword::Mut.optional(),
        pub identifier: Identifier = expect::Identifier,
    }
}

abstract_tree::abstract_tree! {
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
        Decode
    )]
    #{fragment = Fragment::Delimited(DelimiterKind::Parenthesis)}
    pub struct Tuple {
        pub patterns: #[multi] Pattern = ast::<Pattern>()
            .repeat_all_with_separator(',')
    }
}

abstract_tree::abstract_tree! {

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
        Decode
    )]
    #{fragment = Fragment::Delimited(DelimiterKind::Parenthesis)}
    pub struct VariantPayload {
        pub pattern: Pattern = ast::<Pattern>(),
    }
}

abstract_tree::abstract_tree! {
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
        Decode
    )]
    pub struct Variant {
        pub dot: Punctuation = '.',
        pub name: Identifier = expect::Identifier.no_prior_insignificant(),
        pub payload: VariantPayload = ast::<VariantPayload>().optional(),
    }
}

abstract_tree::abstract_tree! {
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
        Decode
    )]
    #{label = rayc_parser::expect::Label::Pattern}
    pub enum Pattern {
        Name(Name = ast::<Name>()),
        Tuple(Tuple = ast::<Tuple>()),
        Variant(Variant = ast::<Variant>()),
    }
}
