use qbice::storage::intern::Interned;
use rayc_lexical::tree::RelativeSpan;
use rayc_type::ty::{Ty, application::ClosureID};
use rayc_typed_ast::{
    capture_plan2::{CapturePlan, CapturedBinding, FunctionCapturePlanID},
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
    typed_function_id: TypedFunctionID,
    typed_function: &'a TypedFunction,
}

impl<'a> LoweringContext<'a> {
    pub fn new(typed_functions: &'a TypedFunctionMap, analysis: &'a CapturePlan) -> Self {
        let typed_function_id = typed_functions.root_id();
        let typed_function = typed_functions.root();
        Self { typed_functions, analysis, typed_function_id, typed_function }
    }

    pub fn for_function(&self, typed_function_id: TypedFunctionID) -> Self {
        Self {
            typed_functions: self.typed_functions,
            analysis: self.analysis,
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

    pub fn variable(&self, id: TypedVariableID) -> &TypedVariable {
        self.typed_function.get_variable(id)
    }

    /// Returns what the nested body `id` captures, in the order of the fields
    /// of its environment.
    pub fn captures_of(
        &self,
        id: TypedFunctionID,
    ) -> impl ExactSizeIterator<Item = CapturedBinding<'a>> + use<'a> {
        self.analysis.plan(id).captures(self.typed_functions)
    }

    pub fn capture_plan_id(&self, id: TypedFunctionID) -> FunctionCapturePlanID {
        self.analysis.plan_id(id).expect("only a nested body has a capture plan")
    }

    pub fn shares_capture_plan(&self, first: TypedFunctionID, second: TypedFunctionID) -> bool {
        self.capture_plan_id(first) == self.capture_plan_id(second)
    }

    pub fn get_name_binding(&self, id: NameBindingID) -> &NameBinding {
        self.typed_functions.get_name_binding(id)
    }

    pub fn get_name_binding_group(&self, id: NameBindingGroupID) -> &NameBindingGroup {
        self.typed_functions.get_name_binding_group(id)
    }
}
