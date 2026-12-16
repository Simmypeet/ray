use qbice::{Decode, Encode, StableHash};

use crate::typed_expr::{SubExpr, SubExprs, TypedExprID};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
pub struct NeverToAny {
    operand: TypedExprID,
}

impl NeverToAny {
    #[must_use]
    pub const fn new(operand: TypedExprID) -> Self { Self { operand } }

    #[must_use]
    pub const fn operand(&self) -> TypedExprID { self.operand }
}

impl SubExprs for NeverToAny {
    fn sub_exprs(&self) -> impl Iterator<Item = SubExpr> {
        std::iter::once(SubExpr::unconditional(self.operand))
    }
}
