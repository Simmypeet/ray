use std::{cmp::Reverse, collections::BTreeMap, convert::Infallible};

use qbice::storage::intern::Interned;
use rayc_ir::{
    address::{Address, Local, Projection},
    cfg::{BlockID, ControlFlowEdge, Instruction, Point, Terminator},
    dataflow::{DataflowProblem, Direction, JoinLattice},
    ir_closure::CaptureMap,
    ir_expr::{
        IRExprID, IRExprKind,
        load::{Load, LoadEffect, LoadKind},
    },
    ir_function::IRFunction,
    liveness::{LiveRanges, expr::ExprLiveness},
    scope::ScopeID,
};
use rayc_lexical::tree::RelativeSpan;
use rayc_semantic_element::{parameter::get_parameter_map, struct_body::get_struct_body};
use rayc_solver::Solver;
use rayc_symbol::core_item::{CoreItem, get_core_item};
use rayc_type::{
    subst::Substitutable,
    ty::{Ty, application::View as ApplicationView},
    where_clause::MarkerPredicate,
};

use crate::{PlaceState, PossibleStates, StackSlots, StackState};

/// Dataflow context for stack initialization and move state.
///
/// It borrows the IR function and its optional shared capture layout so stack
/// roots, scopes, and expressions have one source of truth. Types are
/// normalized and aggregate structure is queried lazily when an address
/// projects into that aggregate, so recursive types are never expanded eagerly.
#[derive(Debug)]
pub struct StackStateProblem<'a> {
    solver: Solver,
    function: &'a IRFunction,
    captures: Option<&'a CaptureMap>,

    /// Where each evaluated value may still be consumed, which decides
    /// whether a scope that ends still owns a value of its own.
    value_liveness: LiveRanges<IRExprID>,
}

impl<'a> StackStateProblem<'a> {
    pub async fn new(
        solver: Solver,
        function: &'a IRFunction,
        captures: Option<&'a CaptureMap>,
    ) -> Self {
        let value_liveness = ExprLiveness::compute(function).await.live_ranges(function);
        Self { solver, function, captures, value_liveness }
    }

    /// Returns whether `value` may still be consumed, or dropped by a
    /// discard written in the IR, at or after `point`.
    pub(crate) fn is_value_live(&self, value: IRExprID, point: Point) -> bool {
        self.value_liveness.live_mode(value, point).is_some()
    }

    /// Returns the type of the evaluated `value`.
    pub(crate) fn value_type(&self, value: IRExprID) -> Interned<Ty> {
        self.function.get_expression(value).ty().clone()
    }

    /// Returns the source of the evaluated `value`.
    pub(crate) fn value_span(&self, value: IRExprID) -> RelativeSpan {
        self.function.get_expression(value).span()
    }

    /// Records the evaluation of `value` in `slots`: it consumes its
    /// operands and is then owned by the innermost active scope.
    ///
    /// A phi consumes each incoming value on the edge from its predecessor
    /// instead; see [`IRFunction::edge_phi_operands`].
    fn evaluate(&self, slots: &mut StackSlots, value: IRExprID) {
        let kind = self.function.get_expression(value).kind();
        if kind.as_phi().is_none() {
            for operand in kind.operands() {
                slots.consume_value(operand);
            }
        }

        slots.define_value(value);
    }

    pub(crate) async fn binding_type(&self, root: Local) -> Interned<Ty> {
        match root {
            Local::Variable(variable_id) => self.function.get_variable(variable_id).ty().clone(),
            Local::Parameter(parameter_id) => {
                self.solver.engine().get_parameter_map(self.solver.site()).await[parameter_id]
                    .ty()
                    .clone()
            }
            Local::ClosureParameter(parameter_id) => self
                .function
                .context()
                .assert_as_closure_context()
                .get_parameter(parameter_id)
                .ty()
                .clone(),
            Local::OperationHandlerParameter(parameter_id) => self
                .function
                .context()
                .assert_as_operation_handler_context()
                .get_parameter(parameter_id)
                .ty()
                .clone(),
            Local::Capture(capture_id) => self
                .captures
                .expect("capture address roots require a nested function capture layout")
                .get_capture(capture_id)
                .storage_ty(self.solver.engine()),
        }
    }

