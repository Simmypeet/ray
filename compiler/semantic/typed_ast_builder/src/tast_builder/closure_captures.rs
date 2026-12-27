use qbice::storage::intern::Interned;
use rayc_hash::FxHashMap;
use rayc_lexical::tree::RelativeSpan;
use rayc_type::ty::Ty;
use rayc_typed_ast::{capture_plan2, typed_function::TypedFunctionID};

use crate::tast_builder::TAstBuilder;

#[derive(Debug, Default)]
pub struct ClosureCaptures {
    closure_captures: FxHashMap<TypedFunctionID, (Interned<Ty>, RelativeSpan)>,
}

impl ClosureCaptures {
    pub(crate) fn take_all_closure_captures(
        &mut self,
    ) -> FxHashMap<TypedFunctionID, (Interned<Ty>, RelativeSpan)> {
        std::mem::take(&mut self.closure_captures)
    }
}

impl TAstBuilder {
    pub(super) async fn assign_closure_capture_tuple(
        &mut self,
        function_id: TypedFunctionID,
        capture_plan: &capture_plan2::FunctionCapturePlan,
    ) -> bool {
        let Some((infer_var, span)) = self.closure_captures.closure_captures.remove(&function_id)
        else {
            return false;
        };

        let tuple = self.capture_tuple(capture_plan);
        self.push_capture_constraint(&infer_var, &tuple, span).await;

        true
    }

    pub(crate) fn defer_closure_captures(
        &mut self,
        function_id: TypedFunctionID,
        span: RelativeSpan,
    ) -> Interned<Ty> {
        let inference = self.new_type_inference();
        assert!(
            self.closure_captures
                .closure_captures
                .insert(function_id, (inference.clone(), span))
                .is_none()
        );
        inference
    }
}
