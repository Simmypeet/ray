use qbice::{Decode, Encode, StableHash};

use crate::typed_expr::{SubExpr, SubExprs};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
pub struct Continue;

impl SubExprs for Continue {
    fn sub_exprs(&self) -> impl Iterator<Item = SubExpr> { std::iter::empty() }
}