    /// Returns the declaration span of a stack root's binding.
    pub(crate) async fn binding_span(&self, root: Local) -> RelativeSpan {
        match root {
            Local::Variable(variable_id) => self.function.get_variable(variable_id).span(),
            Local::Parameter(parameter_id) => {
                self.solver.engine().get_parameter_map(self.solver.site()).await[parameter_id]
                    .span()
                    .expect("parameters of a function with a body are declared in source")
            }
            Local::ClosureParameter(parameter_id) => self
                .function
                .context()
                .assert_as_closure_context()
                .get_parameter(parameter_id)
                .span(),
            Local::OperationHandlerParameter(parameter_id) => self
                .function
                .context()
                .assert_as_operation_handler_context()
                .get_parameter(parameter_id)
                .span(),
            Local::Capture(capture_id) => self
                .captures
                .expect("capture address roots require a nested function capture layout")
                .get_capture(capture_id)
                .span(),
        }
    }

    /// Returns the stack roots whose lifetime ends with `scope_id`, in the
    /// order their values are dropped.
    ///
    /// Values are dropped in reverse of the order they came into scope. Local
    /// variables drop in reverse declaration order. The root scope then drops
    /// the function inputs, as [`Self::push_inputs_in_drop_order`] orders them.
    pub(crate) async fn scope_roots_in_drop_order(&self, scope_id: ScopeID) -> Vec<Local> {
        let mut roots =
            self.function.declared_variables(scope_id).map(Local::Variable).collect::<Vec<_>>();
        roots.reverse();

        if self.function.root_scope_id() == scope_id {
            self.push_inputs_in_drop_order(&mut roots).await;
        }

        roots
    }

    /// Returns every stack root of the function in the order their values are
    /// dropped: local variables in reverse declaration order, then the
    /// function inputs, as [`Self::push_inputs_in_drop_order`] orders them.
    pub(crate) async fn roots_in_drop_order(&self) -> Vec<Local> {
        let mut variables = self
            .function
            .variables()
            .map(|(variable_id, variable)| (variable.declaration_order(), variable_id))
            .collect::<Vec<_>>();
        variables.sort_unstable_by_key(|(declaration_order, _)| Reverse(*declaration_order));

        let mut roots = variables
            .into_iter()
            .map(|(_, variable_id)| Local::Variable(variable_id))
            .collect::<Vec<_>>();
        self.push_inputs_in_drop_order(&mut roots).await;
        roots
    }

    /// Appends the function inputs in the order their values are dropped when
    /// the root scope ends: parameters in reverse, followed by captures in
    /// reverse, since the capture environment precedes the parameters.
    ///
    /// An operation handler only borrows its captures, which the enclosing
    /// function drops after the handled body, so they are not included.
    async fn push_inputs_in_drop_order(&self, roots: &mut Vec<Local>) {
        let parameters_start = roots.len();
        self.push_parameter_roots(roots).await;
        roots[parameters_start..].reverse();

        if !self.function.context().borrows_captures() {
            let captures_start = roots.len();
            roots.extend(self.capture_roots());
            roots[captures_start..].reverse();
        }
    }

    /// Returns whether `address` selects a capture which this function only
    /// borrows, or a field of one, so no value may be moved out of it.
    ///
    /// A place reached through a pointer or reference held in the capture is
    /// not part of the capture.
    ///
    /// Operation handlers may run many times over one shared environment, so
    /// every call must find its captures intact.
    pub(crate) fn is_borrowed_capture(&self, address: &Address) -> bool {
        self.function.context().borrows_captures()
            && matches!(address.direct_local(), Some(Local::Capture(_)))
    }

