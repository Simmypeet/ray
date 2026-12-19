//! Structural discovery through the ordinary core symbol table.
use linkme::distributed_slice;
use qbice::{executor, program::Registration, storage::intern::Interned};
use rayc_qbice::{Config, RAY_PROGRAM, TrackedEngine};
use rayc_symbol::{
    GlobalSymbolID, calculate_core_root_target_module_id,
    core_item::{CoreItem, CoreRegistry, Intrinsic, PtrIntrinsic, RegistryKey},
    member::get_members,
    name::get_name,
    symbol_kind::{SymbolKind, get_all_impl_ids, get_symbol_kind},
    syntax::get_impl_type_syntax,
};
use rayc_syntax::r#type::Type;
use rayc_target::TargetID;

async fn find(
    engine: &TrackedEngine,
    role: CoreItem,
    parent: GlobalSymbolID,
    name: &str,
    expected: SymbolKind,
) -> GlobalSymbolID {
    let members = engine.get_members(parent).await;

    // Include redefinitions kept in the ordinary table's unnamed member set.
    let mut matches = Vec::new();
    for id in members.all_ids() {
        let id = TargetID::CORE.make_global(id);
        if engine.get_name(id).await.as_ref() == name {
            matches.push(id);
        }
    }

    assert_eq!(matches.len(), 1, "invalid core item {role:?}: expected one {name} declaration");
    let id = matches[0];
    let actual = engine.get_symbol_kind(id).await;
    assert_eq!(actual, expected, "invalid core item {role:?}: wrong symbol kind for {name}");

    id
}

/// Finds the core `impl[t] *t:` or `impl[t] *mut t:` by its written type.
async fn find_pointer_impl(engine: &TrackedEngine, mutable: bool) -> GlobalSymbolID {
    let mut matches = Vec::new();
    for id in engine.get_all_impl_ids(TargetID::CORE).await.iter().copied() {
        let id = TargetID::CORE.make_global(id);
        let pointer = engine.get_impl_type_syntax(id).await.and_then(Type::into_pointer);
        if pointer.is_some_and(|pointer| pointer.mut_keyword().is_some() == mutable) {
            matches.push(id);
        }
    }

    assert_eq!(matches.len(), 1, "invalid core: expected one pointer impl, mutable: {mutable}");
    matches[0]
}

/// The core declarations whose members are core items.
struct Parents {
    root: GlobalSymbolID,
    def: GlobalSymbolID,
    drop: GlobalSymbolID,
    coroutine: GlobalSymbolID,
    mut_ptr: GlobalSymbolID,
    const_ptr: GlobalSymbolID,
}

impl Parents {
    async fn find(engine: &TrackedEngine) -> Self {
        let root = TargetID::CORE.make_global(calculate_core_root_target_module_id());
        let def = find(engine, CoreItem::DefTrait, root, "Def", SymbolKind::Trait).await;
        let drop = find(engine, CoreItem::DropTrait, root, "Drop", SymbolKind::Trait).await;
        let coroutine =
            find(engine, CoreItem::CoroutineTrait, root, "Coroutine", SymbolKind::Trait).await;

        Self {
            root,
            def,
            drop,
            coroutine,
            mut_ptr: find_pointer_impl(engine, true).await,
            const_ptr: find_pointer_impl(engine, false).await,
        }
    }

    async fn locate(&self, engine: &TrackedEngine, item: CoreItem) -> GlobalSymbolID {
        match item {
            CoreItem::DefTrait => self.def,
            CoreItem::DefCall => find(engine, item, self.def, "call", SymbolKind::TraitDef).await,
            CoreItem::DefArgs => find(engine, item, self.def, "Args", SymbolKind::TraitType).await,
            CoreItem::DefReturn => {
                find(engine, item, self.def, "Return", SymbolKind::TraitType).await
            }
            CoreItem::DefEffect => {
                find(engine, item, self.def, "Effect", SymbolKind::TraitType).await
            }
            CoreItem::Copy => find(engine, item, self.root, "Copy", SymbolKind::Marker).await,
            CoreItem::DropTrait => self.drop,
            CoreItem::DropMethod => {
                find(engine, item, self.drop, "drop", SymbolKind::TraitDef).await
            }
            CoreItem::NoDropStruct => {
                find(engine, item, self.root, "NoDrop", SymbolKind::Struct).await
            }
            CoreItem::CoroutineTrait => self.coroutine,
            CoreItem::CoroutineReturn => {
                find(engine, item, self.coroutine, "Return", SymbolKind::TraitType).await
            }
            CoreItem::CoroutineEffect => {
                find(engine, item, self.coroutine, "Effect", SymbolKind::TraitType).await
            }
            CoreItem::ContinuationStruct => {
                find(engine, item, self.root, "Continuation", SymbolKind::Struct).await
            }
            CoreItem::Intrinsic(Intrinsic::Ptr(ptr)) => {
                let impl_id = self.pointer_impl(ptr);
                find(engine, item, impl_id, ptr.name(), SymbolKind::ImplDef).await
            }
        }
    }

    const fn pointer_impl(&self, ptr: PtrIntrinsic) -> GlobalSymbolID {
        if ptr.is_mutable() { self.mut_ptr } else { self.const_ptr }
    }
}

#[executor(config = Config)]
async fn core_registry_executor(_: &RegistryKey, engine: &TrackedEngine) -> Interned<CoreRegistry> {
    let parents = Parents::find(engine).await;

    let mut items = Vec::with_capacity(CoreItem::ALL.len());
    for item in CoreItem::ALL {
        items.push((item, parents.locate(engine, item).await));
    }

    engine.intern(CoreRegistry::new(items))
}

#[distributed_slice(RAY_PROGRAM)]
static CORE_REGISTRY_EXECUTOR: Registration<Config> =
    Registration::new::<RegistryKey, CoreRegistryExecutor>();
