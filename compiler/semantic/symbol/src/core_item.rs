//! Tracked identities of declarations understood by the compiler.
use qbice::{Decode, Encode, Identifiable, Query, StableHash, storage::intern::Interned};
use rayc_extend::extend;
use rayc_hash::FxHashMap;
use rayc_qbice::TrackedEngine;

use crate::GlobalSymbolID;

/// Closed set of roles in the bundled core contract.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Encode, Decode, StableHash)]
pub enum CoreItem {
    DefTrait,
    DefCall,
    DefArgs,
    DefReturn,
    DefEffect,
    Copy,
    MutPointerCopy,
    ConstPointerCopy,
    DropTrait,
    DropMethod,
    NoDropStruct,
    CoroutineTrait,
    CoroutineReturn,
    CoroutineEffect,
    ContinuationStruct,
    MemModule,
    MutPointerImpl,
    ConstPointerImpl,

    Intrinsic(Intrinsic),
}

impl CoreItem {
    /// Returns the intrinsic this item is, if any.
    #[must_use]
    pub const fn into_intrinsic(self) -> Option<Intrinsic> {
        let Self::Intrinsic(intrinsic) = self else { return None };
        Some(intrinsic)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Encode, Decode, StableHash)]
pub enum Intrinsic {
    Ptr(PtrIntrinsic),
    Mem(MemIntrinsic),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Encode, Decode, StableHash)]
pub enum PtrIntrinsic {
    Mut(MutPtrInstrinsic),
    Const(ConstPtrIntrinsic),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Encode, Decode, StableHash)]
pub enum MutPtrInstrinsic {
    Write,
    Read,
    ToRef,
    Cast,
    CastConst,
    Add,
    Sub,
    Offset,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Encode, Decode, StableHash)]
pub enum ConstPtrIntrinsic {
    Read,
    ToRef,
    Cast,
    Add,
    Sub,
    Offset,
}

/// The members of `core.mem` that the compiler implements.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Encode, Decode, StableHash)]
pub enum MemIntrinsic {
    CastMutRefToPtr,
    CastRefToPtr,
    SizeOf,
    AlignOf,
}

/// The core declarations the compiler understands, mapped both ways.
#[derive(Debug, Clone, PartialEq, Eq, Default, StableHash, Encode, Decode, Identifiable)]
pub struct CoreRegistry {
    symbol_ids: FxHashMap<CoreItem, GlobalSymbolID>,
    core_items: FxHashMap<GlobalSymbolID, CoreItem>,
}

impl CoreRegistry {
    /// Builds the registry from each item and its declaration.
    ///
    /// Panics if an item or a declaration repeats.
    #[must_use]
    pub fn new(items: impl IntoIterator<Item = (CoreItem, GlobalSymbolID)>) -> Self {
        let mut registry = Self::default();
        for (item, symbol_id) in items {
            let previous_symbol = registry.symbol_ids.insert(item, symbol_id);
            let previous_item = registry.core_items.insert(symbol_id, item);
            assert!(previous_symbol.is_none(), "core item {item:?} is registered twice");
            assert!(previous_item.is_none(), "{symbol_id:?} is registered as two core items");
        }

        registry
    }

    /// Returns the declaration of `item`.
    ///
    /// Panics if the registry lacks `item`: core does not declare it, or a test
    /// mock left it out.
    #[must_use]
    pub fn get_core_item_symbol_id(&self, item: CoreItem) -> GlobalSymbolID {
        *self
            .symbol_ids
            .get(&item)
            .unwrap_or_else(|| panic!("core item {item:?} is not registered"))
    }

    /// Returns the core item `symbol_id` declares, if any.
    #[must_use]
    pub fn get_core_item_from_symbol_id(&self, symbol_id: GlobalSymbolID) -> Option<CoreItem> {
        self.core_items.get(&symbol_id).copied()
    }
}

/// Finds every core item in the bundled core target.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Encode, Decode, StableHash, Query,
)]
#[value(Interned<CoreRegistry>)]
#[extend(name = get_core_registry, by_val)]
pub struct RegistryKey;

/// Returns the declaration of `item`.
#[extend]
pub async fn get_core_item(self: &TrackedEngine, item: CoreItem) -> GlobalSymbolID {
    self.get_core_registry().await.get_core_item_symbol_id(item)
}
