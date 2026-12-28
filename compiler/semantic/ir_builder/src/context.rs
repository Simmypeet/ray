use qbice::storage::intern::Interned;
use rayc_lexical::tree::RelativeSpan;
use rayc_type::ty::{Ty, application::ClosureID};
use rayc_typed_ast::{
    body_dependency_graph::BodyDependencyGraph,
    capture_plan::{CapturePlan, FunctionCapturePlan, FunctionCapturePlanID},
    name_binding::{NameBinding, NameBindingGroup, NameBindingGroupID, NameBindingID},
    statement::Statement,
    typed_expr::{TypedExpr, TypedExprID},
    typed_function::{
        TypedContext as TypedFunctionContext, TypedFunction, TypedFunctionID, TypedFunctionMap,
    },
    typed_variable::{TypedVariable, TypedVariableID},
};

pub struct LoweringContext<'a> {
    typed_functions: &'a TypedFunctionMap,
    analysis: &'a CapturePlan,
    graph: &'a BodyDependencyGraph,
    typed_function_id: TypedFunctionID,
    typed_function: &'a TypedFunction,
}

impl<'a> LoweringContext<'a> {
    pub fn new(
        typed_functions: &'a TypedFunctionMap,
        analysis: &'a CapturePlan,
        graph: &'a BodyDependencyGraph,
    ) -> Self {
        let typed_function_id = typed_functions.root_id();
        let typed_function = typed_functions.root();
        Self { typed_functions, analysis, graph, typed_function_id, typed_function }
    }

    pub fn for_function(&self, typed_function_id: TypedFunctionID) -> Self {
        Self {
            typed_functions: self.typed_functions,
            analysis: self.analysis,
            graph: self.graph,
            typed_function_id,
            typed_function: self.typed_functions.get_function(typed_function_id),
        }
    }

    pub const fn root_typed_function_id(&self) -> TypedFunctionID { self.typed_functions.root_id() }

    pub const fn typed_function_id(&self) -> TypedFunctionID { self.typed_function_id }

    pub fn closure_function(&self, closure_id: ClosureID) -> Option<TypedFunctionID> {
        self.typed_functions.closure_function(closure_id)
    }

    pub const fn function_span(&self) -> RelativeSpan { self.typed_function.span() }

    pub const fn typed_function_context(&self) -> &TypedFunctionContext {
        self.typed_function.context()
    }

    pub fn statements(&self) -> impl Iterator<Item = &Statement> {
        self.typed_function.statements()
    }

    pub fn expression(&self, id: TypedExprID) -> &TypedExpr {
        self.typed_function.get_expression(id)
    }

    pub fn span_of_expression(&self, id: TypedExprID) -> RelativeSpan {
        self.typed_function.get_expression(id).span()
    }

    pub fn type_of_expression(&self, id: TypedExprID) -> &Interned<Ty> {
        self.typed_function.get_expression(id).ty()
    }

    pub fn function_effect(&self) -> &Interned<Ty> {
        self.typed_functions.effect_of(self.typed_function_id)
    }

    /// The expression of the enclosing function that creates this one.
    pub fn creating_expression(&self) -> &TypedExpr {
        let expression = self
            .graph
            .created_by(self.typed_function_id)
            .expect("only a nested function is created by an expression");
        self.typed_functions.get_expression(expression.function_id(), expression.local_id())
    }

    pub fn variable(&self, id: TypedVariableID) -> &TypedVariable {
        self.typed_function.get_variable(id)
    }

    pub fn capture_plan(&self, id: TypedFunctionID) -> &FunctionCapturePlan {
        self.analysis.plan(id)
    }

    pub fn capture_plan_id(&self, id: TypedFunctionID) -> FunctionCapturePlanID {
        self.analysis.plan_id(id)
    }

    pub fn shares_capture_plan(&self, first: TypedFunctionID, second: TypedFunctionID) -> bool {
        self.analysis.shares_plan(first, second)
    }

    pub fn get_name_binding(&self, id: NameBindingID) -> &NameBinding {
        self.typed_functions.get_name_binding(id)
    }

    pub fn get_name_binding_group(&self, id: NameBindingGroupID) -> &NameBindingGroup {
        self.typed_functions.get_name_binding_group(id)
    }
}
