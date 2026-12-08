use std::any::Any;

use rayc_solver::inference_generator::{CountingInferenceGenerator, InferenceGenerator};
use rayc_type::ty::{InferenceConstraint, TyKind, inference::Inference};

#[derive(Debug, Default)]
pub(super) struct RecordingInferenceGenerator {
    counter: CountingInferenceGenerator,
    numerics: Vec<Inference>,
    effect_rows: Vec<Inference>,
}

impl RecordingInferenceGenerator {
    pub(super) fn take_numerics(&mut self) -> Vec<Inference> { std::mem::take(&mut self.numerics) }

    pub(super) fn take_effect_rows(&mut self) -> Vec<Inference> {
        std::mem::take(&mut self.effect_rows)
    }
}

impl InferenceGenerator for RecordingInferenceGenerator {
    fn generate(&mut self, kind: TyKind, constraint: InferenceConstraint) -> Inference {
        debug_assert_ne!(kind, TyKind::Lifetime, "type inference erases lifetimes");

        let inference = self.counter.generate(kind, constraint);
        if kind == TyKind::Star && constraint == InferenceConstraint::Numeric {
            self.numerics.push(inference);
        }
        if kind.is_effect_row() {
            self.effect_rows.push(inference);
        }
        inference
    }

    fn as_any(&self) -> &dyn Any { self }

    fn as_any_mut(&mut self) -> &mut dyn Any { self }
}
