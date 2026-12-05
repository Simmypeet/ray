//! What resolution reads: the site it resolves at and the polymorphic
//! variables in scope there.

use std::{fmt, ops::Deref};

use bon::Builder;
use qbice::storage::intern::Interned;
use rayc_qbice::TrackedEngine;
use rayc_symbol::{
    GlobalSymbolID,
    parent::get_parent_global,
    symbol_kind::{SymbolKind, get_symbol_kind},
};
use rayc_syntax::path::PathRoot;
use rayc_type::{
    poly_var::{GlobalPolyVarID, PolyVarMap, PolyVarStack, get_poly_var_map},
    subst::{Subst, Substitutable},
    trait_ref::TraitRef,
    ty::{
        Mutability, Primitive, Ty, TyKind, args::Args, effect_row::EffectLabel,
        self_instance::SelfInstance,
    },
};

use crate::resolver::{find_module_path_root, find_path_symbol};

/// The immutable context syntax is resolved in.
#[derive(Clone, Copy, Builder)]
pub struct Environment<'a> {
    engine: &'a TrackedEngine,
    site: GlobalSymbolID,
    poly_var_stack: Option<&'a PolyVarStack>,

    /// The map of `site` while it is being built, read instead of querying it.
    building_poly_var_map: Option<&'a PolyVarMap>,
}

impl fmt::Debug for Environment<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Environment")
            .field("site", &self.site)
            .field("poly_var_stack", &self.poly_var_stack)
            .field("building_poly_var_map", &self.building_poly_var_map)
            .finish_non_exhaustive()
    }
}

/// The parameters of a symbol, borrowed while its map is being built.
#[derive(Debug)]
pub(crate) enum Parameters<'a> {
    Building(&'a PolyVarMap),
    Queried(Interned<PolyVarMap>),
}

impl Deref for Parameters<'_> {
    type Target = PolyVarMap;

    fn deref(&self) -> &PolyVarMap {
        match self {
            Self::Building(parameters) => parameters,
            Self::Queried(parameters) => parameters,
        }
    }
}

impl<'a> Environment<'a> {
    #[must_use]
    pub const fn engine(&self) -> &'a TrackedEngine { self.engine }

    #[must_use]
    pub const fn site(&self) -> GlobalSymbolID { self.site }

    pub(crate) async fn self_instance(&self) -> Option<SelfInstance> {
        let parent = self.engine.get_parent_global(self.site).await?;
        (self.engine.get_symbol_kind(parent).await == SymbolKind::Trait)
            .then_some(SelfInstance::new(parent))
    }

    pub(crate) async fn find_module_path_root(&self, root: &PathRoot) -> Option<GlobalSymbolID> {
        find_module_path_root(self.engine, self.site, root).await
    }

    pub(crate) async fn find_path_symbol(
        &self,
        previous: Option<GlobalSymbolID>,
        name: &str,
    ) -> Option<GlobalSymbolID> {
        find_path_symbol(self.engine, self.site, previous, name).await
    }

    pub(crate) fn search_poly_var(&self, name: &str) -> Option<GlobalPolyVarID> {
        self.building_poly_var_map
            .and_then(|x| x.find_by_name(name).map(|x| GlobalPolyVarID::new(self.site, x)))
            .or_else(|| self.poly_var_stack.and_then(|x| x.find_by_name(name)))
    }

    pub(crate) async fn poly_var_trait_ref(&self, id: GlobalPolyVarID) -> Option<TraitRef> {
        if let Some(building_poly_var_map) = self.building_poly_var_map
            && id.parent_id() == self.site
        {
            return building_poly_var_map.trait_ref_of(id.id()).cloned();
        }

        let poly_var_map = self.engine.get_poly_var_map(id.parent_id()).await;
        poly_var_map.trait_ref_of(id.id()).cloned()
    }

    pub(crate) async fn type_kind(&self, ty: &Interned<Ty>) -> TyKind {
        if let Ty::PolyVar(id) = &**ty
            && let Some(kind) = self.poly_var_stack.and_then(|x| x.kind_of(*id))
        {
            return kind;
        }

        if let Ty::PolyVar(id) = &**ty
            && let Some(building_poly_var_map) = self.building_poly_var_map
            && id.parent_id() == self.site
        {
            return building_poly_var_map.kind_of(id.id());
        }

        ty.kind_of(self.engine).await
    }

    pub(crate) async fn symbol_kind(&self, symbol_id: GlobalSymbolID) -> SymbolKind {
        self.engine.get_symbol_kind(symbol_id).await
    }

    /// Returns the parameters that arguments of `symbol_id` instantiate.
    pub(crate) async fn argument_parameters(
        &self,
        symbol_id: GlobalSymbolID,
    ) -> Option<Parameters<'a>> {
        if symbol_id == self.site
            && let Some(parameters) = self.building_poly_var_map
        {
            return Some(Parameters::Building(parameters));
        }

        let symbol_kind = self.engine.get_symbol_kind(symbol_id).await;
        if symbol_kind.has_poly_var_map() {
            Some(Parameters::Queried(self.engine.get_poly_var_map(symbol_id).await))
        } else {
            None
        }
    }

    pub(crate) async fn apply_subst_to_trait_ref(
        &self,
        trait_ref: &TraitRef,
        subst: &Subst,
    ) -> TraitRef {
        trait_ref.apply_subst_or_clone(subst, self.engine).await
    }

    pub(crate) async fn compose_subst(&self, subst: &mut Subst, new_subst: &Subst) {
        subst.compose(new_subst, self.engine).await;
    }

    pub(crate) fn new_primitive_type(&self, primitive: Primitive) -> Interned<Ty> {
        Ty::new_primitive(primitive, self.engine)
    }

    pub(crate) fn new_error_type(&self, kind: TyKind) -> Interned<Ty> {
        Ty::new_error(kind, self.engine)
    }

    pub(crate) fn new_pointer_type(
        &self,
        pointee: Interned<Ty>,
        mutability: Mutability,
    ) -> Interned<Ty> {
        Ty::new_pointer(pointee, mutability, self.engine)
    }

    pub(crate) fn new_tuple_type(&self, elements: Vec<Interned<Ty>>) -> Interned<Ty> {
        Ty::new_tuple(self.engine.intern_unsized(elements), self.engine)
    }

    pub(crate) fn new_effect_label(
        &self,
        effect_id: GlobalSymbolID,
        args: Args,
    ) -> Interned<EffectLabel> {
        self.engine.intern(EffectLabel::new(effect_id, args))
    }

    pub(crate) fn new_args(&self, args: impl IntoIterator<Item = Interned<Ty>>) -> Args {
        Args::new(args, self.engine)
    }

    pub(crate) fn new_instance_type(&self, symbol_id: GlobalSymbolID, args: Args) -> Interned<Ty> {
        Ty::new_instance(symbol_id, args, self.engine)
    }

    pub(crate) fn new_struct_type(&self, symbol_id: GlobalSymbolID, args: Args) -> Interned<Ty> {
        Ty::new_struct(symbol_id, args, self.engine)
    }

    pub(crate) fn new_enum_type(&self, symbol_id: GlobalSymbolID, args: Args) -> Interned<Ty> {
        Ty::new_enum(symbol_id, args, self.engine)
    }

    pub(crate) fn new_poly_var_type_from_id(&self, id: GlobalPolyVarID) -> Interned<Ty> {
        Ty::new_poly_var(id, self.engine)
    }
}
