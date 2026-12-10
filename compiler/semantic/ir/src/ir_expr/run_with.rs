use qbice::{Decode, Encode, StableHash, storage::intern::Interned};
use rayc_hash::FxHashMap;
use rayc_qbice::TrackedEngine;
use rayc_symbol::GlobalSymbolID;
use rayc_type::{
    subst::Subst,
    ty::{Ty, effect_row::EffectLabel},
};

use crate::{
    ir_closure::{CaptureID, CaptureMapID, CaptureOperands},
    ir_function::IRFunctionID,
    visit::{
        TypeSite, TypeVisitor, TypeVisitorMut, TypeVisitorMutAsync, VisitType, VisitTypeMut,
        VisitTypeMutAsync,
    },
};

/// A nested function paired with the capture operands used to create its
/// closure.
#[derive(Debug, Clone, PartialEq, Eq, StableHash, Encode, Decode)]
pub struct HandledFunction {
    function_id: IRFunctionID,
    /// The operand stored in each capture of the function's capture map.
    captures: CaptureOperands,
}

impl HandledFunction {
    #[must_use]
    pub const fn new(function_id: IRFunctionID, captures: CaptureOperands) -> Self {
        Self { function_id, captures }
    }

    #[must_use]
    pub const fn function_id(&self) -> IRFunctionID { self.function_id }

    /// The operand stored in each capture of the function's capture map.
    #[must_use]
    pub const fn captures(&self) -> &CaptureOperands { &self.captures }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode)]
pub struct OperationHandler {
    operation_id: GlobalSymbolID,
    function_id: IRFunctionID,
    effect: Interned<Ty>,
}

impl OperationHandler {
    #[must_use]
    pub const fn new(
        operation_id: GlobalSymbolID,
        function_id: IRFunctionID,
        effect: Interned<Ty>,
    ) -> Self {
        Self { operation_id, function_id, effect }
    }

    #[must_use]
    pub const fn effect(&self) -> &Interned<Ty> { &self.effect }

    #[must_use]
    pub const fn operation_id(&self) -> GlobalSymbolID { self.operation_id }

    #[must_use]
    pub const fn function_id(&self) -> IRFunctionID { self.function_id }
}

/// Runs a thunk under a complete set of handlers for one instantiated effect.
#[derive(Debug, Clone, PartialEq, Eq, StableHash, Encode, Decode)]
pub struct RunWith {
    effect_id: GlobalSymbolID,
    substitution: Subst,
    body: HandledFunction,
    /// The operand stored in each capture of the handlers' shared capture map.
    handler_captures: CaptureOperands,

    /// The `Drop` dictionary of each handler capture.
    ///
    /// The handlers only borrow their shared captures, so the enclosing
    /// function drops them once the handled body returns.
    handler_capture_drops: FxHashMap<CaptureID, Interned<Ty>>,
    handler_capture_map: Option<CaptureMapID>,
    handlers: Vec<OperationHandler>,
    residual_effect: Interned<Ty>,
    body_effect: Interned<Ty>,
}

