use qbice::{Decode, Encode, StableHash};
use rayc_lexical::tree::{DelimiterKind, RelativeSpan};
use rayc_parser::{
    abstract_tree,
    expect::{self, Ext, Fragment},
    parser::{ParserExt, ast},
};
use rayc_source_file::SourceElement;

use crate::{
    Identifier, Keyword, Punctuation,
    access_modifier::AccessModifier,
    effect::TypeParameterList,
    effect_row::EffectRowAnnotation,
    given::GivenParameterList,
    irrefutable_pattern::IrrefutablePattern,
    statement::Block,
    r#type::{Arrow, Lifetime, Type},
    where_clause::WhereClause,
};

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
    pub struct DefSignature {
        pub access_modifier: AccessModifier = ast::<AccessModifier>().optional(),
        pub def_keyword: Keyword = expect::Keyword::Def,
        pub name: Identifier = expect::Identifier,
        pub type_parameters: TypeParameterList = ast::<TypeParameterList>().optional(),
        pub parameter_list: ParameterList = ast::<ParameterList>(),
        pub given_parameter_list: GivenParameterList = ast::<GivenParameterList>().optional(),
        pub return_type: ReturnType = ast::<ReturnType>().optional(),
        pub effect_row: EffectRowAnnotation = ast::<EffectRowAnnotation>().optional(),
        pub where_clause: WhereClause = ast::<WhereClause>().optional()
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
    pub struct ParameterList {
        pub entries: #[multi] ParameterEntry = ast::<ParameterEntry>()
            .repeat_all_with_separator(',')
    }
}

impl ParameterList {
    /// Returns the parameters that bind a value, skipping a variadic ellipsis.
    pub fn value_parameters(&self) -> impl Iterator<Item = ParameterEntry> + '_ {
        self.entries().filter(|entry| match entry {
            ParameterEntry::Parameter(_) | ParameterEntry::SelfParameter(_) => true,
            ParameterEntry::Ellipsis(_) => false,
        })
    }

    /// Returns the variadic ellipsis, if the list declares one.
    #[must_use]
    pub fn ellipsis(&self) -> Option<Ellipsis> {
        self.entries().find_map(|entry| match entry {
            ParameterEntry::Ellipsis(ellipsis) => Some(ellipsis),
            ParameterEntry::Parameter(_) | ParameterEntry::SelfParameter(_) => None,
        })
    }

    /// Checks whether the first parameter binds `self`.
    #[must_use]
    pub fn takes_self(&self) -> bool {
        self.entries().next().is_some_and(|entry| entry.binds_self())
    }
}

impl Parameter {
    /// Checks whether the parameter binds `self`.
    #[must_use]
    pub fn is_self(&self) -> bool {
        match self.irrefutable_pattern() {
            Some(IrrefutablePattern::Name(name)) => {
                name.identifier().is_some_and(|identifier| &*identifier.kind.0 == "self")
            }
            None => false,
        }
    }
}

abstract_tree::abstract_tree! {
    #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
    pub enum ParameterEntry {
        Parameter(Parameter = ast::<Parameter>()),
        SelfParameter(SelfParameter = ast::<SelfParameter>()),
        Ellipsis(Ellipsis = ast::<Ellipsis>())
    }
}

impl ParameterEntry {
    /// Checks whether the entry binds `self`, in either form.
    #[must_use]
    pub fn binds_self(&self) -> bool {
        match self {
            Self::Parameter(parameter) => parameter.is_self(),
            Self::SelfParameter(_) => true,
            Self::Ellipsis(_) => false,
        }
    }

    /// Returns the span of the written type, or of the whole entry when it
    /// has none.
    #[must_use]
    pub fn type_span(&self) -> RelativeSpan {
        match self {
            Self::Parameter(parameter) => {
                parameter.r#type().map_or_else(|| parameter.span(), |ty| ty.span())
            }
            Self::SelfParameter(parameter) => parameter.span(),
            Self::Ellipsis(ellipsis) => ellipsis.span(),
        }
    }

    #[must_use]
    pub const fn as_self_parameter(&self) -> Option<&SelfParameter> {
        match self {
            Self::SelfParameter(parameter) => Some(parameter),
            Self::Parameter(_) | Self::Ellipsis(_) => None,
        }
    }
}

abstract_tree::abstract_tree! {
    #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
    /// The `&'a mut` of a shorthand `self` parameter.
    pub struct SelfReference {
        pub ampersand: Punctuation = '&',
        pub lifetime: Lifetime = ast::<Lifetime>().optional(),
        pub mut_keyword: Keyword = expect::Keyword::Mut.optional()
    }
}

impl SelfReference {
    /// Returns the written lifetime, or `None` when the lifetime is elided.
    #[must_use]
    pub fn explicit_lifetime(&self) -> Option<Lifetime> {
        self.lifetime().filter(|lifetime| !lifetime.is_placeholder())
    }
}

abstract_tree::abstract_tree! {
    #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
    /// A `self` parameter typed by its implementation, as `&mut self`.
    pub struct SelfParameter {
        pub reference: SelfReference = ast::<SelfReference>().optional(),
        pub self_name: Identifier = expect::IdentifierValue::SelfValue
    }
}

abstract_tree::abstract_tree! {
    #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
    pub struct Ellipsis {
        pub first: Punctuation = '.',
        pub second: Punctuation = '.'.no_prior_insignificant(),
        pub third: Punctuation = '.'.no_prior_insignificant()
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
    pub struct Parameter {
        pub irrefutable_pattern: IrrefutablePattern
            = ast::<IrrefutablePattern>(),
        pub colon: Punctuation = ':',
        pub r#type: ParameterType = ast::<ParameterType>()
    }
}

// Callable sugar is available only as a complete definition parameter
// annotation.
abstract_tree::abstract_tree! {
    #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
    pub enum ParameterType {
        CallableSugar(Callable = ast::<Callable>()),
        Type(Type = ast::<Type>())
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
    pub struct CallableReturnType {
        pub arrow: Arrow = ast::<Arrow>(),
        pub r#type: Type = ast::<Type>()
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
    pub struct Callable {
        pub def_keyword: Keyword = expect::Keyword::Def,
        pub parameters: CallableParameterList = ast::<CallableParameterList>(),
        pub return_type: CallableReturnType = ast::<CallableReturnType>().optional(),
        pub effect_row: EffectRowAnnotation = ast::<EffectRowAnnotation>().optional()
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
    pub struct CallableParameterList {
        pub parameters: #[multi] Type = ast::<Type>()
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
    pub struct ReturnType {
        pub arrow: Arrow = ast::<Arrow>(),
        pub r#type: Type = ast::<Type>()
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
    pub struct Def {
        pub signature: DefSignature = ast::<DefSignature>(),
        pub block: Block = ast::<Block>()
    }
}
