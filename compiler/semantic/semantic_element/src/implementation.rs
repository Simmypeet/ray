//! Queries for inherent implementations, `impl[a] Vector[a]:`.

use qbice::{Decode, Encode, Identifiable, Query, StableHash, storage::intern::Interned};
use rayc_qbice::TrackedEngine;
use rayc_symbol::{
    GlobalSymbolID,
    symbol_kind::{SymbolKind, get_symbol_kind},
    syntax::get_parameter_list_syntax,
};
use rayc_target::TargetID;
use rayc_type::ty::{Mutability, Ty, application::View};

use crate::parameter::get_parameter_map;

#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    StableHash,
    Encode,
    Decode,
    Identifiable,
)]
pub enum ImplHead {
    Adt(GlobalSymbolID),
    MutablePtr,
    ImmutablePtr,
}

impl ImplHead {
    #[must_use]
    pub fn from_ty(ty: &Interned<Ty>) -> Option<Self> {
        match &**ty {
            Ty::Application(application) => match application.view() {
                View::Instance(_)
                | View::InstanceAssociated(_)
                | View::Closure(_)
                | View::DefInstance(_)
                | View::NoOpDropInstance(_)
                | View::TupleDropInstance(_)
                | View::ClosureDropInstance(_)
                | View::GeneratedAdtDropInstance(_)
                | View::DefCoroutine(_)
                | View::TraitDefCoroutine(_)
                | View::ClosureCoroutine(_)
                | View::CoroutineInstance(_)
                | View::ContinuationDefInstance(_)
                | View::CoroutineDropInstance(_)
                | View::Never
                | View::Error
                | View::Reference(_)
                | View::Tuple(_)
                | View::Primitive(_) => None,

                View::Pointer(pointer_view) => match pointer_view.mutability() {
                    Mutability::Immutable => Some(Self::ImmutablePtr),
                    Mutability::Mutable => Some(Self::MutablePtr),
                },
                View::Struct(adt) => Some(Self::Adt(adt.symbol_id())),
                View::Enum(adt) => Some(Self::Adt(adt.symbol_id())),
            },
            Ty::Inference(_)
            | Ty::PolyVar(_)
            | Ty::SelfInstance(_)
            | Ty::EffectRow(_)
            | Ty::Lifetime(_) => None,
        }
    }

    #[must_use]
    pub const fn allowed_to_be_defined_in(&self) -> TargetID {
        match self {
            Self::Adt(symbol_id) => symbol_id.target_id,
            Self::MutablePtr | Self::ImmutablePtr => TargetID::CORE,
        }
    }
}

/// The resolved self type of an inherent implementation.
#[derive(Debug, Clone, PartialEq, Eq, StableHash, Encode, Decode, Identifiable)]
pub struct Implementation {
    self_ty: Interned<Ty>,
    head: Option<ImplHead>,
}

impl Implementation {
    #[must_use]
    pub const fn new(self_ty: Interned<Ty>, head: Option<ImplHead>) -> Self {
        Self { self_ty, head }
    }

    #[must_use]
    pub const fn head(&self) -> Option<ImplHead> { self.head }

    /// Returns the type the implementation is for, in terms of its own
    /// polymorphic variables.
    #[must_use]
    pub const fn self_ty(&self) -> &Interned<Ty> { &self.self_ty }
}

/// Retrieves the resolved properties of an inherent implementation.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode, Query,
)]
#[value(Interned<Implementation>)]
#[extend(by_val, name = get_implementation)]
pub struct Key {
    pub symbol_id: GlobalSymbolID,
}

/// Retrieves the valid inherent implementations of an ADT.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode, Query,
)]
#[value(Interned<[GlobalSymbolID]>)]
#[extend(by_val, name = get_inherent_impls)]
pub struct InherentImplsKey {
    pub head: ImplHead,
}

/// Checks whether the first parameter of `symbol_id` binds `self`.
pub async fn takes_self(engine: &TrackedEngine, symbol_id: GlobalSymbolID) -> bool {
    engine
        .get_parameter_list_syntax(symbol_id)
        .await
        .is_some_and(|parameters| parameters.takes_self())
}

/// Checks whether the inherent member `symbol_id` is a method: a definition
/// whose first parameter is `self`.
pub async fn is_inherent_method(engine: &TrackedEngine, symbol_id: GlobalSymbolID) -> bool {
    engine.get_symbol_kind(symbol_id).await == SymbolKind::ImplDef
        && takes_self(engine, symbol_id).await
}

/// Checks whether `symbol_id` is an extension method whose receiver has the
/// type constructor of `ty`, or is one of its own type variables.
pub async fn extends(engine: &TrackedEngine, symbol_id: GlobalSymbolID, ty: &Ty) -> bool {
    if engine.get_symbol_kind(symbol_id).await != SymbolKind::Def
        || !takes_self(engine, symbol_id).await
    {
        return false;
    }

    let parameters = engine.get_parameter_map(symbol_id).await;
    let Some((_, receiver)) = parameters.iter().next() else { return false };
    let receiver = receiver.ty();
    let base = receiver.as_reference_view().map_or(receiver, |reference| reference.pointee());

    base.has_same_type_constructor(ty)
        || base.as_poly_var().is_some_and(|id| id.parent_id() == symbol_id)
}