    /// Returns whether `load`, producing a value of type `ty`, moves out of
    /// its place: a forced move always does, and an implicit load does unless
    /// the value is `Copy`.
    ///
    /// A load through a dereference never moves: memory behind a raw pointer
    /// is copied bitwise, and moving out of memory behind a reference is an
    /// error reported separately.
    pub(crate) async fn load_moves(&mut self, load: &Load, ty: Interned<Ty>) -> bool {
        match load.effect() {
            LoadEffect::Copies => false,
            LoadEffect::Moves => true,
            LoadEffect::MovesUnlessCopy => !self.type_is_copy(ty).await,
        }
    }

    /// Returns whether `load` moves a value out of memory behind a reference,
    /// which is not allowed since the memory is only borrowed.
    pub(crate) async fn load_moves_out_of_borrow(&mut self, load: &Load, ty: Interned<Ty>) -> bool {
        if !load.address().is_behind_reference() {
            return false;
        }

        match load.kind() {
            // Errors have already been reported.
            LoadKind::Implicit => !ty.contains_error() && !self.type_is_copy(ty).await,
            LoadKind::Move => true,
        }
    }

    pub(crate) const fn solver_mut(&mut self) -> &mut Solver { &mut self.solver }

    pub(crate) const fn engine(&self) -> &rayc_qbice::TrackedEngine { self.solver.engine() }

    async fn type_is_copy(&mut self, ty: Interned<Ty>) -> bool {
        let marker_id = self.solver.engine().get_core_item(CoreItem::Copy).await;
        self.solver.entails_marker_predicate(MarkerPredicate::new(marker_id, ty)).await.holds()
    }

    /// Returns every function input: its parameters in declaration order,
    /// followed by its captures in capture-layout order.
    async fn input_roots(&self) -> Vec<Local> {
        let mut roots = Vec::new();
        self.push_parameter_roots(&mut roots).await;
        roots.extend(self.capture_roots());
        roots
    }

    /// Appends the function's parameters, in declaration order.
    async fn push_parameter_roots(&self, roots: &mut Vec<Local>) {
        let site = self.solver.site();
        roots.extend(self.function.parameter_locals(site, self.solver.engine()).await);
    }

