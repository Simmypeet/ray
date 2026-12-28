use qbice::{Decode, Encode, Identifiable, StableHash, storage::intern::Interned};
use rayc_arena::{Arena, ID};
use rayc_hash::FxHashMap;
use rayc_lexical::tree::RelativeSpan;
use rayc_qbice::TrackedEngine;
use rayc_source_file::ByteIndex;
use rayc_symbol::{GlobalSymbolID, source_map::to_absolute_span};
use rayc_type::{
    subst::{MutSubstitutable, Subst},
    ty::{Ty, application::ClosureID},
};

use crate::{
    block::Block,
    is_solved::IsSolved,
    member_access::{MemberAccess, MethodName},
    name_binding::{
        NameBinding, NameBindingGroup, NameBindingGroupID, NameBindingID, NameBindingMap,
    },
    statement::Statement,
    typed_closure::{TypedClosureContext, TypedClosureParameter, TypedClosureParameterID},
    typed_expr::{
        Descendants, LvalueClassification, TypedExpr, TypedExprID, TypedExprKind, TypedExprMap,
    },
    typed_operation_handler::{
        TypedOperationHandlerContext, TypedOperationHandlerParameter,
        TypedOperationHandlerParameterID,
    },
    typed_thunk::TypedThunkContext,
    typed_variable::{TypedVariable, TypedVariableID, TypedVariableMap},
};

#[derive(Debug, Clone, PartialEq, Eq, StableHash, Encode, Decode, Identifiable)]
pub struct TypedFunctionMap {
    name_binding_map: NameBindingMap,
    functions: Arena<TypedFunction>,
    root: TypedFunctionID,
    closures: FxHashMap<ClosureID, TypedFunctionID>,

    /// The member accesses of every function, in the order they were bound.
    member_accesses: Vec<MemberAccess>,

    /// The names of the method calls of every function.
    method_names: Vec<MethodName>,
}

impl TypedFunctionMap {
    /// Creates the map of a def whose parameters can be referred to by name
    /// in `parameter_visibility`, its body.
    #[must_use]
    pub fn new(root_effect: Interned<Ty>, parameter_visibility: RelativeSpan) -> Self {
        let mut name_binding_map = NameBindingMap::default();
        let parameter_name_binding_group_id =
            name_binding_map.new_name_binding_group(parameter_visibility);

        let mut functions = Arena::default();
        let root = functions.insert(TypedFunction::new(
            TypedContext::Def(TypedDefContext::new(parameter_name_binding_group_id)),
            root_effect,
            parameter_visibility,
        ));

        Self {
            name_binding_map,
            functions,
            root,
            closures: FxHashMap::default(),
            member_accesses: Vec::new(),
            method_names: Vec::new(),
        }
    }

    /// Assigns an owner-local identity to a nominal closure's function.
    #[must_use]
    pub fn register_closure(&mut self, function_id: TypedFunctionID) -> ClosureID {
        let _ = self.get_function(function_id).context().assert_as_closure_context();
        let closure_id = ClosureID::new(function_id.index());
        assert!(self.closures.insert(closure_id, function_id).is_none());
        closure_id
    }

    #[must_use]
    pub fn closure_function(&self, closure_id: ClosureID) -> Option<TypedFunctionID> {
        self.closures.get(&closure_id).copied()
    }

    /// Iterates over nominal closure identities and their local functions.
    pub fn closures(&self) -> impl ExactSizeIterator<Item = (ClosureID, TypedFunctionID)> {
        self.closures.iter().map(|(closure_id, function_id)| (*closure_id, *function_id))
    }

    #[must_use]
    pub const fn root_id(&self) -> TypedFunctionID { self.root }

    #[must_use]
    pub fn root(&self) -> &TypedFunction {
        self.functions.get(self.root).expect("Root function should exist")
    }

    #[must_use]
    pub fn get_function(&self, id: TypedFunctionID) -> &TypedFunction {
        self.functions.get(id).expect("FunctionID should be valid")
    }

    #[must_use]
    pub fn get_expression(&self, function_id: TypedFunctionID, id: TypedExprID) -> &TypedExpr {
        self.get_function(function_id).get_expression(id)
    }

    pub fn statements(&self, function_id: TypedFunctionID) -> impl Iterator<Item = &Statement> {
        self.get_function(function_id).statements()
    }

    #[must_use]
    pub fn effect_of(&self, function_id: TypedFunctionID) -> &Interned<Ty> {
        self.get_function(function_id).effect()
    }

