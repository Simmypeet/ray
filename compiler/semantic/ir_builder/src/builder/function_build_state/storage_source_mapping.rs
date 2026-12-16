use qbice::storage::intern::Interned;
use rayc_hash::FxHashMap;
use rayc_ir::{
    address::Address,
    ir_closure::{
        Capture, CaptureID, CaptureMapID, CaptureMode as IrCaptureMode, IRClosureParameter,
        IRClosureParameterID,
    },
    ir_function::{IRFunctionID, IRFunctionMap},
    ir_operation_handler::IROperationHandlerParameterID,
    ir_variable::IRVariableID,
};
use rayc_lexical::tree::RelativeSpan;
use rayc_qbice::TrackedEngine;
use rayc_type::{
    capture::CaptureMode,
    ty::{Ty, lifetime::Lifetime},
};
use rayc_typed_ast::{
    capture_plan::FunctionCapturePlan,
    name_binding::{NameBindingID, Source},
    typed_closure::{TypedClosureContext, TypedClosureParameterID},
    typed_expr::TypedExprID,
    typed_operation_handler::{TypedOperationHandlerContext, TypedOperationHandlerParameterID},
    typed_variable::TypedVariableID,
};

use crate::{builder::Builder, context::LoweringContext};

#[derive(Default, Clone)]
pub(crate) struct SourceCaptureMapping {
    captures: FxHashMap<NameBindingID, CaptureID>,
}

impl SourceCaptureMapping {
    pub(crate) fn get(&self, name_binding_id: NameBindingID) -> CaptureID {
        self.captures[&name_binding_id]
    }

    pub(super) fn insert_from_capture_plan(
        &mut self,
        ir_functions: &mut IRFunctionMap,
        capture_plan: &FunctionCapturePlan,
        engine: &TrackedEngine,
    ) -> CaptureMapID {
        let capture_map_id = ir_functions.new_capture_map();

        for (_, requirement) in capture_plan.captures() {
            let ir_id = ir_functions.insert_capture(
                capture_map_id,
                Capture::new(
                    requirement.binding_ty().clone(),
                    lower_capture_mode(requirement.mode(), engine),
                    requirement.span(),
                ),
            );
            assert!(self.captures.insert(requirement.name_binding_id(), ir_id).is_none());
        }

        capture_map_id
    }
}

#[derive(Default)]
pub(super) struct StorageSourceMapping {
    variables: FxHashMap<TypedVariableID, IRVariableID>,
    closure_parameters: FxHashMap<TypedClosureParameterID, IRClosureParameterID>,
    operation_handler_parameters:
        FxHashMap<TypedOperationHandlerParameterID, IROperationHandlerParameterID>,
    captures: SourceCaptureMapping,

    // maps the Typed level expression to the Local in the IR level. This is
    // primarily used in match.
    match_scrutinee_mapping: FxHashMap<TypedExprID, Address>,
}

/// Lowers an analyzed capture mode; reference lifetimes start erased.
fn lower_capture_mode(mode: CaptureMode, engine: &TrackedEngine) -> IrCaptureMode {
    match mode {
        CaptureMode::Value(kind) => IrCaptureMode::Value(kind),
        CaptureMode::Reference(mutability) => IrCaptureMode::Reference {
            mutability,
            lifetime: Ty::new_lifetime(Lifetime::Erased, engine),
        },
    }
}

impl Builder {
    pub(crate) fn register_match_scrutinee(&mut self, typed_id: TypedExprID, local: Address) {
        assert!(
            self.building_function
                .storage_source_mapping
                .match_scrutinee_mapping
                .insert(typed_id, local)
                .is_none()
        );
    }

    pub(super) fn foreign_name_binding_id_to_capture_id(
        &self,
        name_binding_id: NameBindingID,
    ) -> CaptureID {
        self.building_function.storage_source_mapping.captures.captures[&name_binding_id]
    }

