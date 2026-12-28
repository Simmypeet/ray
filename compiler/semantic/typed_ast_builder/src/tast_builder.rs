use qbice::storage::intern::Interned;
use rayc_lexical::tree::RelativeSpan;
use rayc_qbice::TrackedEngine;
use rayc_semantic_element::parameter::{ParameterMap, get_parameter_map};
use rayc_source_file::SourceElement;
use rayc_symbol::{
    GlobalSymbolID,
    span::get_span,
    syntax::{get_def_body_syntax, get_parameter_list_syntax},
};
use rayc_syntax::def::ParameterList;
use rayc_type::{
    signature::{get_effect_row, get_return_type},
    subst::MutSubstitutable,
    ty::{Ty, TyKind, application::ClosureID, effect_row::EffectLabel},
};
use rayc_typed_ast::{
    TypedAst,
    body_dependency_graph::BodyDependencyGraph,
    capture_plan2::{self, CapturePlanBuilder},
    member_access::{MemberAccess, MethodName},
    name_binding::{NameBindingGroupID, NameBindingID},
    statement::Statement,
    typed_closure::{TypedClosureParameter, TypedClosureParameterID},
    typed_expr::{self, TypedExpr, TypedExprID, TypedExprKind},
    typed_function::{TypedContext, TypedFunctionID, TypedFunctionLocalID, TypedFunctionMap},
    typed_operation_handler::{TypedOperationHandlerParameter, TypedOperationHandlerParameterID},
    typed_variable::{TypedVariable, TypedVariableID},
};

use crate::{
    diagnostic::Diagnostic,
    tast_builder::{
        closure_captures::ClosureCaptures, constraint_solver::ConstraintSolver,
        lvalue_requirements::LvalueRequirements, name_env::NameEnv,
        numeric_literal_ranges::NumericLiteralRanges,
    },
};

pub mod closure_captures;
pub mod coercion;
pub mod constraint_solver;
pub mod lvalue_requirements;
pub mod name_env;
pub mod numeric_literal_ranges;
pub mod resolution;
mod type_annotation;

/// What a statement block is the body of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatementBlockKind {
    /// The body of a loop, which `break` and `continue` apply to.
    LoopBody,

    /// Any other block, such as an arm of an `if` or a clause of a `handle`.
    Plain,
}

/// Whether the value of an expression is used, decided by where it is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Position {
    Value,

    /// The value is dropped, so the arms of a branching expression need not
    /// agree on a type.
    Discard,
}

impl Position {
    /// The position of the body of a function declared to return
    /// `return_type`, whose tail is dropped when it returns unit.
    #[must_use]
    pub fn of_body_returning(return_type: &Ty) -> Self {
        if return_type.is_unit_type() { Self::Discard } else { Self::Value }
    }
}

#[derive(Debug)]
pub struct TAstBuilder {
    function_map: TypedFunctionMap,
    building_function: TypedFunctionID,
    suspended_functions: Vec<TypedFunctionID>,

    block_scopes: Vec<StatementBlockKind>,
    loop_depth: usize,
    suspended_loop_depths: Vec<usize>,

    /// How many `unsafe` expressions enclose the expression being bound.
    /// Nested functions inherit it, as Rust closures do.
    unsafe_depth: usize,

    closure_captures: ClosureCaptures,
    current_def_id: GlobalSymbolID,

    name_env: NameEnv,

    constraint_solver: ConstraintSolver,
    lvalue_requirements: LvalueRequirements,
    numeric_literal_ranges: NumericLiteralRanges,

    diagnostics: Vec<Diagnostic>,

    engine: TrackedEngine,
}

impl TAstBuilder {
    pub(crate) const fn current_def_id(&self) -> GlobalSymbolID { self.current_def_id }

    /// Creates the effect row `labels + tail`.
    pub(crate) async fn new_row(
        &self,
        labels: impl IntoIterator<Item = Interned<EffectLabel>>,
        tail: Option<Interned<Ty>>,
    ) -> Interned<Ty> {
        Ty::new_row(labels, tail, &self.engine).await
    }

