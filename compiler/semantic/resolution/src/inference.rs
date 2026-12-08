//! Inference generation with the source location of the inferred argument.

use qbice::storage::intern::Interned;
use rayc_lexical::tree::RelativeSpan;
use rayc_type::{
    trait_ref::TraitRef,
    ty::{InferenceConstraint, Ty, TyKind, inference::Inference},
};

/// Generates inference variables while resolving source syntax.
pub trait GenInferWithSpan: Send + Sync {
    /// Generates the type an omitted argument at the supplied source span is
    /// inferred as.
    fn gen_infer(
        &mut self,
        kind: TyKind,
        constraint: InferenceConstraint,
        span: RelativeSpan,
    ) -> Interned<Ty>;

    /// Generates a dictionary inference for an omitted given argument.
    fn gen_instance_infer(
        &mut self,
        expected_trait_ref: &TraitRef,
        span: RelativeSpan,
    ) -> Inference;

    /// Requires `ty`, which an inherent member is used through, to be the
    /// member's implementation type `impl_self_ty`.
    fn require_impl_self_type(
        &mut self,
        ty: Interned<Ty>,
        impl_self_ty: Interned<Ty>,
        span: RelativeSpan,
    );

    /// Generates an unconstrained effect-row inference at the supplied span.
    fn gen_effect_row_infer(&mut self, span: RelativeSpan) -> Interned<Ty> {
        self.gen_infer(TyKind::EffectRow, InferenceConstraint::Any, span)
    }
}
