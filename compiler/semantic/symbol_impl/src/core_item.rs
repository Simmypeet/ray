//! Discovers the core items by sweeping the core module tree.
use linkme::distributed_slice;
use qbice::{executor, program::Registration, storage::intern::Interned};
use rayc_qbice::{Config, RAY_PROGRAM, TrackedEngine};
use rayc_symbol::{
    GlobalSymbolID, calculate_core_root_target_module_id,
    core_item::{
        ConstPtrIntrinsic, CoreItem, CoreRegistry, Intrinsic, MemIntrinsic, MutPtrInstrinsic,
        PtrIntrinsic, RegistryKey,
    },
    member::try_get_members,
    name::get_name,
    symbol_kind::{SymbolKind, get_symbol_kind},
    syntax::{get_impl_type_syntax, get_marker_implementation_type_syntax},
};
use rayc_target::TargetID;

/// Walks every declaration of core, each of which must be a core item.
async fn sweep(engine: &TrackedEngine) -> Vec<(CoreItem, GlobalSymbolID)> {
    let root = TargetID::CORE.make_global(calculate_core_root_target_module_id());
    let mut items = Vec::new();
    let mut pending = vec![(None, root)];

    while let Some((parent, parent_id)) = pending.pop() {
        let Some(members) = engine.try_get_members(parent_id).await else { continue };

        // Include redefinitions, so that a repeated core item is caught.
        for id in members.all_ids() {
            let id = TargetID::CORE.make_global(id);
            let Some(item) = classify(engine, parent, id).await else {
                let name = engine.get_name(id).await;
                let kind = engine.get_symbol_kind(id).await;
                let parent =
                    parent.map_or_else(|| "the root module".to_owned(), |p| format!("{p:?}"));
                panic!("invalid core: unknown {kind:?} `{}` in {parent}", &*name);
            };
            items.push((item, id));
            pending.push((Some(item), id));
        }
    }

    items
}

/// The core item that `id` declares as a member of `parent`, or of the root
/// module when `parent` is `None`.
async fn classify(
    engine: &TrackedEngine,
    parent: Option<CoreItem>,
    id: GlobalSymbolID,
) -> Option<CoreItem> {
    let kind = engine.get_symbol_kind(id).await;
    let name = engine.get_name(id).await;

    match parent {
        Some(parent) => member_of(parent, kind, &name),
        None if kind == SymbolKind::Impl => pointer_impl(engine, id).await,
        None if kind == SymbolKind::MarkerImplementation => pointer_copy(engine, id).await,
        None => root_member(kind, &name),
    }
}

fn root_member(kind: SymbolKind, name: &str) -> Option<CoreItem> {
    let item = match (kind, name) {
        (SymbolKind::Trait, "Def") => CoreItem::DefTrait,
        (SymbolKind::Marker, "Copy") => CoreItem::Copy,
        (SymbolKind::Trait, "Drop") => CoreItem::DropTrait,
        (SymbolKind::Struct, "NoDrop") => CoreItem::NoDropStruct,
        (SymbolKind::Trait, "Coroutine") => CoreItem::CoroutineTrait,
        (SymbolKind::Struct, "Continuation") => CoreItem::ContinuationStruct,
        (SymbolKind::Module, "mem") => CoreItem::MemModule,
        _ => return None,
    };
    Some(item)
}

/// Tells `impl[t] *mut t:` and `impl[t] *t:` apart by their written type.
async fn pointer_impl(engine: &TrackedEngine, id: GlobalSymbolID) -> Option<CoreItem> {
    let pointer = engine.get_impl_type_syntax(id).await?.into_pointer()?;
    Some(if pointer.mut_keyword().is_some() {
        CoreItem::MutPointerImpl
    } else {
        CoreItem::ConstPointerImpl
    })
}

/// Tells `impl[t] Copy for *mut t` and `impl[t] Copy for *t` apart by their
/// written type.
async fn pointer_copy(engine: &TrackedEngine, id: GlobalSymbolID) -> Option<CoreItem> {
    let pointer = engine.get_marker_implementation_type_syntax(id).await?.into_pointer()?;
    Some(if pointer.mut_keyword().is_some() {
        CoreItem::MutPointerCopy
    } else {
        CoreItem::ConstPointerCopy
    })
}

