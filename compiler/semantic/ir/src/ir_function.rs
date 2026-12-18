use qbice::{Decode, Encode, Identifiable, StableHash, storage::intern::Interned};
use rayc_arena::ID;
use rayc_lexical::tree::RelativeSpan;
use rayc_qbice::TrackedEngine;
use rayc_symbol::GlobalSymbolID;
use rayc_type::ty::Ty;
use rayc_typed_ast::typed_variable::ExplicitTypeAnnotation;

use crate::{
    address::{Address, Local},
    cfg::{
        BlockID, Cfg, ControlFlowEdge, Instruction, InstructionInsertion, InstructionPoint, Point,
        Reachables, Terminator, Traverser,
    },
    dataflow::{DataflowProblem, DataflowSolution, solve},
    ir_closure::{
        CaptureMapID, IRClosureContext, IRClosureParameter, IRClosureParameterID, IRThunkContext,
    },
    ir_expr::{IRExpr, IRExprID, IRExpressionMap},
    ir_operation_handler::{
        IROperationHandlerContext, IROperationHandlerParameter, IROperationHandlerParameterID,
    },
    ir_variable::{IRVariable, IRVariableID, IRVariableMap},
    scope::{Scope, ScopeID, ScopeMap},
    suspension_point::SuspendingExpr,
    visit::{
        TypeSite, TypeVisitor, TypeVisitorMut, TypeVisitorMutAsync, VisitType, VisitTypeMut,
        VisitTypeMutAsync,
    },
};

mod context;
mod map;

pub use context::IRContext;
pub use map::IRFunctionMap;

pub type IRFunctionID = ID<IRFunction>;

#[derive(Debug, Clone, PartialEq, Eq, StableHash, Encode, Decode, Identifiable)]
pub struct IRFunction {
    cfg: Cfg,
    scope_map: ScopeMap,
    variable_map: IRVariableMap,
    expression_map: IRExpressionMap,
    context: IRContext,
    span: RelativeSpan,
}

impl IRFunction {
    #[must_use]
    pub fn new_def(span: RelativeSpan) -> Self {
        Self {
            cfg: Cfg::default(),
            scope_map: ScopeMap::new(),
            variable_map: IRVariableMap::default(),
            expression_map: IRExpressionMap::default(),
            context: IRContext::Def,
            span,
        }
    }

    #[must_use]
    pub fn new_closure(
        return_ty: Interned<Ty>,
        effect: Interned<Ty>,
        capture_map: CaptureMapID,
        span: RelativeSpan,
    ) -> Self {
        Self {
            cfg: Cfg::default(),
            scope_map: ScopeMap::new(),
            variable_map: IRVariableMap::default(),
            expression_map: IRExpressionMap::default(),
            context: IRContext::Closure(IRClosureContext::new(return_ty, effect, capture_map)),
            span,
        }
    }

    #[must_use]
    pub fn new_thunk(
        return_ty: Interned<Ty>,
        effect: Interned<Ty>,
        capture_map: CaptureMapID,
        span: RelativeSpan,
    ) -> Self {
        Self {
            cfg: Cfg::default(),
            scope_map: ScopeMap::new(),
            variable_map: IRVariableMap::default(),
            expression_map: IRExpressionMap::default(),
            context: IRContext::Thunk(IRThunkContext::new(return_ty, effect, capture_map)),
            span,
        }
    }

    #[must_use]
    pub fn new_operation_handler(
        operation: rayc_symbol::GlobalSymbolID,
        return_ty: Interned<Ty>,
        effect: Interned<Ty>,
        capture_map: CaptureMapID,
        span: RelativeSpan,
        engine: &TrackedEngine,
    ) -> Self {
        Self {
            cfg: Cfg::default(),
            scope_map: ScopeMap::new(),
            variable_map: IRVariableMap::default(),
            expression_map: IRExpressionMap::default(),
            context: IRContext::OperationHandler(IROperationHandlerContext::new(
                operation,
                return_ty,
                effect,
                capture_map,
                engine,
            )),
            span,
        }
    }

