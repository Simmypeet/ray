use qbice::{Decode, Encode, StableHash};
use rayc_lexical::tree::DelimiterKind;
use rayc_parser::{
    abstract_tree,
    expect::{self, Fragment},
    parser::{ParserExt, ast},
};

use crate::{
    Keyword, Punctuation,
    attribute::Attribute,
    effect_row::EffectRow,
    path::Path,
    r#type::{Lifetime, Type},
};

// `bounded` is a type, so `'a: 'b` is a lifetime written as a type followed by
// its bound.
abstract_tree::abstract_tree! {
    #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
    pub struct OutlivesPredicate {
        pub bounded: Type = ast::<Type>(),
        pub colon: Punctuation = ':',
        pub bound: Lifetime = ast::<Lifetime>()
    }
}

abstract_tree::abstract_tree! {
    #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
    pub struct MarkerPredicate {
        pub implementor: Type = ast::<Type>(),
        pub colon: Punctuation = ':',
        pub marker: Path = ast::<Path>()
    }
}

abstract_tree::abstract_tree! {
    #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
    pub struct TypeEquality {
        pub left: Type = ast::<Type>(),
        pub equals: Punctuation = '=',
        pub right_operand: EqualityRightOperand = ast::<EqualityRightOperand>()
    }
}

// Field extraction selects the first child of a matching syntax type. Wrap
// the right operand so it remains distinct from the left operand.
abstract_tree::abstract_tree! {
    #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
    pub struct EqualityRightOperand {
        pub r#type: Type = ast::<Type>()
    }
}

impl TypeEquality {
    #[must_use]
    pub fn right(&self) -> Option<Type> {
        self.right_operand().and_then(|operand| operand.r#type())
    }
}

abstract_tree::abstract_tree! {
    #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
    /// Two effect rows that agree: no label of one can capture a part of the
    /// other.
    pub struct AgreementPredicate {
        pub left: EffectRow = ast::<EffectRow>(),
        pub tilde: Punctuation = '~',
        pub right_operand: AgreementRightOperand = ast::<AgreementRightOperand>()
    }
}

// Kept apart from the left operand, as `EqualityRightOperand` is.
abstract_tree::abstract_tree! {
    #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
    pub struct AgreementRightOperand {
        pub effect_row: EffectRow = ast::<EffectRow>()
    }
}

impl AgreementPredicate {
    #[must_use]
    pub fn right(&self) -> Option<EffectRow> {
        self.right_operand().and_then(|operand| operand.effect_row())
    }
}

abstract_tree::abstract_tree! {
    #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
    #{fragment = Fragment::Delimited(DelimiterKind::Parenthesis)}
    pub struct AttributeItemList {
        pub paths: #[multi] Path = ast::<Path>().repeat_all_with_separator(',')
    }
}

abstract_tree::abstract_tree! {
    #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
    pub struct AttributePredicate {
        pub attribute: Attribute = ast::<Attribute>(),
        pub items: AttributeItemList = ast::<AttributeItemList>()
    }
}

abstract_tree::abstract_tree! {
    #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
    pub enum Constraint {
        TypeEquality(TypeEquality = ast::<TypeEquality>()),
        OutlivesPredicate(OutlivesPredicate = ast::<OutlivesPredicate>()),
        MarkerPredicate(MarkerPredicate = ast::<MarkerPredicate>()),
        AgreementPredicate(AgreementPredicate = ast::<AgreementPredicate>()),
        AttributePredicate(AttributePredicate = ast::<AttributePredicate>())
    }
}

abstract_tree::abstract_tree! {
    #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
    #{fragment = Fragment::Delimited(DelimiterKind::Parenthesis)}
    pub struct Constraints {
        pub constraints: #[multi] Constraint = ast::<Constraint>()
            .repeat_all_with_separator(',')
    }
}

abstract_tree::abstract_tree! {
    #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
    pub struct WhereClause {
        pub where_keyword: Keyword = expect::Keyword::Where.new_line_significant(true),
        pub constraints: Constraints = ast::<Constraints>().new_line_significant(true)
    }
}
