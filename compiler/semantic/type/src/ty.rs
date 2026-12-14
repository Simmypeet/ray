use qbice::{Decode, Encode, Identifiable, StableHash};

use crate::{
    poly_var::GlobalPolyVarID,
    ty::{
        application::Application, effect_row::EffectRow, inference::Inference, lifetime::Lifetime,
    },
    variance::Variance,
};

pub mod application;
pub mod args;
mod constructor;
mod display;
pub mod effect_row;
pub mod inference;
mod inspect;
pub mod lifetime;
pub mod self_instance;
mod subst;
mod view;

pub use display::TyDisplay;
use self_instance::SelfInstance;
pub use view::Dereferenceable;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
pub enum Primitive {
    Integer(Integer),
    Float32,
    Bool,
    CStr,
}

impl Primitive {
    /// Returns the keyword that names this primitive type in source code.
    #[must_use]
    pub const fn keyword(&self) -> &'static str {
        match self {
            Self::Integer(integer) => integer.keyword(),
            Self::Float32 => "float32",
            Self::Bool => "bool",
            Self::CStr => "cstr",
        }
    }
}

/// A primitive integer type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
pub enum Integer {
    Int8,
    Int16,
    Int32,
    Int64,
    Isize,
    Uint8,
    Uint16,
    Uint32,
    Uint64,
    Usize,
    CInt,
}

impl Integer {
    /// Returns the keyword that names this integer type in source code.
    #[must_use]
    pub const fn keyword(&self) -> &'static str {
        match self {
            Self::Int8 => "int8",
            Self::Int16 => "int16",
            Self::Int32 => "int32",
            Self::Int64 => "int64",
            Self::Isize => "isize",
            Self::Uint8 => "uint8",
            Self::Uint16 => "uint16",
            Self::Uint32 => "uint32",
            Self::Uint64 => "uint64",
            Self::Usize => "usize",
            Self::CInt => "c_int",
        }
    }

    /// Returns the largest value of this integer type, matching how its
    /// constants are represented after monomorphization.
    #[must_use]
    pub const fn max_value(&self) -> u128 {
        match self {
            Self::Int8 => i8::MAX as u128,
            Self::Int16 => i16::MAX as u128,
            Self::Int32 | Self::CInt => i32::MAX as u128,
            Self::Int64 | Self::Isize => i64::MAX as u128,
            Self::Uint8 => u8::MAX as u128,
            Self::Uint16 => u16::MAX as u128,
            Self::Uint32 => u32::MAX as u128,
            Self::Uint64 | Self::Usize => u64::MAX as u128,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
pub enum Mutability {
    Immutable,
    Mutable,
}

impl Mutability {
    #[must_use]
    pub const fn from_is_mutable_bool(is_mutable: bool) -> Self {
        if is_mutable { Self::Mutable } else { Self::Immutable }
    }

    #[must_use]
    pub const fn constness(&self) -> bool {
        match self {
            Self::Immutable => true,
            Self::Mutable => false,
        }
    }

    /// Returns how this mutability is named in diagnostics.
    #[must_use]
    pub const fn name(&self) -> &'static str {
        match self {
            Self::Immutable => "immutable",
            Self::Mutable => "mutable",
        }
    }

    /// Returns the variance of the pointee of a reference with this mutability.
    #[must_use]
    pub const fn pointee_variance(&self) -> Variance {
        match self {
            Self::Immutable => Variance::Covariant,
            Self::Mutable => Variance::Invariant,
        }
    }

    #[must_use]
    pub const fn lower_bound(self, other: Self) -> Self {
        #[allow(clippy::match_same_arms)]
        match (self, other) {
            (Self::Immutable, Self::Immutable) => Self::Immutable,
            (Self::Immutable, Self::Mutable) => Self::Immutable,
            (Self::Mutable, Self::Immutable) => Self::Immutable,

            (Self::Mutable, Self::Mutable) => Self::Mutable,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
pub enum TyKind {
    Star,
    EffectRow,
    Instance,
    Lifetime,
}

impl TyKind {
    #[must_use]
    pub const fn is_effect_row(self) -> bool {
        match self {
            Self::EffectRow => true,
            Self::Star | Self::Instance | Self::Lifetime => false,
        }
    }

    #[must_use]
    pub const fn kind_name_with_article(&self) -> &'static str {
        match self {
            Self::Star => "a value type",
            Self::EffectRow => "an effect row",
            Self::Instance => "an instance",
            Self::Lifetime => "a lifetime",
        }
    }

    #[must_use]
    pub const fn kind_name_without_article(&self) -> &'static str {
        match self {
            Self::Star => "value type",
            Self::EffectRow => "effect row",
            Self::Instance => "instance",
            Self::Lifetime => "lifetime",
        }
    }

    #[must_use]
    pub const fn poly_var_kind_name(&self) -> &'static str {
        match self {
            Self::Star => "type parameter",
            Self::EffectRow => "effect parameter",
            Self::Instance => "instance parameter",
            Self::Lifetime => "lifetime parameter",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
pub enum InferenceConstraint {
    Any,
    Numeric,
    EqualityComparable,
}

impl InferenceConstraint {
    #[must_use]
    #[allow(clippy::match_same_arms)]
    pub const fn meet(&self, other: &Self) -> Option<Self> {
        match (self, other) {
            (Self::Any, Self::Any) => Some(Self::Any),
            (Self::Any, Self::Numeric) | (Self::Numeric, Self::Any) => Some(Self::Numeric),
            (Self::Any, Self::EqualityComparable) | (Self::EqualityComparable, Self::Any) => {
                Some(Self::EqualityComparable)
            }
            (Self::Numeric, Self::Numeric) => Some(Self::Numeric),
            (Self::Numeric, Self::EqualityComparable)
            | (Self::EqualityComparable, Self::Numeric) => Some(Self::Numeric),
            (Self::EqualityComparable, Self::EqualityComparable) => Some(Self::EqualityComparable),
        }
    }
}

#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode, Identifiable,
)]
pub enum Ty {
    Application(Application),
    Inference(Inference),
    PolyVar(GlobalPolyVarID),
    /// The enclosing trait’s rigid self dictionary; see [`SelfInstance`].
    SelfInstance(SelfInstance),
    EffectRow(EffectRow),
    /// A lifetime that is not a lifetime parameter; see [`Lifetime`].
    Lifetime(Lifetime),
}

#[cfg(test)]
mod test;