    pub async fn new(engine: TrackedEngine, current_def_id: GlobalSymbolID) -> Self {
        let constraint_solver = ConstraintSolver::new(engine.clone(), current_def_id).await;

        // The body performs in the row its signature declares.
        let root_effect = engine.get_effect_row(current_def_id).await;

        // the parameters and the names declared at the top of the body are
        // visible in the body; the name of a def whose body is missing stands
        // in for it
        let body_span = match engine.get_def_body_syntax(current_def_id).await {
            Some(body) => body.span(),
            None => engine.get_span(current_def_id).await.expect("a def is declared with a name"),
        };

        let function_map = TypedFunctionMap::new(root_effect, body_span);
        let building_function = function_map.root_id();
        let name_env =
            NameEnv::new(function_map.parameter_name_binding_group_id_of_root(), body_span);

        Self {
            function_map,
            building_function,
            suspended_functions: Vec::new(),
            block_scopes: Vec::new(),
            loop_depth: 0,
            suspended_loop_depths: Vec::new(),
            unsafe_depth: 0,
            closure_captures: ClosureCaptures::default(),
            name_env,
            current_def_id,
            constraint_solver,
            lvalue_requirements: LvalueRequirements::new(),
            numeric_literal_ranges: NumericLiteralRanges::new(),
            diagnostics: Vec::new(),
            engine,
        }
    }

    #[must_use]
    pub fn create_capture_plan_builder(&self) -> CapturePlanBuilder {
        CapturePlanBuilder::new(&self.function_map)
    }

    #[must_use]
    pub fn create_body_dependency_graph(&self) -> BodyDependencyGraph {
        BodyDependencyGraph::new(&self.function_map)
    }

    /// Returns whether everything that lowering reads for `function_id` is free
    /// of inference variables, other than of lifetimes.
    #[must_use]
    pub fn is_fully_solved(
        &self,
        function_id: TypedFunctionID,
        captures: &CapturePlanBuilder,
    ) -> bool {
        if !self.function_map.is_function_solved(function_id) {
            return false;
        }

        // the root captures nothing, so it has no plan
        if function_id == self.function_map.root_id() {
            return true;
        }
        if captures.plan_id(function_id).is_none() {
            return false;
        }

        captures
            .capture_plan_of_function_id(function_id)
            .captures(&self.function_map)
            .all(|capture| !capture.binding_ty().contains_non_lifetime_inference())
    }

    pub async fn apply_subst_to_body(&mut self) {
        self.constraint_solver.apply_mut_subst(&mut self.function_map).await;
    }
}

impl TAstBuilder {
    #[must_use]
    pub fn type_of_expression(&self, id: TypedExprID) -> Interned<Ty> {
        self.function_map.get_expression(self.building_function, id).ty().clone()
    }

    /// The effect row of the function being built, which its expressions
    /// perform in.
    #[must_use]
    pub fn ambient_effect(&self) -> Interned<Ty> {
        self.function_map.effect_of(self.building_function).clone()
    }

    #[must_use]
    pub fn get_expression(&self, id: TypedExprID) -> &TypedExpr {
        self.function_map.get_expression(self.building_function, id)
    }

    #[must_use]
    pub fn expression_contains_errored(&self, id: TypedExprID) -> bool {
        self.function_map.get_function(self.building_function).contains_errored(id)
    }

    #[must_use]
    pub fn type_of_local_expression(&self, id: TypedFunctionLocalID<TypedExprID>) -> Interned<Ty> {
        self.function_map.get_expression(id.function_id(), id.local_id()).ty().clone()
    }

    #[must_use]
    pub fn type_of_name_binding(&self, name_binding_id: NameBindingID) -> Interned<Ty> {
        self.function_map.get_name_binding(name_binding_id).ty().clone()
    }

    #[must_use]
    pub fn insert_variable(&mut self, variable: TypedVariable) -> TypedVariableID {
        self.function_map.insert_variable(self.building_function, variable)
    }

    #[must_use]
    pub const fn current_typed_function_id(&self) -> TypedFunctionID { self.building_function }

