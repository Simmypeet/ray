use qbice::{Decode, Encode, StableHash};
use rayc_parser::{
    abstract_tree,
    expect::{self, Fragment},
    parser::{ParserExt, ast},
};

use crate::{
    Keyword, Passable, def::Def, effect::TypeParameterList, given::GivenParameterList,
    r#type::Type, where_clause::WhereClause,
};

abstract_tree::abstract_tree! {
    #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
    #{fragment = Fragment::Indentation}
    pub struct ImplementationBody {
        pub definitions: #[multi] Passable<Def>
            = ast::<Passable<Def>>().line().repeat_all()
    }
}

abstract_tree::abstract_tree! {
    #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
    /// An inherent implementation, `impl[a] Vector[a]:`, whose definitions
    /// are the methods and associated functions of the type.
    pub struct Implementation {
        pub impl_keyword: Keyword = expect::Keyword::Impl,
        pub type_parameters: TypeParameterList = ast::<TypeParameterList>().optional(),
        pub given_parameter_list: GivenParameterList = ast::<GivenParameterList>().optional(),
        pub self_type: Type = ast::<Type>(),
        pub where_clause: WhereClause = ast::<WhereClause>().optional(),
        pub body: ImplementationBody = ast::<ImplementationBody>()
    }
}
