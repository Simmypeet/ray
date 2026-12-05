//! Symbols a path names directly, with the arguments it supplies.

use qbice::storage::intern::Interned;
use rayc_symbol::GlobalSymbolID;
use rayc_type::{
    subst::Subst,
    ty::{Ty, args::Args},
};

use super::substitution;

/// A resolved nominal struct and its type arguments.
#[derive(Debug, Clone)]
pub struct Struct {
    symbol_id: GlobalSymbolID,
    args: Args,
}

impl Struct {
    pub(super) const fn new(symbol_id: GlobalSymbolID, args: Args) -> Self {
        Self { symbol_id, args }
    }

    #[must_use]
    pub const fn symbol_id(&self) -> GlobalSymbolID { self.symbol_id }

    #[must_use]
    pub const fn args(&self) -> &Args { &self.args }

    pub async fn substitution(&self, engine: &rayc_qbice::TrackedEngine) -> Subst {
        substitution(self.symbol_id, &self.args, engine).await
    }

    #[must_use]
    pub fn into_struct_type(self, engine: &rayc_qbice::TrackedEngine) -> Interned<Ty> {
        Ty::new_struct(self.symbol_id, self.args, engine)
    }
}

/// A resolved nominal enum and its type arguments.
#[derive(Debug, Clone)]
pub struct Enum {
    symbol_id: GlobalSymbolID,
    args: Args,
}

impl Enum {
    pub(super) const fn new(symbol_id: GlobalSymbolID, args: Args) -> Self {
        Self { symbol_id, args }
    }

    #[must_use]
    pub const fn symbol_id(&self) -> GlobalSymbolID { self.symbol_id }

    #[must_use]
    pub const fn args(&self) -> &Args { &self.args }

    pub async fn substitution(&self, engine: &rayc_qbice::TrackedEngine) -> Subst {
        substitution(self.symbol_id, &self.args, engine).await
    }
}

/// A variant selected through its enum, which carries the type arguments.
#[derive(Debug, Clone)]
pub struct Variant {
    parent: Enum,
    symbol_id: GlobalSymbolID,
}

impl Variant {
    pub(super) const fn new(parent: Enum, symbol_id: GlobalSymbolID) -> Self {
        Self { parent, symbol_id }
    }

    #[must_use]
    pub const fn parent(&self) -> &Enum { &self.parent }

    #[must_use]
    pub const fn symbol_id(&self) -> GlobalSymbolID { self.symbol_id }

    pub async fn substitution(&self, engine: &rayc_qbice::TrackedEngine) -> Subst {
        self.parent.substitution(engine).await
    }
}

/// A resolved source definition.
#[derive(Debug, Clone)]
pub struct Def {
    symbol_id: GlobalSymbolID,
    args: Args,
}

impl Def {
    pub(super) const fn new(symbol_id: GlobalSymbolID, args: Args) -> Self {
        Self { symbol_id, args }
    }

    /// Returns the definition's symbol ID.
    #[must_use]
    pub const fn symbol_id(&self) -> GlobalSymbolID { self.symbol_id }

    /// Returns the definition's inferred type arguments.
    #[must_use]
    pub const fn args(&self) -> &Args { &self.args }

    /// Builds the definition's polymorphic substitution.
    pub async fn substitution(&self, engine: &rayc_qbice::TrackedEngine) -> Subst {
        substitution(self.symbol_id, &self.args, engine).await
    }
}

/// A resolved external definition.
#[derive(Debug, Clone, Copy)]
pub struct ExternDef {
    symbol_id: GlobalSymbolID,
}

impl ExternDef {
    pub(super) const fn new(symbol_id: GlobalSymbolID) -> Self { Self { symbol_id } }

    /// Returns the external definition's symbol ID.
    #[must_use]
    pub const fn symbol_id(&self) -> GlobalSymbolID { self.symbol_id }
}

/// A resolved module.
#[derive(Debug, Clone, Copy)]
pub struct Module {
    symbol_id: GlobalSymbolID,
}

impl Module {
    pub(super) const fn new(symbol_id: GlobalSymbolID) -> Self { Self { symbol_id } }

    /// Returns the module's symbol ID.
    #[must_use]
    pub const fn symbol_id(&self) -> GlobalSymbolID { self.symbol_id }
}

/// A resolved effect and its type arguments.
#[derive(Debug, Clone)]
pub struct Effect {
    symbol_id: GlobalSymbolID,
    args: Args,
}

impl Effect {
    pub(super) const fn new(symbol_id: GlobalSymbolID, args: Args) -> Self {
        Self { symbol_id, args }
    }

    /// Returns the effect's symbol ID.
    #[must_use]
    pub const fn symbol_id(&self) -> GlobalSymbolID { self.symbol_id }

    /// Returns the effect's resolved type arguments.
    #[must_use]
    pub const fn args(&self) -> &Args { &self.args }

    /// Builds the effect's polymorphic substitution.
    pub async fn substitution(&self, engine: &rayc_qbice::TrackedEngine) -> Subst {
        substitution(self.symbol_id, &self.args, engine).await
    }
}

/// A resolved effect operation and its resolved parent effect.
#[derive(Debug, Clone)]
pub struct EffectOperation {
    effect: Effect,
    symbol_id: GlobalSymbolID,
}

impl EffectOperation {
    pub(super) const fn new(effect: Effect, symbol_id: GlobalSymbolID) -> Self {
        Self { effect, symbol_id }
    }

    /// Returns the resolved parent effect.
    #[must_use]
    pub const fn effect(&self) -> &Effect { &self.effect }

    /// Returns the operation's symbol ID.
    #[must_use]
    pub const fn symbol_id(&self) -> GlobalSymbolID { self.symbol_id }

    /// Builds the substitution inherited from the parent effect.
    pub async fn substitution(&self, engine: &rayc_qbice::TrackedEngine) -> Subst {
        self.effect.substitution(engine).await
    }
}