    #[must_use]
    pub fn classify_lvalue(
        &self,
        function_id: TypedFunctionID,
        id: TypedExprID,
    ) -> LvalueClassification {
        self.get_function(function_id).classify_lvalue(id)
    }

    #[must_use]
    pub fn parameter_name_binding_group_id_of(
        &self,
        function_id: TypedFunctionID,
    ) -> Option<NameBindingGroupID> {
        match self.get_function(function_id).context() {
            TypedContext::Def(context) => Some(context.parameter_name_binding_group_id()),
            TypedContext::Closure(context) => Some(context.parameter_name_binding_group_id()),
            TypedContext::OperationHandler(context) => {
                Some(context.parameter_name_binding_group_id())
            }
            TypedContext::Thunk(_) => None,
        }
    }

    #[must_use]
    pub fn parameter_name_binding_group_id_of_root(&self) -> NameBindingGroupID {
        self.parameter_name_binding_group_id_of(self.root)
            .expect("the root function should have a parameter name-binding group")
    }

    /// Iterates over all functions belonging to this def and their IDs.
    ///
    /// The iteration order is not stable.
    pub fn functions(&self) -> impl ExactSizeIterator<Item = (TypedFunctionID, &TypedFunction)> {
        self.functions.iter()
    }

    #[must_use]
    pub fn insert_closure(
        &mut self,
        return_type: Interned<Ty>,
        effect: Interned<Ty>,
        span: RelativeSpan,
        parameter_visibility: RelativeSpan,
    ) -> TypedFunctionID {
        let parameter_name_binding_group_id =
            self.name_binding_map.new_name_binding_group(parameter_visibility);

        self.functions.insert(TypedFunction::new(
            TypedContext::Closure(TypedClosureContext::new(
                parameter_name_binding_group_id,
                return_type,
            )),
            effect,
            span,
        ))
    }

    #[must_use]
    pub fn insert_operation_handler(
        &mut self,
        operation: GlobalSymbolID,
        return_type: Interned<Ty>,
        effect: Interned<Ty>,
        span: RelativeSpan,
        parameter_visibility: RelativeSpan,
    ) -> TypedFunctionID {
        let parameter_name_binding_group_id =
            self.name_binding_map.new_name_binding_group(parameter_visibility);

        self.functions.insert(TypedFunction::new(
            TypedContext::OperationHandler(TypedOperationHandlerContext::new(
                operation,
                parameter_name_binding_group_id,
                return_type,
            )),
            effect,
            span,
        ))
    }

    #[must_use]
    pub fn insert_thunk(
        &mut self,
        return_type: Interned<Ty>,
        effect: Interned<Ty>,
        span: RelativeSpan,
    ) -> TypedFunctionID {
        self.functions.insert(TypedFunction::new(
            TypedContext::Thunk(TypedThunkContext::new(return_type)),
            effect,
            span,
        ))
    }

    #[must_use]
    pub fn insert_closure_parameter(
        &mut self,
        function_id: TypedFunctionID,
        parameter: TypedClosureParameter,
    ) -> TypedClosureParameterID {
        let function = self.functions.get_mut(function_id).expect("FunctionID should be valid");

        function.context.assert_as_closure_context_mut().insert_parameter(parameter)
    }

    #[must_use]
    pub fn insert_operation_handler_parameter(
        &mut self,
        function_id: TypedFunctionID,
        parameter: TypedOperationHandlerParameter,
    ) -> TypedOperationHandlerParameterID {
        let function = self.functions.get_mut(function_id).expect("FunctionID should be valid");

        function.context.assert_as_operation_handler_context_mut().insert_parameter(parameter)
    }

    #[must_use]
    pub fn insert_expression(
        &mut self,
        function_id: TypedFunctionID,
        expression: TypedExpr,
    ) -> TypedExprID {
        self.functions
            .get_mut(function_id)
            .expect("FunctionID should be valid")
            .insert_expression(expression)
    }

    #[must_use]
    pub fn insert_variable(
        &mut self,
        function_id: TypedFunctionID,
        variable: TypedVariable,
    ) -> TypedVariableID {
        self.functions
            .get_mut(function_id)
            .expect("FunctionID should be valid")
            .insert_variable(variable)
    }

    pub fn extend_statements(
        &mut self,
        function_id: TypedFunctionID,
        statements: impl IntoIterator<Item = Statement>,
    ) {
        self.functions
            .get_mut(function_id)
            .expect("FunctionID should be valid")
            .extend_statements(statements);
    }

    #[must_use]
    pub fn get_name_binding(&self, id: NameBindingID) -> &NameBinding {
        self.name_binding_map.get_name_binding(id)
    }

