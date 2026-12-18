use qbice::{Decode, Encode, StableHash, storage::intern::Interned};
use rayc_hash::FxHashMap;
use rayc_lexical::tree::RelativeSpan;
use rayc_qbice::TrackedEngine;
use rayc_symbol::GlobalSymbolID;
use rayc_type::{
    subst::Subst,
    ty::{Ty, effect_row::EffectLabel},
};

use crate::{
    cfg::BlockID,
    ir_expr::IRExprID,
    visit::{
        TypeSite, TypeVisitor, TypeVisitorMut, TypeVisitorMutAsync, VisitType, VisitTypeMut,
        VisitTypeMutAsync,
    },
};

/// An effect of a coroutine that a [`Handle`] has clauses for, instantiated
/// with the arguments of the handled label. The [`Handle`] keys it by the
/// effect.
#[derive(Debug, Clone, PartialEq, Eq, StableHash, Encode, Decode)]
pub struct HandledEffect {
    substitution: Subst,
}

impl HandledEffect {
    #[must_use]
    pub const fn new(substitution: Subst) -> Self { Self { substitution } }

    /// Returns the substitution that instantiates the parameters of the
    /// effect, and with them the signatures of its operations.
    #[must_use]
    pub const fn substitution(&self) -> &Subst { &self.substitution }

    /// Returns the label that is handled: `effect_id`, the effect this is
    /// handled for, instantiated with the substitution.
    pub async fn label(
        &self,
        effect_id: GlobalSymbolID,
        engine: &TrackedEngine,
    ) -> Interned<EffectLabel> {
        EffectLabel::instantiated(effect_id, &self.substitution, engine).await
    }
}

#[derive(Debug, Clone, PartialEq, Eq, StableHash, Encode, Decode)]
pub struct Handle {
    continuation: IRExprID,
    value: IRExprID,

    /// The `Coroutine` dictionary of the coroutine behind the continuation.
    coroutine_instance: Interned<Ty>,
    handled_effects: FxHashMap<GlobalSymbolID, HandledEffect>,
    forwarded_effect: Interned<Ty>,
    span: RelativeSpan,

    return_block: BlockID,
    clauses: FxHashMap<GlobalSymbolID, BlockID>,
    abandon: Option<BlockID>,
}

impl Handle {
    #[must_use]
    #[allow(clippy::too_many_arguments)]
    pub const fn new(
        continuation: IRExprID,
        value: IRExprID,
        coroutine_instance: Interned<Ty>,
        handled_effects: FxHashMap<GlobalSymbolID, HandledEffect>,
        forwarded_effect: Interned<Ty>,
        span: RelativeSpan,
        return_block: BlockID,
        clauses: FxHashMap<GlobalSymbolID, BlockID>,
        abandon: Option<BlockID>,
    ) -> Self {
        Self {
            continuation,
            value,
            coroutine_instance,
            handled_effects,
            forwarded_effect,
            span,
            return_block,
            clauses,
            abandon,
        }
    }

    #[must_use]
    pub const fn span(&self) -> RelativeSpan { self.span }

    #[must_use]
    pub const fn return_block(&self) -> BlockID { self.return_block }

    #[must_use]
    pub const fn abandon(&self) -> Option<BlockID> { self.abandon }

    /// Iterates over the block of each handled operation.
    #[must_use]
    pub fn clauses(&self) -> impl ExactSizeIterator<Item = (GlobalSymbolID, BlockID)> {
        self.clauses.iter().map(|(operation_id, block)| (*operation_id, *block))
    }

    #[must_use]
    pub(in crate::cfg::terminator) const fn abandon_block_mut(&mut self) -> &mut BlockID {
        self.abandon.as_mut().expect("should exist")
    }

    pub(in crate::cfg::terminator) fn clause_block_mut(
        &mut self,
        operation_id: GlobalSymbolID,
    ) -> &mut BlockID {
        self.clauses.get_mut(&operation_id).expect("Clause edge should have a clause")
    }

    /// Returns the block taken when the function is dropped while the
    /// coroutine forwards an operation, if it may forward one.
    #[must_use]
    pub const fn abandon_block(&self) -> Option<BlockID> { self.abandon }

    /// Returns the continuation that is resumed. It is consumed.
    #[must_use]
    pub const fn continuation(&self) -> IRExprID { self.continuation }

    /// Returns the value the coroutine is resumed with.
    #[must_use]
    pub const fn value(&self) -> IRExprID { self.value }

    /// Returns the `Coroutine` dictionary that tells what the coroutine
    /// returns and performs.
    #[must_use]
    pub const fn coroutine_instance(&self) -> &Interned<Ty> { &self.coroutine_instance }

    /// Iterates over the effects the terminator has clauses for, in no
    /// particular order.
    #[must_use]
    pub fn handled_effects(
        &self,
    ) -> impl ExactSizeIterator<Item = (GlobalSymbolID, &HandledEffect)> {
        self.handled_effects.iter().map(|(effect_id, handled)| (*effect_id, handled))
    }

    /// Returns the handled effect `effect_id`.
    ///
    /// # Panics
    ///
    /// Panics if `effect_id` is not handled.
    #[must_use]
    pub fn handled_effect(&self, effect_id: GlobalSymbolID) -> &HandledEffect {
        self.handled_effects.get(&effect_id).expect("the effect should be handled")
    }

    /// Returns the effect row that is forwarded: what the coroutine performs
    /// and no clause handles.
    #[must_use]
    pub const fn forwarded_effect(&self) -> &Interned<Ty> { &self.forwarded_effect }
}

impl VisitType for Handle {
    fn visit_types<V: TypeVisitor>(&self, site: TypeSite, visitor: &mut V) {
        visitor.visit_type(&self.coroutine_instance, site);
        visitor.visit_type(&self.forwarded_effect, site);
        for effect in self.handled_effects.values() {
            for ty in effect.substitution.codomain() {
                visitor.visit_type(ty, site);
            }
        }
    }
}

impl VisitTypeMut for Handle {
    fn visit_types_mut<V: TypeVisitorMut>(&mut self, site: TypeSite, visitor: &mut V) {
        visitor.visit_type_mut(&mut self.coroutine_instance, site);
        visitor.visit_type_mut(&mut self.forwarded_effect, site);
        for effect in self.handled_effects.values_mut() {
            for ty in effect.substitution.codomain_mut() {
                visitor.visit_type_mut(ty, site);
            }
        }
    }
}

impl VisitTypeMutAsync for Handle {
    async fn visit_types_mut_async<V: TypeVisitorMutAsync>(
        &mut self,
        site: TypeSite,
        visitor: &mut V,
    ) {
        visitor.visit_type_mut_async(&mut self.coroutine_instance, site).await;
        visitor.visit_type_mut_async(&mut self.forwarded_effect, site).await;
        for effect in self.handled_effects.values_mut() {
            for ty in effect.substitution.codomain_mut() {
                visitor.visit_type_mut_async(ty, site).await;
            }
        }
    }
}