    #[must_use]
    pub const fn context(&self) -> &IRContext { &self.context }

    #[must_use]
    pub const fn span(&self) -> RelativeSpan { self.span }

    /// Returns `true` if this IR represents the closure.
    #[must_use]
    pub const fn is_closure(&self) -> bool { matches!(self.context(), IRContext::Closure(_)) }

    /// Returns `true` if this IR represents the top-level definition function.
    #[must_use]
    pub const fn is_def(&self) -> bool { matches!(self.context(), IRContext::Def) }

    /// Returns the lifetime that a run of this function borrows the
    /// environment holding its captures for, when it does not own them; see
    /// [`IRContext::environment_lifetime`].
    #[must_use]
    pub const fn environment_lifetime(&self) -> Option<&Interned<Ty>> {
        self.context.environment_lifetime()
    }

    /// Iterates over the nested functions the expressions of this function
    /// create, in unspecified order; see [`IRExprKind::created_functions`].
    ///
    /// [`IRExprKind::created_functions`]: crate::ir_expr::IRExprKind::created_functions
    pub fn created_functions(&self) -> impl Iterator<Item = IRFunctionID> + '_ {
        self.expression_map
            .expressions()
            .flat_map(|(_, expression)| expression.kind().created_functions())
    }

    /// Returns the parameters of this function, which belongs to the
    /// definition `def_id`, in declaration order; see
    /// [`IRContext::parameter_locals`].
    pub async fn parameter_locals(
        &self,
        def_id: GlobalSymbolID,
        engine: &TrackedEngine,
    ) -> Vec<Local> {
        self.context.parameter_locals(def_id, engine).await
    }

    /// Returns the return type of this function, which belongs to the
    /// definition `def_id`; see [`IRContext::return_ty`].
    pub async fn return_ty(&self, def_id: GlobalSymbolID, engine: &TrackedEngine) -> Interned<Ty> {
        self.context.return_ty(def_id, engine).await
    }

    #[must_use]
    pub fn insert_closure_parameter(
        &mut self,
        parameter: IRClosureParameter,
    ) -> IRClosureParameterID {
        self.context.assert_as_closure_context_mut().insert_parameter(parameter)
    }

    #[must_use]
    pub fn insert_operation_handler_parameter(
        &mut self,
        parameter: IROperationHandlerParameter,
    ) -> IROperationHandlerParameterID {
        match &mut self.context {
            IRContext::OperationHandler(context) => context.insert_parameter(parameter),
            IRContext::Def | IRContext::Closure(_) | IRContext::Thunk(_) => {
                panic!("operation handler parameters require an operation handler context")
            }
        }
    }

    #[must_use]
    pub fn get_expression(&self, id: IRExprID) -> &IRExpr { self.expression_map.get_expression(id) }

    /// Gets the expression that is evaluated at a suspension point as a
    /// [`SuspendingExpr`]. Will panic if the expression cannot be evaluated at
    /// a suspension point.
    #[must_use]
    pub fn get_suspending_expr(&self, id: IRExprID) -> SuspendingExpr<'_> {
        let expression = self.get_expression(id);
        SuspendingExpr::of(expression.kind())
    }

    #[must_use]
    pub fn get_variable(&self, id: IRVariableID) -> &IRVariable {
        self.variable_map.get_variable(id)
    }

    /// Iterates over function-local storage and its IDs.
    ///
    /// The iteration order is not stable.
    #[must_use]
    pub fn variables(&self) -> impl ExactSizeIterator<Item = (IRVariableID, &IRVariable)> {
        self.variable_map.variables()
    }

    #[must_use]
    pub const fn root_scope_id(&self) -> ScopeID { self.scope_map.root_id() }

    #[must_use]
    pub fn declared_variables(
        &self,
        scope_id: ScopeID,
    ) -> impl ExactSizeIterator<Item = IRVariableID> + '_ {
        self.get_scope(scope_id).declared_variables()
    }

    #[must_use]
    fn get_scope(&self, id: ScopeID) -> &Scope { self.scope_map.get_scope(id) }

    #[must_use]
    fn insert_scope(&mut self, parent: ScopeID) -> ScopeID { self.scope_map.insert_scope(parent) }

    #[must_use]
    fn insert_scope_branch(&mut self, parent: ScopeID, branch_count: usize) -> Vec<ScopeID> {
        self.scope_map.insert_branch(parent, branch_count)
    }

    #[must_use]
    pub const fn entry_block(&self) -> BlockID { self.cfg.entry_block() }

    #[must_use]
    pub fn create_block(&mut self) -> BlockID { self.cfg.create_block() }

    #[must_use]
    pub fn insert_expression(&mut self, expression: IRExpr) -> IRExprID {
        self.expression_map.insert_expression(expression)
    }

    #[must_use]
    fn create_variable_in_scope(
        &mut self,
        scope_id: ScopeID,
        ty: Interned<Ty>,
        span: RelativeSpan,
        explicit_type_annotation: Option<ExplicitTypeAnnotation>,
        is_temporary: bool,
    ) -> IRVariableID {
        let variable_id = self.variable_map.insert_variable(
            ty,
            span,
            explicit_type_annotation,
            scope_id,
            is_temporary,
        );
        self.scope_map.register_variable(scope_id, variable_id);
        variable_id
    }

    pub fn push_expression(&mut self, block_id: BlockID, expression: IRExprID) {
        self.cfg.push_expression(block_id, expression);
    }

    pub fn push_expr_discard(
        &mut self,
        block_id: BlockID,
        expression: IRExprID,
        drop_instance: Interned<Ty>,
    ) {
        self.cfg.push_expr_discard(block_id, expression, drop_instance);
    }

    pub fn push_scope_push_instruction(&mut self, block_id: BlockID, scope_id: ScopeID) {
        self.cfg.push_scope_push_instruction(block_id, scope_id);
    }

    pub fn push_scope_pop_instruction(&mut self, block_id: BlockID, scope_id: ScopeID) {
        self.cfg.push_scope_pop_instruction(block_id, scope_id);
    }

    pub fn push_store(
        &mut self,
        block_id: BlockID,
        address: Address,
        value: IRExprID,
        span: RelativeSpan,
    ) {
        self.cfg.push_store(block_id, address, value, span);
    }

    /// Applies every instruction queued in `insertion`.
    pub fn insert_instructions(&mut self, insertion: InstructionInsertion) {
        self.cfg.insert_instructions(insertion);
    }

    /// Redirects `edge` through a new empty block and returns that block.
    ///
    /// Every phi in the edge's target then takes the value that flowed in
    /// along the edge from the new block.
    pub fn split_edge(&mut self, edge: ControlFlowEdge) -> BlockID {
        let split_block = self.cfg.split_edge(edge);

        // The source may still reach the target through another edge, as when
        // both arms of a conditional target it. The phis then keep the value
        // on that edge as well.
        let source_still_incoming = self
            .cfg
            .terminator(edge.source())
            .is_some_and(|terminator| terminator.jump_targets().any(|t| t == edge.target()));

        // Move the value the phis took from the source onto the new block.
        for instruction in self.cfg.instructions(edge.target()) {
            let Instruction::Expression(expression_id) = instruction else {
                continue;
            };
            if let Some(phi) = self.expression_map.phi_mut(*expression_id) {
                phi.split_incoming(edge.source(), split_block, source_still_incoming);
            }
        }

        split_block
    }

    pub fn set_terminator(&mut self, block_id: BlockID, terminator: Terminator) {
        self.cfg.set_terminator(block_id, terminator);
    }

    #[must_use]
    pub fn block_instructions(&self, block_id: BlockID) -> &[Instruction] {
        self.cfg.instructions(block_id)
    }

    /// Iterates over the instructions of a block, in order, each with the
    /// point it sits at.
    #[must_use]
    pub fn block_instructions_with_points(
        &self,
        block_id: BlockID,
    ) -> impl ExactSizeIterator<Item = (InstructionPoint, &Instruction)> {
        self.cfg.instructions_with_points(block_id)
    }

    /// Iterates over the instructions of a block, last to first, each with the
    /// point it sits at.
    #[must_use]
    pub fn block_instructions_with_points_rev(
        &self,
        block_id: BlockID,
    ) -> impl ExactSizeIterator<Item = (InstructionPoint, &Instruction)> {
        self.cfg.instructions_with_points_rev(block_id)
    }

    /// Iterates over the points of `block_id` in order, its terminator last.
    #[must_use]
    pub fn block_points(&self, block_id: BlockID) -> impl DoubleEndedIterator<Item = Point> {
        self.cfg.points(block_id)
    }

    /// Returns the position of `point` within its block; see
    /// [`Cfg::point_index`].
    #[must_use]
    pub fn point_index(&self, point: Point) -> usize { self.cfg.point_index(point) }

    /// Iterates over the points control reaches right after `point`; see
    /// [`Cfg::successor_points`].
    pub fn successor_points(&self, point: Point) -> impl Iterator<Item = Point> + '_ {
        self.cfg.successor_points(point)
    }

    /// Iterates over the points control comes from right before `point`; see
    /// [`Cfg::predecessor_points`].
    pub fn predecessor_points(&self, point: Point) -> impl Iterator<Item = Point> + '_ {
        self.cfg.predecessor_points(point)
    }

    #[must_use]
    pub fn block_terminator(&self, block_id: BlockID) -> Option<&Terminator> {
        self.cfg.terminator(block_id)
    }

    /// Returns the values defined when control flows along `edge`: those the
    /// terminator of its source defines on that edge only, such as the value
    /// a suspension point resumes with.
    pub fn edge_definitions(&self, edge: ControlFlowEdge) -> impl Iterator<Item = IRExprID> + '_ {
        self.block_terminator(edge.source())
            .into_iter()
            .flat_map(move |terminator| terminator.expressions_defined_on(edge.kind()))
    }

    /// Returns the phi operands consumed when control flows along `edge`:
    /// the values the phis of its target take from its source.
    pub fn edge_phi_operands(&self, edge: ControlFlowEdge) -> impl Iterator<Item = IRExprID> + '_ {
        let source = edge.source();
        self.block_instructions(edge.target()).iter().filter_map(move |instruction| {
            let Instruction::Expression(expression_id) = instruction else {
                return None;
            };
            self.get_expression(*expression_id).kind().as_phi()?.value_from(source)
        })
    }

    /// Iterates over the expressions `block_id` evaluates, in order, each
    /// with the point it is evaluated at: its expression instructions, then
    /// the expression of a suspension point that ends it.
    pub fn block_evaluations(
        &self,
        block_id: BlockID,
    ) -> impl Iterator<Item = (Point, IRExprID)> + '_ {
        let instructions =
            self.block_instructions_with_points(block_id).filter_map(|(point, instruction)| {
                match instruction {
                    Instruction::Expression(expression_id) => Some((point.into(), *expression_id)),
                    Instruction::ScopePush(_)
                    | Instruction::ScopePop(_)
                    | Instruction::ExprDiscard(_)
                    | Instruction::AddressDrop(_)
                    | Instruction::EnumDrop(_)
                    | Instruction::Store(_) => None,
                }
            });
        let terminator = self
            .block_terminator(block_id)
            .into_iter()
            .flat_map(Terminator::evaluated_expressions)
            .map(move |expression_id| (Point::Terminator(block_id), expression_id));

        instructions.chain(terminator)
    }

    /// Returns the source of the instruction or terminator at `point`, or
    /// `None` for one that has no source of its own: a scope instruction, a
    /// jump, or a bare return.
    #[must_use]
    pub fn point_span(&self, point: Point) -> Option<RelativeSpan> {
        match point {
            Point::Instruction(instruction_point) => {
                let instruction = &self.block_instructions(instruction_point.block_id)
                    [instruction_point.instruction_idx];

                match instruction {
                    Instruction::Expression(expression_id) => {
                        Some(self.get_expression(*expression_id).span())
                    }
                    Instruction::Store(store) => Some(store.span()),
                    Instruction::ExprDiscard(discard) => {
                        Some(self.get_expression(discard.expression()).span())
                    }
                    Instruction::AddressDrop(drop) => Some(drop.span()),
                    Instruction::EnumDrop(drop) => Some(drop.span()),
                    Instruction::ScopePush(_) | Instruction::ScopePop(_) => None,
                }
            }
            Point::Terminator(id) => {
                // A terminator has the source of the value it consumes, or of
                // the expression it evaluates.
                let terminator = self.block_terminator(id).unwrap();
                if let Some(switch) = terminator.as_variant_switch() {
                    return Some(switch.scrutinee_span());
                }
                terminator
                    .used_value()
                    .or_else(|| terminator.evaluated_expressions().next())
                    .map(|value| self.get_expression(value).span())
            }
        }
    }

    /// Iterates over blocks that do not have a terminator.
    pub fn unterminated_blocks(&self) -> impl Iterator<Item = BlockID> + '_ {
        self.cfg.unterminated_blocks()
    }

    /// Iterates over the blocks reachable from the entry block; see
    /// [`Cfg::traverse`].
    #[must_use]
    pub fn traverse(&self) -> Traverser<'_> { self.cfg.traverse() }

    #[must_use]
    pub fn reachables(&self) -> Reachables { self.cfg.reachables() }

    /// Returns what is reachable in direct form, where no abandon edge is
    /// taken; see [`Cfg::direct_reachables`].
    #[must_use]
    pub fn direct_reachables(&self) -> Reachables { self.cfg.direct_reachables() }

    /// Solves a dataflow problem over this function's control-flow graph.
    pub async fn solve_dataflow<P: DataflowProblem>(
        &self,
        problem: &mut P,
    ) -> Result<DataflowSolution<P::JoinLattice>, P::Error> {
        solve(problem, &self.cfg).await
    }
}

