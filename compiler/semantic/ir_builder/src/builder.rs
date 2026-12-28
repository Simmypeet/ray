use qbice::storage::intern::Interned;
use rayc_hash::FxHashMap;
use rayc_ir::{
    address::Address,
    ir_closure::{CaptureID, CaptureMapID},
    ir_function::{IRFunctionID, IRFunctionMap},
    ir_variable::IRVariableID,
};
use rayc_lexical::tree::RelativeSpan;
use rayc_memory::{
    analyze_function,
    drop_resolution::{DroppedValue, resolve_drop_instance},
    verify_drops,
};
use rayc_qbice::TrackedEngine;
use rayc_semantic_element::struct_body::FieldID;
use rayc_solver::{Solver, solver::CoroutineSavedLocalsVisibility};
use rayc_source_file::SourceElement;
use rayc_symbol::{GlobalSymbolID, span::get_span, syntax::get_def_body_syntax};
use rayc_target::get_ir_verification;
use rayc_type::{
    signature::get_return_type,
    ty::{Ty, TyKind, application::ClosureID},
};
use rayc_typed_ast::{
    TypedAst,
    capture_plan::{CapturePlan, FunctionCapturePlanID},
    name_binding::NameBindingID,
    typed_function::{TypedContext, TypedFunctionID, TypedFunctionMap},
};

use self::function_build_state::FunctionBuildState;
use crate::{
    builder::function_build_state::SourceCaptureMapping, context::LoweringContext,
    diagnostic::Diagnostic, expression::r#loop::LoopTarget, verification::verify,
};

pub mod function_build_state;

/// Builds the IR of one def, a body at a time.
#[derive(Debug)]
pub struct IrBuilder {
    engine: TrackedEngine,

    /// Resolves the dictionaries the IR selects, in the environment of the
    /// definition being lowered.
    solver: Solver,
    functions: IRFunctionMap,
    diagnostics: Vec<Diagnostic>,

    return_ty: Interned<Ty>,
    span: Option<RelativeSpan>,

    lowered: FxHashMap<TypedFunctionID, LoweredBody>,

    /// The capture map shared by the handlers of one `run ... with`.
    handler_captures: FxHashMap<FunctionCapturePlanID, (CaptureMapID, SourceCaptureMapping)>,
}

#[derive(Debug)]
struct LoweredBody {
    function_id: IRFunctionID,
    captures: SourceCaptureMapping,
}

impl IrBuilder {
    pub async fn new(
        engine: TrackedEngine,
        def_id: GlobalSymbolID,
        functions: &TypedFunctionMap,
    ) -> Self {
        let span = match engine.get_span(def_id).await {
            Some(span) => Some(span),
            None => engine.get_def_body_syntax(def_id).await.map(|body| body.span()),
        };

        Self {
            solver: Solver::builder()
                .engine(engine.clone())
                .site(def_id)
                .coroutine_visiblity(CoroutineSavedLocalsVisibility::Hidden)
                .build()
                .await,
            functions: IRFunctionMap::new(def_id, functions.root().span()),
            diagnostics: Vec::new(),
            return_ty: engine.get_return_type(def_id).await,
            engine,
            span,
            lowered: FxHashMap::default(),
            handler_captures: FxHashMap::default(),
        }
    }

    /// Lowers `function_id`, whose nested bodies must already be lowered.
    pub async fn lower_body(
        &mut self,
        functions: &TypedFunctionMap,
        captures: &CapturePlan,
        function_id: TypedFunctionID,
    ) {
        let context = LoweringContext::new(functions, captures).for_function(function_id);
        let state = self.start_body(&context);

        let mut builder = BodyBuilder { ir: self, state };
        builder.lower_current_function(&context).await;
        let lowered = builder.state.into_lowered_body();

        assert!(
            self.lowered.insert(function_id, lowered).is_none(),
            "a function should be lowered only once"
        );
    }

    #[must_use]
    pub fn is_lowered(&self, function_id: TypedFunctionID) -> bool {
        self.lowered.contains_key(&function_id)
    }

    /// Checks the moves of a lowered body and inserts its drops.
    pub async fn analyze_body(&mut self, function_id: TypedFunctionID) {
        let function_id = self.lowered_function(function_id);
        let def_id = self.functions.def_id();
        let (diagnostics, coroutine_markers) =
            analyze_function(&self.engine, def_id, &mut self.functions, function_id)
                .await
                .into_parts();

        self.diagnostics.extend(diagnostics.into_iter().map(Diagnostic::from));
        self.functions.extend_coroutine_markers(coroutine_markers);
    }

    /// Finishes the IR of `typed_ast`, whose every body must be lowered.
    #[must_use]
    pub async fn finish(mut self, typed_ast: &TypedAst) -> (IRFunctionMap, Vec<Diagnostic>) {
        // Later phases would only check placeholder nodes after an error.
        self.functions.set_no_error(typed_ast.no_error() && self.diagnostics.is_empty());
        self.functions.extend_coroutine_markers(typed_ast.coroutine_markers().iter().cloned());

        let def_id = self.functions.def_id();
        if self.engine.get_ir_verification(def_id.target_id).await {
            verify(&self.functions).await;

            // Drops are only complete when memory analysis found no error.
            if self.functions.no_error() {
                verify_drops(&self.engine, def_id, &self.functions).await;
            }
        }

        (self.functions, self.diagnostics)
    }

