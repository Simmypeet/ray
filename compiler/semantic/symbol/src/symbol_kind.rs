//!  Contains the definition of the [`Kind`] enum.

use std::{fmt::Debug, hash::Hash, sync::Arc};

use qbice::{Decode, Encode, Identifiable, Query, StableHash};
use rayc_target::{Global, TargetID};

use crate::SymbolID;

/// An enumeration used to identify the kind of a symbol in the Ray. This
/// value should be set to every symbol that is defined in the compilation
/// target.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Encode,
    Decode,
    StableHash,
    Identifiable,
)]
#[allow(missing_docs)]
pub enum SymbolKind {
    Def,
    Effect,
    EffectOperation,
    Enum,
    ExternDef,
    Impl,
    ImplDef,
    Instance,
    InstanceDef,
    InstanceType,
    Marker,
    MarkerImplementation,
    Module,
    Struct,
    Trait,
    TraitDef,
    TraitType,
    Variant,
}

/// The key type used with [`TrackedEngine`] to access the kind of a symbol.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Encode, Decode, Query, StableHash,
)]
#[value(SymbolKind)]
#[extend(name = get_symbol_kind, by_val)]
pub struct Key {
    /// The global ID of the symbol to get the kind for.
    pub symbol_id: Global<SymbolID>,
}

impl SymbolKind {
    /// Checks if a symbol of this kind can be imported into a module.
    ///
    /// A symbol that is only meaningful through its parent, such as a variant
    /// that takes the type arguments of its enum, can't be imported: a path
    /// names it through the parent instead.
    #[must_use]
    pub const fn is_importable(&self) -> bool {
        match self {
            Self::Def
            | Self::Effect
            | Self::Enum
            | Self::ExternDef
            | Self::Marker
            | Self::Module
            | Self::Struct
            | Self::Trait => true,

            Self::EffectOperation
            | Self::Impl
            | Self::ImplDef
            | Self::Instance
            | Self::InstanceDef
            | Self::InstanceType
            | Self::MarkerImplementation
            | Self::TraitDef
            | Self::TraitType
            | Self::Variant => false,
        }
    }

    /// Checks if this kind of symbol has a [`Member`] component.
    #[must_use]
    pub const fn has_member(&self) -> bool {
        matches!(
            self,
            Self::Effect | Self::Enum | Self::Impl | Self::Instance | Self::Module | Self::Trait
        )
    }

    #[must_use]
    pub const fn has_unsafeness(&self) -> bool { matches!(self, Self::Def | Self::ImplDef) }

    /// Checks if this kind of symbol is an ADT: a struct or an enum.
    #[must_use]
    pub const fn is_adt(&self) -> bool { matches!(self, Self::Enum | Self::Struct) }

    /// Checks if this kind of symbol has a definition body.
    #[must_use]
    pub const fn has_def_body(&self) -> bool {
        matches!(self, Self::Def | Self::ImplDef | Self::InstanceDef)
    }

    /// Checks if this kind of symbol owns a polymorphic-variable map.
    #[must_use]
    pub const fn has_poly_var_map(&self) -> bool {
        matches!(
            self,
            Self::Def
                | Self::Effect
                | Self::Enum
                | Self::Impl
                | Self::ImplDef
                | Self::Instance
                | Self::InstanceDef
                | Self::InstanceType
                | Self::MarkerImplementation
                | Self::Struct
                | Self::Trait
                | Self::TraitDef
                | Self::TraitType
        )
    }

    /// Checks if this kind of symbol has the variances of its polymorphic
    /// variables computed, which only structs, enums and effects do.
    #[must_use]
    pub const fn has_variance_map(&self) -> bool {
        match self {
            Self::Effect | Self::Enum | Self::Struct => true,
            Self::Def
            | Self::EffectOperation
            | Self::ExternDef
            | Self::Impl
            | Self::ImplDef
            | Self::Instance
            | Self::InstanceDef
            | Self::InstanceType
            | Self::Marker
            | Self::MarkerImplementation
            | Self::Module
            | Self::Trait
            | Self::TraitDef
            | Self::TraitType
            | Self::Variant => false,
        }
    }

    /// Checks if this kind of symbol may leave out its type-parameter list, in
    /// which case its parameter types introduce its type parameters and its
    /// type arguments are always inferred.
    #[must_use]
    pub const fn has_optional_type_parameter_list(&self) -> bool {
        matches!(self, Self::Def | Self::ImplDef | Self::InstanceDef | Self::TraitDef)
    }