    #[must_use]
    pub fn get_name_binding_group(&self, id: NameBindingGroupID) -> &NameBindingGroup {
        self.name_binding_map.get_name_binding_group(id)
    }

    /// Iterates over all name bindings belonging to this def and their IDs.
    ///
    /// The iteration order is not stable.
    pub fn name_bindings(&self) -> impl ExactSizeIterator<Item = (NameBindingID, &NameBinding)> {
        self.name_binding_map.name_bindings()
    }

    #[must_use]
    pub fn insert_name_binding(&mut self, name_binding: NameBinding) -> NameBindingID {
        self.name_binding_map.insert_name_binding(name_binding)
    }

    #[must_use]
    pub fn insert_name_binding_group(
        &mut self,
        name_binding_group: NameBindingGroup,
    ) -> NameBindingGroupID {
        self.name_binding_map.insert_name_binding_group(name_binding_group)
    }

    #[must_use]
    pub fn lookup_name_binding(
        &self,
        group_id: NameBindingGroupID,
        name: &str,
    ) -> Option<NameBindingID> {
        self.name_binding_map.lookup_name(group_id, name)
    }

    pub fn insert_name_binding_to_group(
        &mut self,
        group_id: NameBindingGroupID,
        name_binding_id: NameBindingID,
    ) -> Result<(), NameBindingID> {
        self.name_binding_map.insert_name_binding_to_group(group_id, name_binding_id)
    }

    /// Creates an empty name binding group whose bindings can be referred to
    /// by name in `visibility`.
    pub fn new_name_binding_group(&mut self, visibility: RelativeSpan) -> NameBindingGroupID {
        self.name_binding_map.new_name_binding_group(visibility)
    }

    /// Iterates over the name bindings of this def that can be referred to by
    /// name at `offset`, a byte index in the source file of the def.
    ///
    /// See [`NameBindingMap::visible_name_bindings`].
    pub async fn visible_name_bindings(
        &self,
        engine: &TrackedEngine,
        offset: ByteIndex,
    ) -> impl Iterator<Item = (NameBindingID, &NameBinding)> {
        self.name_binding_map.visible_name_bindings(engine, offset).await
    }

    /// Records a member access of this def.
    pub fn insert_member_access(&mut self, member_access: MemberAccess) {
        self.member_accesses.push(member_access);
    }

    /// Records the name of a method call of this def.
    pub fn insert_method_name(&mut self, method_name: MethodName) {
        self.method_names.push(method_name);
    }

    /// Returns the method whose call's name the cursor at `offset` is on,
    /// with the span of the name.
    pub async fn method_at(
        &self,
        engine: &TrackedEngine,
        offset: ByteIndex,
    ) -> Option<(GlobalSymbolID, RelativeSpan)> {
        for method_name in &self.method_names {
            if method_name.holds_cursor(engine, offset).await {
                return Some((method_name.method_id(), method_name.span()));
            }
        }

        None
    }

    /// Returns the type of the receiver of the member access whose member the
    /// cursor at `offset` is on, a byte index in the source file of the def.
    ///
    /// The accesses of a chain such as `p.inner.x` do not overlap, so at most
    /// one access holds the cursor.
    pub async fn receiver_type_at(
        &self,
        engine: &TrackedEngine,
        offset: ByteIndex,
    ) -> Option<&Interned<Ty>> {
        for member_access in &self.member_accesses {
            if !member_access.holds_cursor(engine, offset).await {
                continue;
            }

            let receiver = member_access.receiver();
            return Some(
                self.get_function(receiver.function_id()).get_type_of_expr_id(receiver.local_id()),
            );
        }

        None
    }

    /// Returns the name binding of this def that the cursor at `offset`, a
    /// byte index in the source file of the def, touches, with the span the
    /// cursor touches: the pattern declaring the binding, or an identifier
    /// referring to it.
    ///
    /// Patterns and identifiers do not overlap, so at most one of them holds
    /// the cursor, unless the cursor sits between two of them.
    pub async fn name_binding_at(
        &self,
        engine: &TrackedEngine,
        offset: ByteIndex,
    ) -> Option<(&NameBinding, RelativeSpan)> {
        // the patterns declaring the bindings
        for (_, name_binding) in self.name_bindings() {
            if engine.to_absolute_span(name_binding.span()).await.touches_cursor(offset) {
                return Some((name_binding, *name_binding.span()));
            }
        }

        // the identifiers referring to them, in every nested function
        for function in self.functions.items() {
            for (_, expression) in function.expressions() {
                let TypedExprKind::Identifier(identifier) = expression.kind() else {
                    continue;
                };
                if engine.to_absolute_span(&expression.span()).await.touches_cursor(offset) {
                    let name_binding = self.get_name_binding(identifier.name_binding_id());
                    return Some((name_binding, expression.span()));
                }
            }
        }

        None
    }
}

