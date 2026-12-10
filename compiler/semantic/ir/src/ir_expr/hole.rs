use qbice::{Decode, Encode, StableHash, storage::intern::Interned};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode)]
pub struct Hole {
    name: Interned<str>,
}

impl Hole {
    #[must_use]
    pub const fn new(name: Interned<str>) -> Self { Self { name } }

    #[must_use]
    pub const fn name(&self) -> &Interned<str> { &self.name }
}
