use qbice::{Decode, Encode, StableHash, storage::intern::Interned};

use crate::typed_expr::{SubExprs, TypedExprID};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode)]
pub struct Panic {
    message: Option<Interned<str>>,
}

impl Panic {
    #[must_use]
    pub const fn new(message: Option<Interned<str>>) -> Self { Self { message } }

    #[must_use]
    pub const fn message(&self) -> Option<&Interned<str>> { self.message.as_ref() }
}

impl SubExprs for Panic {
    fn sub_exprs(&self) -> impl Iterator<Item = TypedExprID> { std::iter::empty() }
}