    #[must_use]
    pub fn parameter_name_binding_group(&self) -> NameBindingGroupID {
        self.function_map
            .parameter_name_binding_group_id_of(self.building_function)
            .expect("the current function should have a parameter name-binding group")
    }

    /// Starts building a closure written at `span`, whose body covers
    /// `body_span`.
    #[must_use]
    pub fn start_closure(
        &mut self,
        span: RelativeSpan,
        body_span: RelativeSpan,
    ) -> (TypedFunctionID, Interned<Ty>) {
        let return_type = self.new_type_inference();
        let effect = self.new_effect_inference();
        let function_id =
            self.function_map.insert_closure(return_type.clone(), effect, span, body_span);
        let parameter_name_binding_group_id =
            self.function_map.parameter_name_binding_group_id_of(function_id);

        self.suspended_functions.push(self.building_function);
        self.suspended_loop_depths.push(self.loop_depth);
        self.building_function = function_id;
        self.loop_depth = 0;
        self.name_env.enter_scope(body_span, parameter_name_binding_group_id);

        (function_id, return_type)
    }

    pub(crate) fn register_closure(&mut self, function_id: TypedFunctionID) -> ClosureID {
        self.function_map.register_closure(function_id)
    }

    #[must_use]
    pub fn finish_closure(&mut self) -> Interned<Ty> {
        let effect = self.function_map.effect_of(self.building_function).clone();
        self.name_env.exit_scope();
        self.loop_depth = self.suspended_loop_depths.pop().unwrap();
        self.building_function = self
            .suspended_functions
            .pop()
            .expect("a closure should suspend its enclosing function");
        effect
    }

    /// Starts building the handler of `operation` written at `span`, whose
    /// body covers `body_span`.
    #[must_use]
    pub fn start_operation_handler(
        &mut self,
        operation: GlobalSymbolID,
        return_type: Interned<Ty>,
        span: RelativeSpan,
        body_span: RelativeSpan,
    ) -> TypedFunctionID {
        let effect = self.new_effect_inference();
        let function_id = self.function_map.insert_operation_handler(
            operation,
            return_type,
            effect,
            span,
            body_span,
        );
        let parameter_name_binding_group_id =
            self.function_map.parameter_name_binding_group_id_of(function_id);

        self.suspended_functions.push(self.building_function);
        self.suspended_loop_depths.push(self.loop_depth);
        self.building_function = function_id;
        self.loop_depth = 0;
        self.name_env.enter_scope(body_span, parameter_name_binding_group_id);

        function_id
    }

    pub fn finish_operation_handler(&mut self) {
        self.name_env.exit_scope();
        self.loop_depth = self.suspended_loop_depths.pop().unwrap();
        self.building_function = self
            .suspended_functions
            .pop()
            .expect("an operation handler should suspend its enclosing function");
    }

    /// Starts building a thunk whose body covers `body_span`.
    #[must_use]
    pub fn start_thunk(&mut self, body_span: RelativeSpan) -> (TypedFunctionID, Interned<Ty>) {
        let return_type = self.new_type_inference();
        let effect = self.new_effect_inference();
        let function_id = self.function_map.insert_thunk(return_type.clone(), effect, body_span);

        self.suspended_functions.push(self.building_function);
        self.suspended_loop_depths.push(self.loop_depth);
        self.building_function = function_id;
        self.loop_depth = 0;
        self.name_env.enter_scope(body_span, None);

        (function_id, return_type)
    }

    pub fn finish_thunk(&mut self) {
        self.name_env.exit_scope();
        self.loop_depth = self.suspended_loop_depths.pop().unwrap();
        self.building_function =
            self.suspended_functions.pop().expect("a thunk should suspend its enclosing function");
    }

    #[must_use]
    pub fn insert_closure_parameter(
        &mut self,
        parameter: TypedClosureParameter,
    ) -> TypedClosureParameterID {
        self.function_map.insert_closure_parameter(self.building_function, parameter)
    }