    /// Returns the function's captures, in capture-layout order. Only nested
    /// functions have captures.
    fn capture_roots(&self) -> impl Iterator<Item = Local> + '_ {
        self.captures.into_iter().flat_map(CaptureMap::locals)
    }

    /// Returns the type of the component of `ty` selected by `projection`.
    ///
    /// # Panics
    ///
    /// Panics under the same conditions as [`Self::projection_layer`].
    pub(crate) async fn projected_type(
        &self,
        ty: &Interned<Ty>,
        projection: Projection,
    ) -> Interned<Ty> {
        self.projection_layer(ty, projection, None).await.1
    }

    /// Resolves one projection into its component states and selected type.
    ///
    /// [`PlaceState::move_at`] calls this immediately before traversing each
    /// projection. When the traversed place is uniform, its state is passed as
    /// `uniform`, and this directly constructs the component map used to
    /// expand it, avoiding an intermediate collection of sibling projections.
    /// Without a uniform state, no component map is built. The selected type
    /// becomes the input to the next projection.
    ///
    /// The type is normalized before its shape is inspected. Struct bodies and
    /// generic field substitutions are queried only for the current
    /// projection. Types beneath fields not selected by the address are never
    /// traversed, and no collection of future layers is built, which keeps
    /// recursive types finite.
    ///
    /// # Panics
    ///
    /// Panics if the normalized type is not an application, the projection
    /// kind does not match the type, or the requested component does not exist.
    pub(crate) async fn projection_layer(
        &self,
        ty: &Interned<Ty>,
        projection: Projection,
        uniform: Option<&PossibleStates>,
    ) -> (Option<BTreeMap<Projection, PlaceState>>, Interned<Ty>) {
        let ty = self.solver.normalize(ty).await;
        let Ty::Application(application) = &*ty else {
            panic!("projected type must normalize to an application: {ty:?}");
        };

        match (application.view(), projection) {
            (_, Projection::Deref | Projection::RawDeref) => {
                panic!("tracked places never extend past a dereference: {ty:?}");
            }
            (ApplicationView::Tuple(tuple), Projection::Tuple(index)) => {
                let projected = tuple
                    .args()
                    .get(index)
                    .unwrap_or_else(|| panic!("tuple projection index {index} is out of bounds"))
                    .clone();
                let components = uniform.map(|state| {
                    (0..tuple.args().len())
                        .map(|index| (Projection::Tuple(index), PlaceState::Uniform(state.clone())))
                        .collect()
                });
                (components, projected)
            }
            (ApplicationView::Struct(struct_ty), Projection::Field(field_id)) => {
                let engine = self.solver.engine();
                let substitution = struct_ty.create_subst(engine).await;
                let body = engine.get_struct_body(struct_ty.symbol_id()).await;
                let projected =
                    body[field_id].ty().apply_subst_or_clone(&substitution, engine).await;
                let components = uniform.map(|state| {
                    body.iter()
                        .map(|(id, _)| (Projection::Field(id), PlaceState::Uniform(state.clone())))
                        .collect()
                });
                (components, projected)
            }
            (ApplicationView::Enum(_), Projection::VariantPayload(_)) => {
                todo!("project into enum payloads once places can name a variant")
            }
            (
                ApplicationView::Primitive(_)
                | ApplicationView::Never
                | ApplicationView::Enum(_)
                | ApplicationView::Pointer(_)
                | ApplicationView::Reference(_)
                | ApplicationView::Instance(_)
                | ApplicationView::InstanceAssociated(_)
                | ApplicationView::Closure(_)
                | ApplicationView::DefInstance(_)
                | ApplicationView::NoOpDropInstance(_)
                | ApplicationView::TupleDropInstance(_)
                | ApplicationView::ClosureDropInstance(_)
                | ApplicationView::DefCoroutine(_)
                | ApplicationView::TraitDefCoroutine(_)
                | ApplicationView::ClosureCoroutine(_)
                | ApplicationView::ContinuationDefInstance(_)
                | ApplicationView::CoroutineInstance(_)
                | ApplicationView::CoroutineDropInstance(_)
                | ApplicationView::GeneratedAdtDropInstance(_)
                | ApplicationView::Tuple(_)
                | ApplicationView::Struct(_)
                | ApplicationView::Error,
                Projection::Tuple(_) | Projection::Field(_) | Projection::VariantPayload(_),
            ) => {
                panic!("projection {projection:?} does not match normalized type {ty:?}");
            }
        }
    }
}

impl JoinLattice<StackStateProblem<'_>, Infallible> for StackState {
    #[allow(clippy::match_same_arms)]
    async fn join(
        &mut self,
        other: &Self,
        _dataflow_problem_ctx: &StackStateProblem<'_>,
    ) -> Result<bool, Infallible> {
        match (&mut *self, other) {
            (Self::Unreachable, Self::Unreachable) => Ok(false),
            (Self::Reachable(_), Self::Unreachable) => Ok(false),

            (current @ Self::Unreachable, Self::Reachable(_)) => {
                *current = other.clone();
                Ok(true)
            }
            (Self::Reachable(current), Self::Reachable(incoming)) => {
                Ok(current.join_in_place(incoming))
            }
        }
    }
}

