use qbice::{Decode, Encode, Query, StableHash};

use crate::GlobalSymbolID;

/// Determines whether a particular effect is linear.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Encode, Decode, Query, StableHash,
)]
#[extend(name = get_effect_linearity, by_val)]
#[value(bool)]
pub struct Key {
    pub symbol_id: GlobalSymbolID,
}