impl TypedFunctionMap {
    /// Returns whether `function_id` and the bindings it declares hold no
    /// inference variable, other than of a lifetime.
    #[must_use]
    pub fn is_function_solved(&self, function_id: TypedFunctionID) -> bool {
        self.get_function(function_id).is_solved()
            && self.name_bindings().all(|(_, name_binding)| {
                name_binding.originating_function_id() != function_id || name_binding.is_solved()
            })
    }
}

impl MutSubstitutable for TypedFunctionMap {
    async fn apply_mut_subst(&mut self, subst: &Subst, engine: &TrackedEngine) {
        self.name_binding_map.apply_mut_subst(subst, engine).await;

        for function in self.functions.items_mut() {
            function.apply_mut_subst(subst, engine).await;
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, StableHash, Encode, Decode, Identifiable)]
pub struct TypedFunction {
    variable_map: TypedVariableMap,
    typed_expr_map: TypedExprMap,
    block: Block,
    context: TypedContext,
    span: RelativeSpan,
}

impl TypedFunction {
    fn new(context: TypedContext, effect: Interned<Ty>, span: RelativeSpan) -> Self {
        Self {
            variable_map: TypedVariableMap::default(),
            typed_expr_map: TypedExprMap::default(),
            block: Block::new(effect),
            context,
            span,
        }
    }

    #[must_use]
    pub const fn context(&self) -> &TypedContext { &self.context }

    #[must_use]
    pub const fn span(&self) -> RelativeSpan { self.span }

    pub fn statements(&self) -> impl Iterator<Item = &Statement> { self.block.statements() }

    #[must_use]
    const fn effect(&self) -> &Interned<Ty> { self.block.effect() }

    #[must_use]
    pub fn get_expression(&self, id: TypedExprID) -> &TypedExpr {
        self.typed_expr_map.get_expression(id)
    }

    /// Iterates over all expressions of this function and their IDs.
    ///
    /// The iteration order is not stable.
    pub fn expressions(&self) -> impl ExactSizeIterator<Item = (TypedExprID, &TypedExpr)> {
        self.typed_expr_map.expressions()
    }

    #[must_use]
    pub fn descendants(&self, root: TypedExprID) -> Descendants<'_> {
        self.typed_expr_map.descendants(root)
    }

    #[must_use]
    pub fn contains_errored(&self, root: TypedExprID) -> bool {
        self.typed_expr_map.contains_errored(root)
    }

    #[must_use]
    pub fn classify_lvalue(&self, id: TypedExprID) -> LvalueClassification {
        self.typed_expr_map.classify_lvalue(id)
    }

    #[must_use]
    pub fn get_variable(&self, id: TypedVariableID) -> &TypedVariable {
        self.variable_map.get_variable(id)
    }

    #[must_use]
    fn insert_expression(&mut self, expression: TypedExpr) -> TypedExprID {
        self.typed_expr_map.insert_expression(expression)
    }

    #[must_use]
    fn insert_variable(&mut self, variable: TypedVariable) -> TypedVariableID {
        self.variable_map.insert_variable(variable)
    }

    fn extend_statements(&mut self, statements: impl IntoIterator<Item = Statement>) {
        self.block.extend_statements(statements);
    }

    #[must_use]
    pub fn get_type_of_expr_id(&self, expr_id: TypedExprID) -> &Interned<Ty> {
        self.typed_expr_map.get_expression(expr_id).ty()
    }
}

impl MutSubstitutable for TypedFunction {
    async fn apply_mut_subst(&mut self, subst: &Subst, engine: &TrackedEngine) {
        self.variable_map.apply_mut_subst(subst, engine).await;
        self.typed_expr_map.apply_mut_subst(subst, engine).await;
        self.block.apply_mut_subst(subst, engine).await;

        match &mut self.context {
            TypedContext::Def(_) => {}
            TypedContext::Closure(context) => context.apply_mut_subst(subst, engine).await,
            TypedContext::OperationHandler(context) => context.apply_mut_subst(subst, engine).await,
            TypedContext::Thunk(context) => context.apply_mut_subst(subst, engine).await,
        }
    }
}