impl RunWith {
    /// # Panics
    ///
    /// Panics if there is not exactly one `Drop` dictionary per handler
    /// capture.
    #[must_use]
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        effect_id: GlobalSymbolID,
        substitution: Subst,
        body: HandledFunction,
        handler_captures: CaptureOperands,
        handler_capture_drops: FxHashMap<CaptureID, Interned<Ty>>,
        handler_capture_map: Option<CaptureMapID>,
        handlers: Vec<OperationHandler>,
        residual_effect: Interned<Ty>,
        body_effect: Interned<Ty>,
    ) -> Self {
        assert!(
            handler_capture_drops.len() == handler_captures.len()
                && handler_captures
                    .captures()
                    .all(|capture| handler_capture_drops.contains_key(&capture)),
            "every handler capture needs exactly one Drop dictionary"
        );
        Self {
            effect_id,
            substitution,
            body,
            handler_captures,
            handler_capture_drops,
            handler_capture_map,
            handlers,
            residual_effect,
            body_effect,
        }
    }

    #[must_use]
    pub const fn effect_id(&self) -> GlobalSymbolID { self.effect_id }

    #[must_use]
    pub const fn substitution(&self) -> &Subst { &self.substitution }

    #[must_use]
    pub const fn body(&self) -> &HandledFunction { &self.body }

    /// The operand stored in each capture of the handlers' shared capture map.
    #[must_use]
    pub const fn handler_captures(&self) -> &CaptureOperands { &self.handler_captures }

    /// Returns the `Drop` dictionary of each handler capture.
    #[must_use]
    pub const fn handler_capture_drops(&self) -> &FxHashMap<CaptureID, Interned<Ty>> {
        &self.handler_capture_drops
    }

    #[must_use]
    pub const fn handler_capture_map(&self) -> Option<CaptureMapID> { self.handler_capture_map }

    #[must_use]
    pub fn handlers(&self) -> &[OperationHandler] { &self.handlers }

    /// The operand stored in each capture of the handled body.
    #[must_use]
    pub const fn captures(&self) -> &CaptureOperands { self.body.captures() }

    /// Returns the effect row that is left of the effect of the handled body
    /// once the handled effect is taken out of it: what the body performs
    /// that the function creating it performs too. It is also the effect of
    /// each operation handler.
    #[must_use]
    pub const fn residual_effect(&self) -> &Interned<Ty> { &self.residual_effect }

    /// The effect row the handled body runs in, which flows past the handled
    /// label into the [residual effect](Self::residual_effect).
    #[must_use]
    pub const fn body_effect(&self) -> &Interned<Ty> { &self.body_effect }

    /// Returns the effect row of the handled body, as the `run ... with` gives
    /// it: the label of the handled effect, instantiated with the
    /// substitution of the `run ... with`, in front of the [residual
    /// effect](Self::residual_effect).
    ///
    /// The handled label comes first, so it is the label of its effect that a
    /// `perform` of the body reaches: labels of one effect are scoped.
    pub async fn body_effect_row(&self, engine: &TrackedEngine) -> Interned<Ty> {
        let label = EffectLabel::instantiated(self.effect_id, &self.substitution, engine).await;

        Ty::new_row([label], Some(self.residual_effect.clone()), engine).await
    }
}

impl VisitType for RunWith {
    fn visit_types<V: TypeVisitor>(&self, site: TypeSite, visitor: &mut V) {
        for ty in self.substitution.codomain() {
            visitor.visit_type(ty, site);
        }
        for drop_instance in self.handler_capture_drops.values() {
            visitor.visit_type(drop_instance, site);
        }
        visitor.visit_type(&self.residual_effect, site);
        visitor.visit_type(&self.body_effect, site);
        for handler in &self.handlers {
            visitor.visit_type(&handler.effect, site);
        }
    }
}

impl VisitTypeMut for RunWith {
    fn visit_types_mut<V: TypeVisitorMut>(&mut self, site: TypeSite, visitor: &mut V) {
        for ty in self.substitution.codomain_mut() {
            visitor.visit_type_mut(ty, site);
        }
        for drop_instance in self.handler_capture_drops.values_mut() {
            visitor.visit_type_mut(drop_instance, site);
        }
        visitor.visit_type_mut(&mut self.residual_effect, site);
        visitor.visit_type_mut(&mut self.body_effect, site);
        for handler in &mut self.handlers {
            visitor.visit_type_mut(&mut handler.effect, site);
        }
    }
}

impl VisitTypeMutAsync for RunWith {
    async fn visit_types_mut_async<V: TypeVisitorMutAsync>(
        &mut self,
        site: TypeSite,
        visitor: &mut V,
    ) {
        for ty in self.substitution.codomain_mut() {
            visitor.visit_type_mut_async(ty, site).await;
        }
        for drop_instance in self.handler_capture_drops.values_mut() {
            visitor.visit_type_mut_async(drop_instance, site).await;
        }
        visitor.visit_type_mut_async(&mut self.residual_effect, site).await;
        visitor.visit_type_mut_async(&mut self.body_effect, site).await;
        for handler in &mut self.handlers {
            visitor.visit_type_mut_async(&mut handler.effect, site).await;
        }
    }
}
