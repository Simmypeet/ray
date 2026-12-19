use qbice::{Decode, Encode, StableHash};

use crate::typed_expr::{SubExpr, SubExprs, TypedExprID};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
pub struct Return {
    value: Option<TypedExprID>,
}

impl Return {
    #[must_use]
    pub const fn new_unit() -> Self { Self { value: None } }

    #[must_use]
    pub const fn new_with_value(value: TypedExprID) -> Self { Self { value: Some(value) } }

    #[must_use]
    pub const fn value(&self) -> Option<TypedExprID> { self.value }
}

impl SubExprs for Return {
    fn sub_exprs(&self) -> impl Iterator<Item = SubExpr> {
        self.value.into_iter().map(SubExpr::unconditional)
    }
}
