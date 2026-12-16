use qbice::{Decode, Encode, StableHash};
use rayc_type::ty::Mutability;

use crate::typed_expr::{SubExpr, SubExprs, TypedExprID};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
pub struct RefOf {
    pointee: TypedExprID,
    mutability: Mutability,
}

impl RefOf {
    #[must_use]
    pub const fn new(pointee: TypedExprID, mutability: Mutability) -> Self {
        Self { pointee, mutability }
    }

    #[must_use]
    pub const fn pointee(&self) -> TypedExprID { self.pointee }

    #[must_use]
    pub const fn mutability(&self) -> Mutability { self.mutability }
}

impl SubExprs for RefOf {
    fn sub_exprs(&self) -> impl Iterator<Item = SubExpr> {
        std::iter::once(SubExpr::unconditional(self.pointee))
    }
}