    pub(super) fn local_source_to_local(&self, source: Source) -> Address {
        let mapping = &self.building_function.storage_source_mapping;
        match source {
            Source::Variable(id) => Address::new_variable(mapping.variables[&id], &self.engine),
            Source::Parameter(id) => Address::new_parameter(id, &self.engine),
            Source::ClosureParameter(typed_function_local_id) => Address::new_closure_parameter(
                mapping.closure_parameters[&typed_function_local_id],
                &self.engine,
            ),
            Source::OperationHandlerParameter(typed_function_local_id) => {
                Address::new_operation_handler_parameter(
                    mapping.operation_handler_parameters[&typed_function_local_id],
                    &self.engine,
                )
            }

            // unreachable while `match` arms are not lowered
            Source::MatchScrutinee(id) => mapping.match_scrutinee_mapping[&id].clone(),
        }
    }
}
impl StorageSourceMapping {
    pub(super) fn new_with_captures(captures: SourceCaptureMapping) -> Self {
        Self {
            variables: FxHashMap::default(),
            closure_parameters: FxHashMap::default(),
            operation_handler_parameters: FxHashMap::default(),
            match_scrutinee_mapping: FxHashMap::default(),
            captures,
        }
    }

    pub(super) fn insert_from_capture_plan(
        &mut self,
        ir_functions: &mut IRFunctionMap,
        capture_plan: &FunctionCapturePlan,
        engine: &TrackedEngine,
    ) -> CaptureMapID {
        self.captures.insert_from_capture_plan(ir_functions, capture_plan, engine)
    }

    pub(super) fn insert_closure_parameter(
        &mut self,
        ir_functions: &mut IRFunctionMap,
        ir_function_id: IRFunctionID,
        closure_context: &TypedClosureContext,
    ) {
        for (typed_id, parameter) in closure_context.parameters() {
            let ir_id = ir_functions.insert_closure_parameter(
                ir_function_id,
                IRClosureParameter::new(parameter.ty().clone(), parameter.span()),
            );

            assert!(self.closure_parameters.insert(typed_id, ir_id).is_none());
        }
    }

    pub(super) fn insert_operation_handler_parameter(
        &mut self,
        ir_functions: &mut IRFunctionMap,
        ir_function_id: IRFunctionID,
        handler_context: &TypedOperationHandlerContext,
    ) {
        for (typed_id, parameter) in handler_context.parameters() {
            let ir_id = ir_functions.insert_operation_handler_parameter(
                ir_function_id,
                rayc_ir::ir_operation_handler::IROperationHandlerParameter::new(
                    parameter.ty().clone(),
                    parameter.span(),
                ),
            );

            assert!(self.operation_handler_parameters.insert(typed_id, ir_id).is_none());
        }
    }

    pub(super) fn into_capture_mapping(self) -> SourceCaptureMapping { self.captures }
}

impl Builder {
    pub(super) fn create_variable_in_scope(
        &mut self,
        ty: Interned<Ty>,
        span: RelativeSpan,
    ) -> IRVariableID {
        let function_id = self.building_function.ir_function_id;
        let scope_id = self.building_function.scopes.current_lexical();
        self.ir_functions.create_variable_in_scope(function_id, scope_id, ty, span, None)
    }

    pub(crate) fn register_source_variable(
        &mut self,
        context: &LoweringContext<'_>,
        typed_id: TypedVariableID,
    ) -> IRVariableID {
        let variable = context.variable(typed_id);
        let function_id = self.building_function.ir_function_id;
        let scope_id = self.building_function.scopes.current_lexical();
        let ir_id = self.ir_functions.create_variable_in_scope(
            function_id,
            scope_id,
            variable.ty().clone(),
            variable.span(),
            variable.explicit_type_annotation().cloned(),
        );

        assert!(
            self.building_function
                .storage_source_mapping
                .variables
                .insert(typed_id, ir_id)
                .is_none()
        );

        ir_id
    }
}
