//! Semantic path-resolution results.

mod inherent;
mod instance;
mod resolve;
mod symbol;

pub use inherent::{ImplMember, find_inherent_member};
pub use instance::{
    Instance, ResolvedInstanceMember, TraitMember, TraitMemberParent, UnresolvedInstanceMember,
};
use rayc_symbol::{GlobalSymbolID, symbol_kind::SymbolKind};
use rayc_type::{
    poly_var::{GlobalPolyVarID, get_poly_var_map},
    subst::Subst,
    trait_ref::TraitRef,
    ty::{args::Args, self_instance::SelfInstance},
};
pub use symbol::{Def, Effect, EffectOperation, Enum, ExternDef, Module, Struct, Variant};

/// The semantic result of resolving a path.
#[derive(Debug, Clone)]
pub enum PathResolution {
    /// A source definition.
    Def(Def),
    /// An external definition.
    ExternDef(ExternDef),
    /// A module.
    Module(Module),
    /// An effect.
    Effect(Effect),
    /// A trait.
    Trait(TraitRef),
    /// A marker.
    Marker(GlobalSymbolID),
    /// A nominal struct.
    Struct(Struct),
    /// A nominal enum.
    Enum(Enum),
    /// A variant of an enum.
    Variant(Variant),
    /// A trait instance.
    Instance(Instance),
    /// A polymorphic type or instance parameter.
    PolyVar(GlobalPolyVarID),
    /// The enclosing trait dictionary.
    SelfInstance(SelfInstance),
    /// A trait member selected through a named trait or its self dictionary.
    TraitMember(TraitMember),
    /// A method or associated type selected through a concrete trait instance.
    ResolvedInstanceMember(ResolvedInstanceMember),
    /// A method or associated type selected through an instance polymorphic
    /// variable.
    UnresolvedInstanceMember(UnresolvedInstanceMember),
    /// An operation belonging to an effect.
    EffectOperation(EffectOperation),
    /// A method or associated function of an inherent implementation.
    ImplMember(ImplMember),
}

/// The reason a path segment could not be resolved.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PathResolutionError {
    /// The path segment has no identifier due to invalid syntax.
    MissingIdentifier,
    /// The identifier does not name a symbol in the searched scope.
    SymbolNotFound,
    /// The resolved symbol has a different kind than the path context requires.
    UnexpectedSymbolKind,
}

impl PathResolution {
    #[must_use]
    pub const fn is_adt(&self) -> bool { matches!(self, Self::Struct(_) | Self::Enum(_)) }

    /// Builds the substitution for this path, including its enclosing trait,
    /// instance, or effect where applicable.
    pub async fn substitution(&self, engine: &rayc_qbice::TrackedEngine) -> Subst {
        match self {
            Self::Def(def) => def.substitution(engine).await,
            Self::ExternDef(_) | Self::Marker(_) | Self::Module(_) | Self::SelfInstance(_) => {
                Subst::new_empty()
            }
            Self::Effect(effect) => effect.substitution(engine).await,
            Self::Struct(struct_) => struct_.substitution(engine).await,
            Self::Enum(enum_) => enum_.substitution(engine).await,
            Self::Variant(variant) => variant.substitution(engine).await,
            Self::Trait(trait_ref) => {
                substitution(trait_ref.trait_id(), trait_ref.args(), engine).await
            }
            Self::Instance(instance) => {
                substitution(instance.symbol_id(), instance.args(), engine).await
            }
            Self::PolyVar(id) => {
                let poly_vars = engine.get_poly_var_map(id.parent_id()).await;
                if let Some(trait_ref) = poly_vars.trait_ref_of(id.id()) {
                    substitution(trait_ref.trait_id(), trait_ref.args(), engine).await
                } else {
                    Subst::new_empty()
                }
            }
            Self::TraitMember(def) => def.substitution(engine).await,
            Self::ResolvedInstanceMember(def) => def.substitution(engine).await,
            Self::UnresolvedInstanceMember(def) => def.substitution(engine).await,
            Self::EffectOperation(operation) => operation.substitution(engine).await,
            Self::ImplMember(member) => member.substitution(engine).await,
        }
    }

    /// Returns the kind of the resolved symbol.
    #[must_use]
    pub const fn symbol_kind(&self) -> Option<SymbolKind> {
        match self {
            Self::Def(_) => Some(SymbolKind::Def),
            Self::ExternDef(_) => Some(SymbolKind::ExternDef),
            Self::Module(_) => Some(SymbolKind::Module),
            Self::Effect(_) => Some(SymbolKind::Effect),
            Self::Trait(_) => Some(SymbolKind::Trait),
            Self::Marker(_) => Some(SymbolKind::Marker),
            Self::Struct(_) => Some(SymbolKind::Struct),
            Self::Enum(_) => Some(SymbolKind::Enum),
            Self::Variant(_) => Some(SymbolKind::Variant),
            Self::Instance(_) => Some(SymbolKind::Instance),
            Self::PolyVar(_) | Self::SelfInstance(_) => None,
            Self::TraitMember(member) => Some(member.kind()),
            Self::UnresolvedInstanceMember(member) => Some(member.kind()),
            Self::ResolvedInstanceMember(member) => Some(member.kind()),
            Self::EffectOperation(_) => Some(SymbolKind::EffectOperation),
            Self::ImplMember(_) => Some(SymbolKind::ImplDef),
        }
    }

    /// Returns the global ID of the resolved symbol, if it has one.
    #[must_use]
    pub const fn global_id(&self) -> Option<GlobalSymbolID> {
        match self {
            Self::Def(def) => Some(def.symbol_id()),
            Self::ExternDef(def) => Some(def.symbol_id()),
            Self::Module(module) => Some(module.symbol_id()),
            Self::Effect(effect) => Some(effect.symbol_id()),
            Self::Trait(trait_ref) => Some(trait_ref.trait_id()),
            Self::Marker(marker_id) => Some(*marker_id),
            Self::Struct(struct_) => Some(struct_.symbol_id()),
            Self::Enum(enum_) => Some(enum_.symbol_id()),
            Self::Variant(variant) => Some(variant.symbol_id()),
            Self::Instance(instance) => Some(instance.symbol_id()),
            Self::PolyVar(_) | Self::SelfInstance(_) => None,
            Self::TraitMember(def) => Some(def.symbol_id()),
            Self::ResolvedInstanceMember(def) => Some(def.symbol_id()),
            Self::UnresolvedInstanceMember(def) => Some(def.trait_member_id()),
            Self::EffectOperation(operation) => Some(operation.symbol_id()),
            Self::ImplMember(member) => Some(member.symbol_id()),
        }
    }
}

async fn substitution(
    symbol_id: GlobalSymbolID,
    args: &Args,
    engine: &rayc_qbice::TrackedEngine,
) -> Subst {
    if args.is_empty() {
        return Subst::new_empty();
    }

    let poly_vars = engine.get_poly_var_map(symbol_id).await;
    poly_vars
        .iter()
        .zip(args.interned_iter())
        .map(|((poly_var_id, _), argument)| {
            (GlobalPolyVarID::new(symbol_id, poly_var_id), argument.clone())
        })
        .collect()
}