impl DataflowProblem for StackStateProblem<'_> {
    type JoinLattice = StackState;
    type Error = Infallible;

    const DIRECTION: Direction = Direction::Forward;

    // Some values are consumed or defined on one edge only: a phi takes its
    // incoming value on the edge from its predecessor, and a suspension point
    // defines its value on the resume edge.
    const EDGE_SENSITIVE: bool = true;

    async fn bottom(&mut self, _block_id: BlockID) -> Result<StackState, Infallible> {
        Ok(StackState::Unreachable)
    }

    async fn boundary_facts(&mut self, _block_id: BlockID) -> Result<StackState, Infallible> {
        Ok(StackState::reachable())
    }

    async fn transfer_instruction(
        &mut self,
        point: Point,
        instruction: &Instruction,
        state: &mut StackState,
    ) -> Result<(), Infallible> {
        let StackState::Reachable(slots) = state else {
            return Ok(());
        };

        match instruction {
            Instruction::ScopePush(scope_id) => {
                slots.push_scope(*scope_id);

                // Local variables begin their lifetime uninitialized.
                for variable_id in self.function.declared_variables(*scope_id) {
                    slots.set(Local::Variable(variable_id), PlaceState::uninitialized());
                }

                // Function inputs live for the root scope and arrive
                // initialized.
                if self.function.root_scope_id() == *scope_id {
                    for root in self.input_roots().await {
                        slots.set(root, PlaceState::initialized());
                    }
                }
            }
            Instruction::ScopePop(scope_id) => {
                // A value of the scope which is never consumed is dropped
                // just before the scope ends, by drop elaboration.
                slots.pop_scope(*scope_id, |value| self.is_value_live(value, point));

                // Drop local slots as soon as their scope ends to keep states
                // small.
                for variable_id in self.function.declared_variables(*scope_id) {
                    slots.remove(Local::Variable(variable_id));
                }

                // Function inputs share the root scope's lifetime.
                if self.function.root_scope_id() == *scope_id {
                    for root in self.input_roots().await {
                        slots.remove(root);
                    }
                }
            }
            Instruction::Expression(expression_id) => {
                let expression = self.function.get_expression(*expression_id);
                self.evaluate(slots, *expression_id);

                // Loads consume non-Copy places, and forced moves consume any
                // place. Other expressions do not directly change stack
                // initialization state.
                //
                // Moving out of a borrowed capture is an error reported by the
                // check, so the capture stays initialized to avoid cascading
                // use-after-move errors.
                if let IRExprKind::Load(load) = expression.kind()
                    && self.load_moves(load, expression.ty().clone()).await
                    && !self.is_borrowed_capture(load.address())
                {
                    let _ = state.move_out(load.address(), point, self).await;
                }
            }
            Instruction::ExprDiscard(discard) => slots.consume_value(discard.expression()),
            // Drop elaboration only drops places the frame owns, and the drop
            // consumes the value even when it is `Copy`.
            Instruction::AddressDrop(drop) => {
                let _ = state.move_out(drop.address(), point, self).await;
            }
            Instruction::Store(store) => {
                slots.consume_value(store.expression());

                let address = store.address().clone();
                let _ = state.restore(&address, self).await;
            }
        }

        Ok(())
    }

    async fn transfer_terminator(
        &mut self,
        _block_id: BlockID,
        terminator: &Terminator,
        state: &mut StackState,
    ) -> Result<(), Infallible> {
        let StackState::Reachable(slots) = state else {
            return Ok(());
        };

        // No terminator moves a place. The arguments of the expression a
        // suspension point evaluates are evaluated values: the loads which
        // moved them out of their places are instructions of their own,
        // before the terminator. The same holds for the continuation a
        // `Handle` consumes.
        //
        // A terminator does consume values: the condition of a branch, the
        // returned value, and the operands of the expressions it evaluates.
        // Those expressions are defined on the edges, by `transfer_edge`.
        if let Some(value) = terminator.used_value() {
            slots.consume_value(value);
        }
        for expression_id in terminator.evaluated_expressions() {
            for operand in self.function.get_expression(expression_id).kind().operands() {
                slots.consume_value(operand);
            }
        }

        Ok(())
    }

    async fn transfer_edge(
        &mut self,
        edge: &ControlFlowEdge,
        state: &mut StackState,
    ) -> Result<(), Infallible> {
        let StackState::Reachable(slots) = state else {
            return Ok(());
        };

        // The phis of the target consume their incoming values from the
        // source, and the source's terminator defines some values on this
        // edge only.
        for operand in self.function.edge_phi_operands(*edge) {
            slots.consume_value(operand);
        }
        for value in self.function.edge_definitions(*edge) {
            slots.define_value(value);
        }

        Ok(())
    }
}
