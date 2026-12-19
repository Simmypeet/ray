use qbice::{Decode, Encode, Query, StableHash};

use crate::GlobalSymbolID;

/// Determines the `unsafe`ness of a particular function.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Encode, Decode, Query, StableHash,
)]
#[extend(name = get_unsafeness, by_val)]
#[value(bool)]
pub struct Key {
    pub symbol_id: GlobalSymbolID,
}
