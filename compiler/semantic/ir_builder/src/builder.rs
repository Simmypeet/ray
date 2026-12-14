use qbice::storage::intern::Interned;
use rayc_hash::FxHashMap;
use rayc_ir::{
    address::Address, ir_closure::CaptureID, ir_function::IRFunctionMap, ir_variable::IRVariableID,
};
use rayc_memory::drop_resolution::{DroppedValue, resolve_drop_instance};
use rayc_qbice::TrackedEngine;
use rayc_semantic_element::struct_body::FieldID;
use rayc_solver::Solver;
use rayc_type::ty::{Ty, TyKind, application::ClosureID};
use rayc_typed_ast::typed_function::TypedFunctionID;

use self::function_build_state::FunctionBuildState;
use crate::{
    builder::function_build_state::SourceCaptureMapping, context::LoweringContext,
    diagnostic::Diagnostic, statement::LoopTarget,
};

pub mod function_build_state;

pub(crate) struct Builder {
    engine: TrackedEngine,

    /// Resolves the dictionaries the IR selects, in the environment of the
    /// definition being lowered.
    solver: Solver,
    ir_functions: IRFunctionMap,
    building_function: FunctionBuildState,
    suspended_functions: Vec<FunctionBuildState>,
    diagnostics: Vec<Diagnostic>,
}

impl Builder {
    pub(crate) fn push_loop_target(&mut self, target: LoopTarget) {
        self.building_function.push_loop_target(target);
    }

    pub(crate) fn pop_loop_target(&mut self) { self.building_function.pop_loop_target(); }

    pub(crate) fn current_loop_target(&self) -> Option<LoopTarget> {
        self.building_function.current_loop_target()
    }

    pub fn register_closure(
        &mut self,
        closure_id: ClosureID,
        function_id: rayc_ir::ir_function::IRFunctionID,
    ) {
        self.ir_functions.register_closure(closure_id, function_id);
    }

    pub(crate) const fn engine(&self) -> &TrackedEngine { &self.engine }

    pub fn error_address(&self) -> Address { Address::new_error(&self.engine) }

    pub fn variable_address(&self, id: IRVariableID) -> Address {
        Address::new_variable(id, &self.engine)
    }

    pub fn project_tuple(&self, address: &mut Address, index: usize) {
        address.add_tuple_index(index, &self.engine);
    }

    pub fn project_field(&self, address: &mut Address, field_id: FieldID) {
        address.add_field(field_id, &self.engine);
    }

    pub fn project_deref(&self, address: &mut Address) { address.add_deref(&self.engine); }

    pub fn project_raw_deref(&self, address: &mut Address) { address.add_raw_deref(&self.engine); }
}

impl Builder {
    /// Resolves the `Drop` dictionary of each capture shared by the operation
    /// handler `handler`, by the capture in `captures` that holds its source.
    ///
    /// The handlers only borrow their shared captures, so the function running
    /// the `run … with` drops them once the handled body returns. A borrowed
    /// capture is stored as a reference, whose dictionary is a no-op. A capture
    /// without a usable dictionary is reported at the captured binding and
    /// gets an error dictionary.
    pub(crate) async fn handler_capture_drops(
        &mut self,
        context: &LoweringContext<'_>,
        handler: TypedFunctionID,
        capture_mapping: &SourceCaptureMapping,
    ) -> FxHashMap<CaptureID, Interned<Ty>> {
        let mut drops = FxHashMap::default();

        for (_, requirement) in context.capture_plan(handler).captures() {
            let capture = capture_mapping.get(requirement.name_binding_id());
            let ty = requirement.storage_ty(&self.engine);
            let dropped = DroppedValue::new_simple(requirement.span());

            let drop_instance =
                match resolve_drop_instance(&mut self.solver, ty, dropped, &mut self.diagnostics)
                    .await
                {
                    Some(drop_instance) => {
                        self.ir_functions.extend_deferred_markers(
                            drop_instance.deferred_markers(requirement.span()),
                        );
                        drop_instance.instance().clone()
                    }
                    None => Ty::new_error(TyKind::Instance, &self.engine),
                };

            drops.insert(capture, drop_instance);
        }
        drops
    }
}