    fn start_body(&mut self, context: &LoweringContext<'_>) -> FunctionBuildState {
        match context.typed_function_context() {
            TypedContext::Def(_) => FunctionBuildState::new_def(
                context,
                &mut self.functions,
                self.return_ty.clone(),
                self.span,
            ),
            TypedContext::Closure(_) => {
                FunctionBuildState::new_closure(context, &mut self.functions, &self.engine)
            }
            TypedContext::Thunk(_) => {
                FunctionBuildState::new_thunk(context, &mut self.functions, &self.engine)
            }
            TypedContext::OperationHandler(_) => {
                let (capture_map, captures) = self.shared_handler_captures(context);
                FunctionBuildState::new_operation_handler(
                    context,
                    &mut self.functions,
                    capture_map,
                    captures,
                    &self.engine,
                )
            }
        }
    }

    fn shared_handler_captures(
        &mut self,
        context: &LoweringContext<'_>,
    ) -> (CaptureMapID, SourceCaptureMapping) {
        let function_id = context.typed_function_id();

        self.handler_captures
            .entry(context.capture_plan_id(function_id))
            .or_insert_with(|| {
                let mut captures = SourceCaptureMapping::default();
                let capture_map = captures.insert_captures(
                    &mut self.functions,
                    context.captures_of(function_id),
                    &self.engine,
                );
                (capture_map, captures)
            })
            .clone()
    }

    fn lowered_body(&self, function_id: TypedFunctionID) -> &LoweredBody {
        self.lowered
            .get(&function_id)
            .expect("a nested function should be lowered before the one that creates it")
    }

    pub(crate) fn lowered_function(&self, function_id: TypedFunctionID) -> IRFunctionID {
        self.lowered_body(function_id).function_id
    }

    /// Returns the capture of `function_id` that holds `name_binding_id`.
    fn capture_of(
        &self,
        function_id: TypedFunctionID,
        name_binding_id: NameBindingID,
    ) -> CaptureID {
        self.lowered_body(function_id).captures.get(name_binding_id)
    }

    pub(crate) fn capture_map_of(&self, function_id: TypedFunctionID) -> CaptureMapID {
        self.functions.get_capture_map_id(self.lowered_function(function_id))
    }

    pub(crate) fn register_closure(&mut self, closure_id: ClosureID, function_id: IRFunctionID) {
        self.functions.register_closure(closure_id, function_id);
    }
}

/// Lowers a single body into `ir`.
pub(crate) struct BodyBuilder<'a> {
    pub(crate) ir: &'a mut IrBuilder,
    state: FunctionBuildState,
}

impl BodyBuilder<'_> {
    pub(crate) fn push_loop_target(&mut self, target: LoopTarget) {
        self.state.push_loop_target(target);
    }

    pub(crate) fn pop_loop_target(&mut self) { self.state.pop_loop_target(); }

    pub(crate) fn current_loop_target(&self) -> Option<LoopTarget> {
        self.state.current_loop_target()
    }

    pub(crate) const fn engine(&self) -> &TrackedEngine { &self.ir.engine }

    pub fn error_address(&self) -> Address { Address::new_error(&self.ir.engine) }

    pub fn variable_address(&self, id: IRVariableID) -> Address {
        Address::new_variable(id, &self.ir.engine)
    }

    pub fn project_tuple(&self, address: &mut Address, index: usize) {
        address.add_tuple_index(index, &self.ir.engine);
    }

    pub fn project_field(&self, address: &mut Address, field_id: FieldID) {
        address.add_field(field_id, &self.ir.engine);
    }

    pub fn project_deref(&self, address: &mut Address) { address.add_deref(&self.ir.engine); }
}

impl BodyBuilder<'_> {
    pub(crate) async fn handler_capture_drops(
        &mut self,
        context: &LoweringContext<'_>,
        handler: TypedFunctionID,
    ) -> FxHashMap<CaptureID, Interned<Ty>> {
        let mut drops = FxHashMap::default();

        for requirement in context.captures_of(handler) {
            let capture = self.ir.capture_of(handler, requirement.name_binding_id());
            let ty = requirement.storage_ty(&self.ir.engine);
            let dropped = DroppedValue::new_simple(requirement.span());

            let drop_instance = match resolve_drop_instance(
                &mut self.ir.solver,
                ty,
                dropped,
                &mut self.ir.diagnostics,
            )
            .await
            {
                Some(drop_instance) => {
                    self.ir.functions.extend_coroutine_markers(
                        drop_instance.coroutine_markers(requirement.span()),
                    );
                    drop_instance.instance().clone()
                }
                None => Ty::new_error(TyKind::Instance, &self.ir.engine),
            };

            drops.insert(capture, drop_instance);
        }
        drops
    }
}