impl IRFunction {
    /// Visits every type of the function `function_id`: its signature, then
    /// its body.
    ///
    /// The definition function stores no signature types.
    fn visit_types<V: TypeVisitor>(&self, function_id: IRFunctionID, visitor: &mut V) {
        self.context.visit_types(TypeSite::Signature(function_id), visitor);

        let body = TypeSite::Body(function_id);
        self.variable_map.visit_types(body, visitor);
        self.expression_map.visit_types(body, visitor);
        self.cfg.visit_types(body, visitor);
    }

    /// Visits every type of the function `function_id` mutably: its
    /// signature, then its body.
    ///
    /// The definition function stores no signature types.
    fn visit_types_mut<V: TypeVisitorMut>(&mut self, function_id: IRFunctionID, visitor: &mut V) {
        self.context.visit_types_mut(TypeSite::Signature(function_id), visitor);

        let body = TypeSite::Body(function_id);
        self.variable_map.visit_types_mut(body, visitor);
        self.expression_map.visit_types_mut(body, visitor);
        self.cfg.visit_types_mut(body, visitor);
    }

    /// Like [`Self::visit_types_mut`], but with a visitor that may await.
    async fn visit_types_mut_async<V: TypeVisitorMutAsync>(
        &mut self,
        function_id: IRFunctionID,
        visitor: &mut V,
    ) {
        self.context.visit_types_mut_async(TypeSite::Signature(function_id), visitor).await;

        let body = TypeSite::Body(function_id);
        self.variable_map.visit_types_mut_async(body, visitor).await;
        self.expression_map.visit_types_mut_async(body, visitor).await;
        self.cfg.visit_types_mut_async(body, visitor).await;
    }
}

#[cfg(test)]
mod tests;