    #[must_use]
    pub fn insert_operation_handler_parameter(
        &mut self,
        parameter: TypedOperationHandlerParameter,
    ) -> TypedOperationHandlerParameterID {
        self.function_map.insert_operation_handler_parameter(self.building_function, parameter)
    }

    #[must_use]
    pub const fn engine(&self) -> &TrackedEngine { &self.engine }

    /// Inserts an expression into the typed AST and returns its ID.
    #[must_use]
    pub fn insert_expression<K: Into<TypedExprKind>>(
        &mut self,
        kind: K,
        span: RelativeSpan,
        ty: Interned<Ty>,
    ) -> TypedExprID {
        let expr = TypedExpr::new(kind.into(), span, ty);
        self.function_map.insert_expression(self.building_function, expr)
    }

    pub fn push_diagnostic(&mut self, diagnostic: impl Into<Diagnostic>) {
        self.diagnostics.push(diagnostic.into());
    }

    pub fn extend_diagnostics(&mut self, diagnostics: impl IntoIterator<Item = Diagnostic>) {
        self.diagnostics.extend(diagnostics);
    }

    pub fn push_error_expression(&mut self, span: RelativeSpan) -> TypedExprID {
        let infer = self.new_type_inference();
        self.insert_expression(typed_expr::errored::Errored::new_empty(), span, infer)
    }

    /// Inserts an errored expression for syntax that the parser could not
    /// parse. Its type is the error type rather than an inference, since the
    /// parser has already reported the error.
    pub fn push_syntax_error_expression(&mut self, span: RelativeSpan) -> TypedExprID {
        let ty = Ty::new_error(TyKind::Star, &self.engine);
        self.insert_expression(typed_expr::errored::Errored::new_empty(), span, ty)
    }

    pub fn push_error_expression_with_children(
        &mut self,
        span: RelativeSpan,
        children: Vec<typed_expr::errored::ErroredChild>,
    ) -> TypedExprID {
        let infer = self.new_type_inference();
        self.insert_expression(typed_expr::errored::Errored::new(children), span, infer)
    }

    pub fn push_error_expression_with_expression_children(
        &mut self,
        span: RelativeSpan,
        children: impl IntoIterator<Item = TypedExprID>,
    ) -> TypedExprID {
        self.push_error_expression_with_children(
            span,
            children.into_iter().map(Into::into).collect(),
        )
    }

    pub fn span_of_expression(&self, id: TypedExprID) -> RelativeSpan {
        self.function_map.get_expression(self.building_function, id).span()
    }

    pub fn span_of_local_expression(&self, id: TypedFunctionLocalID<TypedExprID>) -> RelativeSpan {
        self.function_map.get_expression(id.function_id(), id.local_id()).span()
    }

    /// Records the access of the member at `span`, the dot and the member
    /// after it, of `receiver`, an expression of the function being built.
    pub fn record_member_access(&mut self, span: RelativeSpan, receiver: TypedExprID) {
        self.function_map.insert_member_access(MemberAccess::new(
            span,
            TypedFunctionLocalID::new(self.building_function, receiver),
        ));
    }

    /// Records that the method call named at `span` calls `method_id`.
    pub fn record_method_name(&mut self, span: RelativeSpan, method_id: GlobalSymbolID) {
        self.function_map.insert_method_name(MethodName::new(span, method_id));
    }

    /// Sets the statements of the body of the function being built.
    pub fn set_body(&mut self, statements: Vec<Statement>) {
        self.function_map.extend_statements(self.building_function, statements);
    }

    /// Opens the scope of a statement block covering `span`.
    pub fn enter_block_scope(&mut self, kind: StatementBlockKind, span: RelativeSpan) {
        self.loop_depth += usize::from(kind == StatementBlockKind::LoopBody);
        self.name_env.enter_scope(span, None);
        self.block_scopes.push(kind);
    }

    /// Closes the scope of the innermost statement block.
    pub fn exit_block_scope(&mut self) {
        let kind = self.block_scopes.pop().expect("a statement block should be active");
        self.name_env.exit_scope();
        self.loop_depth -= usize::from(kind == StatementBlockKind::LoopBody);
    }