impl IsSolved for TypedFunction {
    fn is_solved(&self) -> bool {
        self.variable_map.is_solved()
            && self.typed_expr_map.is_solved()
            && self.block.is_solved()
            && match &self.context {
                TypedContext::Def(_) => true,
                TypedContext::Closure(context) => context.is_solved(),
                TypedContext::OperationHandler(context) => context.is_solved(),
                TypedContext::Thunk(context) => context.is_solved(),
            }
    }
}

pub type TypedFunctionID = ID<TypedFunction>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
pub struct TypedFunctionLocalID<LocalID> {
    function_id: TypedFunctionID,
    local_id: LocalID,
}

impl<LocalID> TypedFunctionLocalID<LocalID> {
    #[must_use]
    pub const fn new(function_id: TypedFunctionID, local_id: LocalID) -> Self {
        Self { function_id, local_id }
    }

    #[must_use]
    pub const fn function_id(&self) -> TypedFunctionID { self.function_id }

    #[must_use]
    pub const fn local_id(&self) -> LocalID
    where
        LocalID: Copy,
    {
        self.local_id
    }
}

#[derive(Debug, Clone, PartialEq, Eq, StableHash, Encode, Decode)]
pub enum TypedContext {
    Def(TypedDefContext),
    Closure(TypedClosureContext),
    OperationHandler(TypedOperationHandlerContext),
    Thunk(TypedThunkContext),
}

impl TypedContext {
    /// A closure's return type is the type of its body, so it has no `return`.
    #[must_use]
    pub const fn allows_return(&self) -> bool {
        match self {
            Self::Def(_) | Self::OperationHandler(_) | Self::Thunk(_) => true,
            Self::Closure(_) => false,
        }
    }

    #[must_use]
    pub const fn get_paramter_name_binding_group_id(&self) -> Option<NameBindingGroupID> {
        match self {
            Self::Def(context) => Some(context.parameter_name_binding_group_id()),
            Self::Closure(context) => Some(context.parameter_name_binding_group_id()),
            Self::OperationHandler(context) => Some(context.parameter_name_binding_group_id()),
            Self::Thunk(_) => None,
        }
    }

    #[must_use]
    #[track_caller]
    pub fn assert_as_def_context(&self) -> &TypedDefContext {
        match self {
            Self::Def(context) => context,
            Self::Closure(_) | Self::OperationHandler(_) | Self::Thunk(_) => {
                panic!("expected a def context, found a nested function context")
            }
        }
    }

    #[must_use]
    #[track_caller]
    pub fn assert_as_closure_context(&self) -> &TypedClosureContext {
        match self {
            Self::Def(_) | Self::OperationHandler(_) | Self::Thunk(_) => {
                panic!("expected a closure context, found a non-closure context")
            }
            Self::Closure(context) => context,
        }
    }

    #[track_caller]
    fn assert_as_closure_context_mut(&mut self) -> &mut TypedClosureContext {
        match self {
            Self::Def(_) | Self::OperationHandler(_) | Self::Thunk(_) => {
                panic!("expected a closure context, found a non-closure context")
            }
            Self::Closure(context) => context,
        }
    }

    #[must_use]
    #[track_caller]
    pub fn assert_as_operation_handler_context(&self) -> &TypedOperationHandlerContext {
        match self {
            Self::Def(_) | Self::Closure(_) | Self::Thunk(_) => {
                panic!("expected an operation handler context, found another function context")
            }
            Self::OperationHandler(context) => context,
        }
    }

    #[track_caller]
    fn assert_as_operation_handler_context_mut(&mut self) -> &mut TypedOperationHandlerContext {
        match self {
            Self::Def(_) | Self::Closure(_) | Self::Thunk(_) => {
                panic!("expected an operation handler context, found another function context")
            }
            Self::OperationHandler(context) => context,
        }
    }

    #[must_use]
    #[track_caller]
    pub fn assert_as_thunk_context(&self) -> &TypedThunkContext {
        match self {
            Self::Def(_) | Self::Closure(_) | Self::OperationHandler(_) => {
                panic!("expected a thunk context, found another function context")
            }
            Self::Thunk(context) => context,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, StableHash, Encode, Decode)]
pub struct TypedDefContext {
    parameter_name_binding_group_id: NameBindingGroupID,
}

impl TypedDefContext {
    const fn new(parameter_name_binding_group_id: NameBindingGroupID) -> Self {
        Self { parameter_name_binding_group_id }
    }

    #[must_use]
    pub const fn parameter_name_binding_group_id(&self) -> NameBindingGroupID {
        self.parameter_name_binding_group_id
    }
}
