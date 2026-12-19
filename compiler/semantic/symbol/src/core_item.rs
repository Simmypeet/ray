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
    DropTrait,
    DropMethod,
    NoDropStruct,
    CoroutineTrait,
    CoroutineReturn,
    CoroutineEffect,
    ContinuationStruct,

    Intrinsic(Intrinsic),
}

impl CoreItem {
    /// Every core item; extend it with each new variant.
    pub const ALL: [Self; 16] = [
        Self::DefTrait,
        Self::DefCall,
        Self::DefArgs,
        Self::DefReturn,
        Self::DefEffect,
        Self::Copy,
        Self::DropTrait,
        Self::DropMethod,
        Self::NoDropStruct,
        Self::CoroutineTrait,
        Self::CoroutineReturn,
        Self::CoroutineEffect,
        Self::ContinuationStruct,
        Self::Intrinsic(Intrinsic::Ptr(PtrIntrinsic::Mut(MutPtrInstrinsic::Write))),
        Self::Intrinsic(Intrinsic::Ptr(PtrIntrinsic::Mut(MutPtrInstrinsic::Read))),
        Self::Intrinsic(Intrinsic::Ptr(PtrIntrinsic::Const(ConstPtrIntrinsic::Read))),
    ];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Encode, Decode, StableHash)]
pub enum Intrinsic {
    Ptr(PtrIntrinsic),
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
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Encode, Decode, StableHash)]
pub enum ConstPtrIntrinsic {
    Read,
}

impl PtrIntrinsic {
    /// Whether the intrinsic is a member of `impl[t] *mut t:`.
    #[must_use]
    pub const fn is_mutable(self) -> bool {
        match self {
            Self::Mut(_) => true,
            Self::Const(_) => false,
        }
    }

    /// Returns the name of the intrinsic's declaration in core.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Mut(MutPtrInstrinsic::Write) => "write",
            Self::Mut(MutPtrInstrinsic::Read) | Self::Const(ConstPtrIntrinsic::Read) => "read",
        }
    }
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
    /// Panics if the registry lacks `item`, which only an incomplete test mock
    /// does.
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
