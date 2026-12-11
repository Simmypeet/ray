use qbice::storage::intern::Interned;
use rayc_ir::{
    cfg::Point,
    ir_closure::{CaptureMapID, CaptureOperands},
    ir_expr::{
        closure::Closure,
        run_with::{OperationHandler, RunWith},
    },
    ir_function::IRFunctionID,
};
use rayc_semantic_element::parameter::get_parameter_map;
use rayc_type::{
    signature::get_return_type,
    subst::{Subst, Substitutable},
    ty::{Ty, application::ClosureView, effect_row::EffectLabel},
    variance::Variance,
};

use super::ConstraintCollector;

/// The types in the interfaces of the nested functions created at one point,
/// each paired with the type their creator gives it.
struct Interface {
    pairs: Vec<(Interned<Ty>, Interned<Ty>)>,
}

impl Interface {
    const fn new() -> Self { Self { pairs: Vec::new() } }

    fn pair(&mut self, interface_ty: &Interned<Ty>, created_ty: &Interned<Ty>) {
        self.pairs.push((interface_ty.clone(), created_ty.clone()));
    }
}

impl ConstraintCollector<'_> {
    pub(super) async fn collect_closure(
        &mut self,
        point: Point,
        closure: &Closure,
        ty: &Interned<Ty>,
    ) {
        let closure_ty =
            ty.as_closure_view().expect("a `Closure` expression always has a closure type");
        let captured = closure_ty
            .captured_tuple()
            .as_tuple_view()
            .expect("the captures of a closure type should be a tuple");

        // Each capture operand is stored in the closure value, whose captured
        // tuple follows the order of the capture map.
        let capture_map =
            self.ir.get_capture_map(self.ir.get_capture_map_id(closure.function_id()));

        for ((capture, _), capture_ty) in capture_map.ordered_captures().zip(captured.args()) {
            let operand = closure.captures().get_operand_of(capture);
            let operand_ty = self.function.get_expression(operand).ty();
            self.relate(point, operand_ty, capture_ty, Variance::Covariant).await;
        }

        // The closure type is the interface of the body, instantiated.
        let interface = self.closure_interface(closure.function_id(), &closure_ty);
        let instantiation = self.instantiate(point, interface).await;

        self.collect_nested_row_wf(point, closure.function_id(), &instantiation).await;
        self.collect_nested_requirements(point, closure.function_id(), &instantiation).await;
    }

    fn closure_interface(
        &self,
        function_id: IRFunctionID,
        closure_ty: &ClosureView<'_>,
    ) -> Interface {
        let engine = self.solver.engine();
        let context = self.ir.get_function(function_id).context().assert_as_closure_context();
        let captures = self
            .ir
            .captures_for_function(function_id)
            .expect("a closure body should have a capture layout");
        let capture_slots = closure_ty
            .captured_tuple()
            .as_tuple_view()
            .expect("the captures of a closure type should be a tuple");

        // Pair each type of the interface of the body with the argument of
        // the closure type that was built from it.
        let capture_types =
            captures.ordered_captures().map(|(_, capture)| capture.storage_ty(engine));
        let parameter_types = context.parameters().map(|(_, parameter)| parameter.ty().clone());
        let signature = [
            (context.return_ty().clone(), closure_ty.return_type()),
            (context.effect().clone(), closure_ty.effect_row()),
        ];
        let pairs = capture_types
            .zip(capture_slots.args())
            .chain(parameter_types.zip(closure_ty.params()))
            .chain(signature);

        let mut interface = Interface::new();
        for (interface_ty, created_ty) in pairs {
            interface.pair(&interface_ty, created_ty);
        }

        interface
    }

    pub(super) async fn collect_run_with(
        &mut self,
        point: Point,
        run_with: &RunWith,
        ty: &Interned<Ty>,
    ) {
        self.collect_where_clause(point, run_with.effect_id(), run_with.substitution()).await;
        self.collect_instance_arguments(point, run_with.effect_id(), run_with.substitution()).await;
        self.collect_introduced_effect(point, run_with.residual_effect()).await;

        if let Some(capture_map) = run_with.handler_capture_map() {
            for (capture, _) in self.ir.get_capture_map(capture_map).ordered_captures() {
                let operand = run_with.handler_captures().get_operand_of(capture);
                let operand_ty = self.function.get_expression(operand).ty();
                let drop_instance = &run_with.handler_capture_drops()[&capture];
                self.collect_drop(point, operand_ty, drop_instance).await;
            }
        }

        if self.use_effect_row_2().await {
            self.collect_run_with_flows(point, run_with).await;
        }

        let interface = self.run_with_interface(run_with, ty).await;
        let instantiation = self.instantiate(point, interface).await;

        let created = std::iter::once(run_with.body().function_id())
            .chain(run_with.handlers().iter().map(OperationHandler::function_id));

        for function_id in created {
            self.collect_nested_row_wf(point, function_id, &instantiation).await;
            self.collect_nested_requirements(point, function_id, &instantiation).await;
        }
    }

    async fn run_with_interface(&self, run_with: &RunWith, ty: &Interned<Ty>) -> Interface {
        let engine = self.solver.engine();
        let mut interface = Interface::new();

        // The body returns the value of the `run ... with`, and runs in the
        // handled effect on top of the residual effect.
        let body = run_with.body();
        let body_context =
            self.ir.get_function(body.function_id()).context().assert_as_thunk_context();

        self.pair_captures(
            &mut interface,
            self.ir.get_capture_map_id(body.function_id()),
            body.captures(),
        );
        interface.pair(body_context.return_ty(), ty);

        if self.use_effect_row_2().await {
            interface.pair(body_context.effect(), run_with.body_effect());
        } else {
            interface.pair(body_context.effect(), &run_with.body_effect_row(engine).await);
        }

        // Each handler has the signature of its operation, instantiated by the
        // `run ... with`, and runs in the residual effect.
        for handler in run_with.handlers() {
            let context = self
                .ir
                .get_function(handler.function_id())
                .context()
                .assert_as_operation_handler_context();

            let declared = engine.get_parameter_map(handler.operation_id()).await;
            for ((_, parameter), (_, declared)) in context.parameters().zip(declared.iter()) {
                let declared_ty =
                    declared.ty().apply_subst_or_clone(run_with.substitution(), engine).await;
                interface.pair(parameter.ty(), &declared_ty);
            }

            let return_ty = engine
                .get_return_type(handler.operation_id())
                .await
                .apply_subst_or_clone(run_with.substitution(), engine)
                .await;
            interface.pair(context.return_ty(), &return_ty);

            if self.use_effect_row_2().await {
                interface.pair(context.effect(), handler.effect());
            } else {
                interface.pair(context.effect(), run_with.residual_effect());
            }
        }

        // The handlers share one capture layout, and so its external
        // regions. An effect without operations has no handlers to share it.
        if let Some(handler) = run_with.handlers().first() {
            let handlers_shared_capture_map_id = self.ir.get_capture_map_id(handler.function_id());
            self.pair_captures(
                &mut interface,
                handlers_shared_capture_map_id,
                run_with.handler_captures(),
            );
        }

        interface
    }

    async fn collect_run_with_flows(&mut self, point: Point, run_with: &RunWith) {
        let engine = self.solver.engine().clone();
        let handled =
            EffectLabel::instantiated(run_with.effect_id(), run_with.substitution(), &engine).await;
        let residual = run_with.residual_effect();

        self.collect_effect_flow(point, run_with.body_effect(), &[handled], residual).await;
        for handler in run_with.handlers() {
            self.collect_effect_flow(point, handler.effect(), &[], residual).await;
        }
    }

    fn pair_captures(
        &self,
        interface: &mut Interface,
        capture_map_id: CaptureMapID,
        operands: &CaptureOperands,
    ) {
        let engine = self.solver.engine();
        let captures = self.ir.get_capture_map(capture_map_id);

        for (capture_id, capture) in captures.ordered_captures() {
            let operand_ty = self.function.get_expression(operands.get_operand_of(capture_id)).ty();
            interface.pair(&capture.storage_ty(engine), operand_ty);
        }
    }

    async fn instantiate(&mut self, point: Point, interface: Interface) -> Subst {
        // The two types of a pair only differ in lifetimes, so this only fails
        // on an error that was reported already.
        let (instantiation, outlives) = self
            .solver
            .interface_match(interface.pairs)
            .await
            .expect("shape should match")
            .into_parts();

        for constraint in outlives.iter() {
            self.constraints.add(point, constraint);
        }

        instantiation
    }

    async fn collect_nested_requirements(
        &mut self,
        point: Point,
        function_id: IRFunctionID,
        instantiation: &Subst,
    ) {
        let nested = self.nested;

        for requirement in nested.of(function_id) {
            let predicate = requirement.instantiate(instantiation, self.solver.engine()).await;

            assert!(
                [predicate.lesser(), predicate.greater()]
                    .iter()
                    .flat_map(|x| x.recursive_iter())
                    .all(|x| !x.is_external_lifetime()),
                "external lifetimes leakage!"
            );

            // Blame the source in the nested function, not the expression
            // creating it.
            self.collect_outlives_blaming(point, &predicate, Some(requirement.span())).await;
        }
    }
}
