use qbice::{Decode, Encode, StableHash, storage::intern::Interned};
use rayc_qbice::TrackedEngine;
use rayc_symbol::GlobalSymbolID;
use rayc_type::{
    subst::{MutSubstitutable, Subst, Substitutable},
    ty::Ty,
};

use crate::{
    is_solved::IsSolved,
    typed_expr::{SubExpr, SubExprs, TypedExprID},
};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
pub enum CallTarget {
    Direct {
        function_id: GlobalSymbolID,
        subst: Subst,
    },

    /// Calls a method on an inferred trait instance (e.g., `Trait.foo()`) or
    /// an unresolved trait instance (e.g., `i.foo()` where
    /// `i` is an instance parameter), which is differ from a direct call to an
    /// instance associated method (e.g., `someInstanceSym.foo()` where
    /// `someInstanceSym` is a concrete instance symbol).
    UnresolvedInstanceAssociated {
        /// The unresolved instance term
        instance: Interned<Ty>,

        /// The **abstract** [`rayc_symbol::symbol_kind::SymbolKind::TraitDef`]
        /// symbol of the trait that defines the method being called.
        ///
        /// Since the trait def is abstract (has no definition), during
        /// monomorphization, once the concrete instance dictionary is resolved,
        trait_def_id: GlobalSymbolID,

        /// The substitution containing all the type parameters of the
        /// [`trait_def_id`], and nothing else: the parameters of its
        /// enclosing trait and the trait's self dictionary are told by
        /// `instance`.
        trait_def_subst: Subst,
    },

    EffectOperation {
        effect_id: GlobalSymbolID,
        operation_id: GlobalSymbolID,
        subst: Subst,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
pub struct Call {
    target: CallTarget,
    arguments: Vec<TypedExprID>,
    effect: Interned<Ty>,
}

impl Call {
    #[must_use]
    pub const fn new_direct(
        function_id: GlobalSymbolID,
        arguments: Vec<TypedExprID>,
        subst: Subst,
        effect: Interned<Ty>,
    ) -> Self {
        Self { target: CallTarget::Direct { function_id, subst }, arguments, effect }
    }

    #[must_use]
    pub const fn new_unresolved_instance_associated(
        instance: Interned<Ty>,
        trait_def_id: GlobalSymbolID,
        trait_def_subst: Subst,
        arguments: Vec<TypedExprID>,
        effect: Interned<Ty>,
    ) -> Self {
        Self {
            target: CallTarget::UnresolvedInstanceAssociated {
                instance,
                trait_def_id,
                trait_def_subst,
            },
            arguments,
            effect,
        }
    }

    #[must_use]
    pub const fn new_effect_operation(
        effect_id: GlobalSymbolID,
        operation_id: GlobalSymbolID,
        arguments: Vec<TypedExprID>,
        subst: Subst,
        effect: Interned<Ty>,
    ) -> Self {
        Self {
            target: CallTarget::EffectOperation { effect_id, operation_id, subst },
            arguments,
            effect,
        }
    }

    #[must_use]
    pub const fn target(&self) -> &CallTarget { &self.target }

    #[must_use]
    pub fn arguments(&self) -> &[TypedExprID] { &self.arguments }

    /// The effect row this call performs: the callee's, instantiated.
    #[must_use]
    pub const fn effect(&self) -> &Interned<Ty> { &self.effect }

    /// The substitution instantiating the type parameters of the called
    /// symbol, including those of its enclosing effect for an operation.
    ///
    /// A call through an unresolved instance instantiates the parameters of
    /// its trait def alone; the dictionary it dispatches through tells those
    /// of the enclosing trait.
    #[must_use]
    pub const fn instantiation(&self) -> &Subst {
        match &self.target {
            CallTarget::Direct { subst, .. } | CallTarget::EffectOperation { subst, .. } => subst,
            CallTarget::UnresolvedInstanceAssociated { trait_def_subst, .. } => trait_def_subst,
        }
    }
}

impl MutSubstitutable for Call {
    async fn apply_mut_subst(&mut self, subst: &Subst, engine: &TrackedEngine) {
        self.effect.apply_in_place(subst, engine).await;

        match &mut self.target {
            CallTarget::Direct { subst: call_subst, .. }
            | CallTarget::EffectOperation { subst: call_subst, .. } => {
                call_subst.apply_mut_subst(subst, engine).await;
            }
            CallTarget::UnresolvedInstanceAssociated { instance, trait_def_subst, .. } => {
                instance.apply_in_place(subst, engine).await;
                trait_def_subst.apply_mut_subst(subst, engine).await;
            }
        }
    }
}

impl IsSolved for Call {
    fn is_solved(&self) -> bool {
        self.effect.is_solved()
            && match &self.target {
                CallTarget::Direct { subst, .. } | CallTarget::EffectOperation { subst, .. } => {
                    subst.is_solved()
                }
                CallTarget::UnresolvedInstanceAssociated { instance, trait_def_subst, .. } => {
                    instance.is_solved() && trait_def_subst.is_solved()
                }
            }
    }
}

impl SubExprs for Call {
    fn sub_exprs(&self) -> impl Iterator<Item = SubExpr> {
        self.arguments.iter().copied().map(SubExpr::unconditional)
    }
}