    /// Checks if this kind of symbol has a parameter list
    #[must_use]
    pub const fn has_parameter_list(&self) -> bool {
        matches!(
            self,
            Self::Def
                | Self::EffectOperation
                | Self::ExternDef
                | Self::ImplDef
                | Self::InstanceDef
                | Self::TraitDef
        )
    }

    /// Checks if this kind of symbol has a parameter list
    #[must_use]
    pub const fn has_return_type(&self) -> bool {
        matches!(
            self,
            Self::Def
                | Self::EffectOperation
                | Self::ExternDef
                | Self::ImplDef
                | Self::InstanceDef
                | Self::TraitDef
        )
    }

    /// Checks if this kind of symbol has a parameter list
    #[must_use]
    pub const fn has_effect_row_annotation(&self) -> bool {
        matches!(self, Self::Def | Self::ImplDef | Self::InstanceDef | Self::TraitDef)
    }

    /// Checks if this kind of symbol supports a where clause.
    #[must_use]
    pub const fn has_where_clause(&self) -> bool {
        match self {
            Self::Def
            | Self::Effect
            | Self::Enum
            | Self::Impl
            | Self::ImplDef
            | Self::Instance
            | Self::InstanceDef
            | Self::InstanceType
            | Self::MarkerImplementation
            | Self::Struct
            | Self::Trait
            | Self::TraitDef
            | Self::TraitType => true,
            Self::EffectOperation
            | Self::ExternDef
            | Self::Marker
            | Self::Module
            | Self::Variant => false,
        }
    }

    /// Returns the human-readable string representation of this symbol kind.
    #[must_use]
    pub const fn str(&self) -> &'static str {
        match self {
            Self::Def => "def",
            Self::Effect => "effect",
            Self::EffectOperation => "effect operation",
            Self::Enum => "enum",
            Self::ExternDef => "extern def",
            Self::Impl => "impl",
            Self::ImplDef => "impl def",
            Self::Instance => "instance",
            Self::InstanceDef => "instance def",
            Self::InstanceType => "instance type",
            Self::Marker => "marker",
            Self::MarkerImplementation => "marker implementation",
            Self::Module => "module",
            Self::Struct => "struct",
            Self::Trait => "trait",
            Self::TraitDef => "trait def",
            Self::TraitType => "trait type",
            Self::Variant => "variant",
        }
    }
}

/// A query that returns all the symbol IDs in a given target.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode, Query,
)]
#[value(Arc<[SymbolID]>)]
#[extend(name = get_all_symbol_ids, by_val)]
pub struct AllSymbolIDs {
    pub target: TargetID,
}

/// Retrieves all the def symbol IDs in a given target.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode, Query,
)]
#[value(Arc<[SymbolID]>)]
#[extend(name = get_all_def_with_body_ids, by_val)]
pub struct AllDefWithBodyIDs {
    pub target: TargetID,
}

/// Retrieves all instance symbol IDs in a given target.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode, Query,
)]
#[value(Arc<[SymbolID]>)]
#[extend(name = get_all_instance_ids, by_val)]
pub struct AllInstanceIDs {
    pub target: TargetID,
}

/// Retrieves all marker implementation symbol IDs, of either polarity, in a
/// given target.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode, Query,
)]
#[value(Arc<[SymbolID]>)]
#[extend(name = get_all_marker_implementation_ids, by_val)]
pub struct AllMarkerImplementationIDs {
    pub target: TargetID,
}

/// Retrieves all inherent implementation symbol IDs in a given target.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode, Query,
)]
#[value(Arc<[SymbolID]>)]
#[extend(name = get_all_impl_ids, by_val)]
pub struct AllImplIDs {
    pub target: TargetID,
}

/// Retrieves all ADT (struct and enum) symbol IDs in a given target.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode, Query,
)]
#[value(Arc<[SymbolID]>)]
#[extend(name = get_all_adt_ids, by_val)]
pub struct AllAdtIDs {
    pub target: TargetID,
}

/// Retrieves all effect symbol IDs in a given target.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode, Query,
)]
#[value(Arc<[SymbolID]>)]
#[extend(name = get_all_effect_ids, by_val)]
pub struct AllEffectIDs {
    pub target: TargetID,
}

/// Retrieves all callable definition and effect-operation IDs in a target.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode, Query,
)]
#[value(Arc<[SymbolID]>)]
#[extend(name = get_all_callable_def_ids, by_val)]
pub struct AllCallableDefIDs {
    pub target: TargetID,
}