fn member_of(parent: CoreItem, kind: SymbolKind, name: &str) -> Option<CoreItem> {
    let item = match (parent, kind, name) {
        (CoreItem::DefTrait, SymbolKind::TraitDef, "call") => CoreItem::DefCall,
        (CoreItem::DefTrait, SymbolKind::TraitType, "Args") => CoreItem::DefArgs,
        (CoreItem::DefTrait, SymbolKind::TraitType, "Return") => CoreItem::DefReturn,
        (CoreItem::DefTrait, SymbolKind::TraitType, "Effect") => CoreItem::DefEffect,
        (CoreItem::DropTrait, SymbolKind::TraitDef, "drop") => CoreItem::DropMethod,
        (CoreItem::CoroutineTrait, SymbolKind::TraitType, "Return") => CoreItem::CoroutineReturn,
        (CoreItem::CoroutineTrait, SymbolKind::TraitType, "Effect") => CoreItem::CoroutineEffect,
        (CoreItem::MemModule, SymbolKind::Def, "castMutRefToPtr") => {
            CoreItem::Intrinsic(Intrinsic::Mem(MemIntrinsic::CastMutRefToPtr))
        }
        (CoreItem::MemModule, SymbolKind::Def, "castRefToPtr") => {
            CoreItem::Intrinsic(Intrinsic::Mem(MemIntrinsic::CastRefToPtr))
        }
        (CoreItem::MemModule, SymbolKind::Def, "sizeOf") => {
            CoreItem::Intrinsic(Intrinsic::Mem(MemIntrinsic::SizeOf))
        }
        (CoreItem::MemModule, SymbolKind::Def, "alignOf") => {
            CoreItem::Intrinsic(Intrinsic::Mem(MemIntrinsic::AlignOf))
        }
        (CoreItem::MutPointerImpl, SymbolKind::ImplDef, "write") => {
            CoreItem::Intrinsic(Intrinsic::Ptr(PtrIntrinsic::Mut(MutPtrInstrinsic::Write)))
        }
        (CoreItem::MutPointerImpl, SymbolKind::ImplDef, "read") => {
            CoreItem::Intrinsic(Intrinsic::Ptr(PtrIntrinsic::Mut(MutPtrInstrinsic::Read)))
        }
        (CoreItem::MutPointerImpl, SymbolKind::ImplDef, "toRef") => {
            CoreItem::Intrinsic(Intrinsic::Ptr(PtrIntrinsic::Mut(MutPtrInstrinsic::ToRef)))
        }
        (CoreItem::MutPointerImpl, SymbolKind::ImplDef, "cast") => {
            CoreItem::Intrinsic(Intrinsic::Ptr(PtrIntrinsic::Mut(MutPtrInstrinsic::Cast)))
        }
        (CoreItem::MutPointerImpl, SymbolKind::ImplDef, "castConst") => {
            CoreItem::Intrinsic(Intrinsic::Ptr(PtrIntrinsic::Mut(MutPtrInstrinsic::CastConst)))
        }
        (CoreItem::MutPointerImpl, SymbolKind::ImplDef, "add") => {
            CoreItem::Intrinsic(Intrinsic::Ptr(PtrIntrinsic::Mut(MutPtrInstrinsic::Add)))
        }
        (CoreItem::MutPointerImpl, SymbolKind::ImplDef, "sub") => {
            CoreItem::Intrinsic(Intrinsic::Ptr(PtrIntrinsic::Mut(MutPtrInstrinsic::Sub)))
        }
        (CoreItem::MutPointerImpl, SymbolKind::ImplDef, "offset") => {
            CoreItem::Intrinsic(Intrinsic::Ptr(PtrIntrinsic::Mut(MutPtrInstrinsic::Offset)))
        }
        (CoreItem::ConstPointerImpl, SymbolKind::ImplDef, "read") => {
            CoreItem::Intrinsic(Intrinsic::Ptr(PtrIntrinsic::Const(ConstPtrIntrinsic::Read)))
        }
        (CoreItem::ConstPointerImpl, SymbolKind::ImplDef, "toRef") => {
            CoreItem::Intrinsic(Intrinsic::Ptr(PtrIntrinsic::Const(ConstPtrIntrinsic::ToRef)))
        }
        (CoreItem::ConstPointerImpl, SymbolKind::ImplDef, "cast") => {
            CoreItem::Intrinsic(Intrinsic::Ptr(PtrIntrinsic::Const(ConstPtrIntrinsic::Cast)))
        }
        (CoreItem::ConstPointerImpl, SymbolKind::ImplDef, "add") => {
            CoreItem::Intrinsic(Intrinsic::Ptr(PtrIntrinsic::Const(ConstPtrIntrinsic::Add)))
        }
        (CoreItem::ConstPointerImpl, SymbolKind::ImplDef, "sub") => {
            CoreItem::Intrinsic(Intrinsic::Ptr(PtrIntrinsic::Const(ConstPtrIntrinsic::Sub)))
        }
        (CoreItem::ConstPointerImpl, SymbolKind::ImplDef, "offset") => {
            CoreItem::Intrinsic(Intrinsic::Ptr(PtrIntrinsic::Const(ConstPtrIntrinsic::Offset)))
        }
        _ => return None,
    };
    Some(item)
}

#[executor(config = Config)]
async fn core_registry_executor(_: &RegistryKey, engine: &TrackedEngine) -> Interned<CoreRegistry> {
    engine.intern(CoreRegistry::new(sweep(engine).await))
}

#[distributed_slice(RAY_PROGRAM)]
static CORE_REGISTRY_EXECUTOR: Registration<Config> =
    Registration::new::<RegistryKey, CoreRegistryExecutor>();
