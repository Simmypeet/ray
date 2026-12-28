use qbice::{Decode, Encode, StableHash, storage::intern::Interned};
use rayc_hash::FxHashMap;
use rayc_qbice::TrackedEngine;
use rayc_symbol::{GlobalSymbolID, SymbolID};
use rayc_type::{
    subst::{MutSubstitutable, Subst, Substitutable},
    ty::Ty,
};

use crate::{
    is_solved::IsSolved,
    typed_expr::{SubExpr, SubExprs},
    typed_function::TypedFunctionID,
};

#[derive(Debug, Clone, PartialEq, Eq, StableHash, Encode, Decode)]
pub struct RunWith {
    effect: GlobalSymbolID,
    effect_substitution: Subst,
    body: TypedFunctionID,

    /// Each of the symbol IDs in this map is the operation handler under the
    /// `effect`
    operation_handlers: FxHashMap<SymbolID, TypedFunctionID>,
    residual_effect: Interned<Ty>,
}

impl RunWith {
    #[must_use]
    pub const fn new(
        effect: GlobalSymbolID,
        effect_substitution: Subst,
        body: TypedFunctionID,
        operation_handlers: FxHashMap<SymbolID, TypedFunctionID>,
        residual_effect: Interned<Ty>,
    ) -> Self {
        Self { effect, effect_substitution, body, operation_handlers, residual_effect }
    }

    #[must_use]
    pub const fn effect(&self) -> GlobalSymbolID { self.effect }

    #[must_use]
    pub const fn effect_substitution(&self) -> &Subst { &self.effect_substitution }

    #[must_use]
    pub const fn body(&self) -> TypedFunctionID { self.body }

    pub fn operation_handlers(&self) -> impl ExactSizeIterator<Item = TypedFunctionID> + '_ {
        self.operation_handlers.values().copied()
    }

    /// What the body performs besides the handled effect; the handlers run in
    /// it too.
    #[must_use]
    pub const fn residual_effect(&self) -> &Interned<Ty> { &self.residual_effect }

    pub fn operation_handler_entries(
        &self,
    ) -> impl ExactSizeIterator<Item = (SymbolID, TypedFunctionID)> + '_ {
        self.operation_handlers.iter().map(|(operation, function)| (*operation, *function))
    }
}

impl SubExprs for RunWith {
    fn sub_exprs(&self) -> impl Iterator<Item = SubExpr> { std::iter::empty() }
}

impl MutSubstitutable for RunWith {
    async fn apply_mut_subst(&mut self, subst: &Subst, engine: &TrackedEngine) {
        self.effect_substitution.apply_mut_subst(subst, engine).await;
        self.residual_effect.apply_in_place(subst, engine).await;
    }
}

impl IsSolved for RunWith {
    fn is_solved(&self) -> bool {
        self.effect_substitution.is_solved() && self.residual_effect.is_solved()
    }
}