    #[must_use]
    pub const fn is_inside_loop(&self) -> bool { self.loop_depth > 0 }

    pub const fn enter_unsafe(&mut self) { self.unsafe_depth += 1; }

    pub const fn exit_unsafe(&mut self) { self.unsafe_depth -= 1; }

    #[must_use]
    pub const fn is_inside_unsafe(&self) -> bool { self.unsafe_depth > 0 }

    #[must_use]
    pub fn allows_return(&self) -> bool {
        self.function_map.get_function(self.building_function).context().allows_return()
    }

    #[must_use]
    pub async fn return_type_of_current_function(&self) -> Interned<Ty> {
        match self.function_map.get_function(self.building_function).context() {
            TypedContext::Def(_) => self.engine.get_return_type(self.current_def_id).await,
            TypedContext::Closure(context) => context.return_type().clone(),
            TypedContext::OperationHandler(context) => context.return_type().clone(),
            TypedContext::Thunk(context) => context.return_type().clone(),
        }
    }

    #[must_use]
    pub async fn parameter_map_of_current_function(&self) -> Interned<ParameterMap> {
        self.engine.get_parameter_map(self.current_def_id).await
    }

    #[must_use]
    pub async fn parameter_list_syntax_of_current_function(&self) -> Option<ParameterList> {
        self.engine.get_parameter_list_syntax(self.current_def_id).await
    }

    #[must_use]
    pub async fn def_body_syntax_of_current_function(
        &self,
    ) -> Option<rayc_syntax::statement::Block> {
        self.engine.get_def_body_syntax(self.current_def_id).await
    }

    fn capture_tuple(&self, capture_plan: &capture_plan2::FunctionCapturePlan) -> Interned<Ty> {
        capture_plan.capture_tuple(&self.function_map, &self.engine)
    }
}

impl TAstBuilder {
    #[must_use]
    pub async fn finish(mut self) -> (TypedAst, Vec<Diagnostic>) {
        assert!(
            self.suspended_functions.is_empty(),
            "all suspended functions should be restored before finishing the typed AST"
        );

        // Capture layouts are structural, so their binding types may still
        // contain inference variables. Each binding wakes constraints
        // waiting on a closure.
        let mut captures = self.create_capture_plan_builder();
        captures.force_materialize(&self.function_map, &mut self.constraint_solver).await;
        let captures = captures.finish();
        for (function_id, (inference, span)) in self.closure_captures.take_all_closure_captures() {
            let tuple = self.capture_tuple(captures.plan(function_id));
            self.push_capture_constraint(&inference, &tuple, span).await;
        }

        self.validate_lvalue_requirements().await;
        self.finish_constraints().await;
        self.validate_numeric_literal_ranges().await;

        let solved = self.constraint_solver.finish_constraint_solver().await;

        self.diagnostics.extend(solved.diagnostics);
        let mut ast = TypedAst::builder().functions(self.function_map).captures(captures).build();
        ast.apply_mut_subst(&solved.subst, &self.engine).await;

        let (annotations, undetermined) =
            type_annotation::type_annotation_required_diagnostics(ast.functions(), &self.engine)
                .await;

        // A waiting flow on a type that needs an annotation is that same
        // error.
        let waiting_flows = solved
            .waiting_flows
            .into_iter()
            .filter(|flow| flow.undetermined.is_disjoint(&undetermined))
            .map(|flow| Diagnostic::UndecidedEffect(flow.diagnostic))
            .collect::<Vec<_>>();

        // An undetermined type is often a consequence of another error, e.g. an
        // errored expression has a fresh type that nothing constrains. As rustc
        // does, only ask for an annotation when no other error explains it.
        if self.diagnostics.is_empty() {
            self.diagnostics.extend(annotations);
        }
        self.diagnostics.extend(waiting_flows);

        ast.set_no_error(self.diagnostics.is_empty());
        ast.extend_coroutine_markers(solved.coroutine_markers);

        (ast, self.diagnostics)
    }
}
