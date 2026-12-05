//! Trait instances and the trait or instance members a path selects.

use qbice::storage::intern::Interned;
use rayc_symbol::{GlobalSymbolID, symbol_kind::SymbolKind};
use rayc_type::{
    poly_var::GlobalPolyVarID,
    subst::Subst,
    trait_ref::TraitRef,
    ty::{Ty, application::View as ApplicationView, args::Args, self_instance::SelfInstance},
};

use super::substitution;

/// A resolved global trait instance and its arguments.
#[derive(Debug, Clone)]
pub struct Instance {
    symbol_id: GlobalSymbolID,
    args: Args,
}

impl Instance {
    pub(super) const fn new(symbol_id: GlobalSymbolID, args: Args) -> Self {
        Self { symbol_id, args }
    }

    #[must_use]
    pub const fn symbol_id(&self) -> GlobalSymbolID { self.symbol_id }

    #[must_use]
    pub const fn args(&self) -> &Args { &self.args }
}

/// A trait member selected through a named trait or its self dictionary.
#[derive(Debug, Clone)]
pub enum TraitMemberParent {
    /// Trait identity without a dictionary.
    Named(TraitRef),
    /// The rigid dictionary supplied by the enclosing trait body.
    This(SelfInstance),
}

/// A method or associated type retaining its parent provenance.
#[derive(Debug, Clone)]
pub struct TraitMember {
    parent: TraitMemberParent,
    kind: SymbolKind,
    symbol_id: GlobalSymbolID,
    args: Args,
}

impl TraitMember {
    pub(super) const fn new(
        parent: TraitMemberParent,
        kind: SymbolKind,
        symbol_id: GlobalSymbolID,
        args: Args,
    ) -> Self {
        Self { parent, kind, symbol_id, args }
    }

    pub(super) const fn kind(&self) -> SymbolKind { self.kind }

    #[must_use]
    pub const fn parent(&self) -> &TraitMemberParent { &self.parent }

    #[must_use]
    pub const fn args(&self) -> &Args { &self.args }

    #[must_use]
    pub const fn symbol_id(&self) -> GlobalSymbolID { self.symbol_id }

    /// Builds the substitution for the parent trait and selected definition.
    pub async fn substitution(&self, engine: &rayc_qbice::TrackedEngine) -> Subst {
        let trait_ref = match &self.parent {
            TraitMemberParent::Named(reference) => reference.clone(),
            TraitMemberParent::This(instance) => instance.trait_ref(engine).await,
        };
        let mut subst = substitution(trait_ref.trait_id(), trait_ref.args(), engine).await;
        subst.compose(&substitution(self.symbol_id, &self.args, engine).await, engine).await;
        subst
    }
}

/// A method or associated type selected through a concrete trait instance.
#[derive(Debug, Clone)]
pub struct ResolvedInstanceMember {
    kind: SymbolKind,
    instance: Interned<Ty>,
    symbol_id: GlobalSymbolID,
    args: Args,
}

impl ResolvedInstanceMember {
    pub(super) const fn new(
        instance: Interned<Ty>,
        kind: SymbolKind,
        symbol_id: GlobalSymbolID,
        args: Args,
    ) -> Self {
        Self { kind, instance, symbol_id, args }
    }

    pub(super) const fn kind(&self) -> SymbolKind { self.kind }

    #[must_use]
    pub const fn args(&self) -> &Args { &self.args }

    /// Returns the parent instance type.
    ///
    /// This type is guaranteed to be a concrete instance application.
    #[must_use]
    pub const fn instance(&self) -> &Interned<Ty> { &self.instance }

    #[must_use]
    pub const fn symbol_id(&self) -> GlobalSymbolID { self.symbol_id }

    /// Builds the substitution for the parent instance and selected definition.
    pub async fn substitution(&self, engine: &rayc_qbice::TrackedEngine) -> Subst {
        let Ty::Application(application) = &*self.instance else {
            unreachable!("a resolved instance definition should have a concrete instance")
        };
        let ApplicationView::Instance(instance) = application.view() else {
            unreachable!("a resolved instance definition should have instance kind")
        };
        let args = Args::new(instance.args().iter().cloned(), engine);
        let mut subst = substitution(instance.symbol_id(), &args, engine).await;
        subst.compose(&substitution(self.symbol_id, &self.args, engine).await, engine).await;
        subst
    }
}

/// A method or associated type selected through an instance polymorphic
/// variable.
#[derive(Debug, Clone)]
pub struct UnresolvedInstanceMember {
    kind: SymbolKind,
    trait_ref: TraitRef,
    instance: GlobalPolyVarID,
    trait_member_id: GlobalSymbolID,
    args: Args,
}

impl UnresolvedInstanceMember {
    pub(super) const fn new(
        instance: GlobalPolyVarID,
        trait_ref: TraitRef,
        kind: SymbolKind,
        trait_member_id: GlobalSymbolID,
        args: Args,
    ) -> Self {
        Self { kind, trait_ref, instance, trait_member_id, args }
    }

    pub(super) const fn kind(&self) -> SymbolKind { self.kind }

    #[must_use]
    pub const fn args(&self) -> &Args { &self.args }

    /// Returns the unresolved parent instance polymorphic variable.
    ///
    /// This variable is guaranteed to have instance kind.
    #[must_use]
    pub const fn instance(&self) -> GlobalPolyVarID { self.instance }

    /// Returns the trait reference that the unresolved parent instance
    /// implements.
    #[must_use]
    pub const fn trait_ref(&self) -> &TraitRef { &self.trait_ref }

    /// Returns the selected symbol ID, which is guaranteed to identify a
    /// [`SymbolKind::TraitDef`] or [`SymbolKind::TraitType`].
    #[must_use]
    pub const fn trait_member_id(&self) -> GlobalSymbolID { self.trait_member_id }

    /// Builds the substitution for the unresolved parent trait and selected
    /// definition.
    pub async fn substitution(&self, engine: &rayc_qbice::TrackedEngine) -> Subst {
        let trait_ref = &self.trait_ref;
        let mut subst = substitution(trait_ref.trait_id(), trait_ref.args(), engine).await;
        subst.insert(
            SelfInstance::new(trait_ref.trait_id()),
            Ty::new_poly_var(self.instance, engine),
        );
        subst.compose(&substitution(self.trait_member_id, &self.args, engine).await, engine).await;
        subst
    }
}
