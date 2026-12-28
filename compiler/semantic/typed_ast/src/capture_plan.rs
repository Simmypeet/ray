use qbice::{Decode, Encode, Identifiable, StableHash, storage::intern::Interned};
use rayc_arena::{Arena, ID, VecArena};
use rayc_hash::FxHashMap;
use rayc_lexical::tree::RelativeSpan;
use rayc_qbice::TrackedEngine;
use rayc_type::{
    capture::{CaptureMode, LoadKind},
    ty::{Mutability, Ty},
};

use crate::{
    name_binding::{NameBinding, NameBindingID},
    statement::Statement,
    typed_expr::{
        self, TypedExpr, TypedExprID, TypedExprKind,
        binary::BinaryOp,
        errored::{Errored, ErroredChild},
        struct_initialization::FieldInitializer,
    },
    typed_function::{TypedFunctionID, TypedFunctionMap},
};

/// Decides whether values of a type are `Copy`, which capture inference needs
/// to tell a read that borrows a binding from one that moves it.
pub trait CopyOracle {
    /// Returns whether a value of `ty` is `Copy`.
    fn is_copy(&mut self, ty: &Interned<Ty>) -> impl Future<Output = Option<bool>> + Send;
}

struct UndecidedIsNotCopy<'x, O>(&'x mut O);

impl<O: CopyOracle + Send> CopyOracle for UndecidedIsNotCopy<'_, O> {
    async fn is_copy(&mut self, ty: &Interned<Ty>) -> Option<bool> {
        Some(self.0.is_copy(ty).await.unwrap_or(false))
    }
}

#[derive(Debug)]
struct FunctionCapturePlanDraft {
    parent_draft: Option<ID<Self>>,
    captures: FxHashMap<NameBindingID, CaptureMode>,

    /// The captured bindings by first use, which decides their drop order.
    use_order: Vec<NameBindingID>,

    child_drafts: Vec<ID<Self>>,
    designated_function_ids: Vec<TypedFunctionID>,

    /// Uses not in `captures` yet, as they wait on whether a type is `Copy`.
    pending_uses: Vec<PendingUse>,
}

/// A plain value use of a binding, possibly through projections.
#[derive(Debug)]
struct PendingUse {
    name_binding_id: NameBindingID,

    /// The type of the value read, such as that of `p.count`.
    used_ty: Interned<Ty>,
}

impl PendingUse {
    /// Returns how the use captures its binding, once that is known.
    async fn refine(&self, copy_oracle: &mut impl CopyOracle) -> Option<CaptureMode> {
        let is_copy = copy_oracle.is_copy(&self.used_ty).await?;

        Some(if is_copy {
            // a `Copy` value is copied out through a shared reference
            CaptureMode::Reference(Mutability::Immutable)
        } else {
            CaptureMode::Value(LoadKind::Implicit)
        })
    }
}

/// How the enclosing expression uses its child.
enum UseMode {
    /// A plain read of a value of type `used_ty`.
    Implicit {
        used_ty: Interned<Ty>,
    },
    Known(CaptureMode),
}

impl FunctionCapturePlanDraft {
    fn add_use(&mut self, name_binding_id: NameBindingID, use_mode: UseMode) {
        match use_mode {
            UseMode::Implicit { used_ty } => {
                self.pending_uses.push(PendingUse { name_binding_id, used_ty });
            }
            UseMode::Known(mode) => join_capture(&mut self.captures, name_binding_id, mode),
        }
    }

    /// Propagates the captures of a nested body.
    fn merge_child(&mut self, function_map: &TypedFunctionMap, child: &FunctionCapturePlan) {
        for &(name_binding_id, mode) in &child.captures {
            let owning_function_id =
                function_map.get_name_binding(name_binding_id).originating_function_id();

            // a binding this function owns is not captured from outside
            if !self.designated_function_ids.contains(&owning_function_id) {
                join_capture(&mut self.captures, name_binding_id, mode);
            }
        }
    }

    async fn refine_pending_uses(&mut self, copy_oracle: &mut impl CopyOracle) {
        let mut i = 0;
        while i < self.pending_uses.len() {
            let pending = &self.pending_uses[i];
            if let Some(mode) = pending.refine(copy_oracle).await {
                join_capture(&mut self.captures, pending.name_binding_id, mode);
                self.pending_uses.swap_remove(i);
            } else {
                i += 1;
            }
        }
    }
}

fn join_capture(
    captures: &mut FxHashMap<NameBindingID, CaptureMode>,
    name_binding_id: NameBindingID,
    mode: CaptureMode,
) {
    captures
        .entry(name_binding_id)
        .and_modify(|existing| *existing = existing.join(mode))
        .or_insert(mode);
}

struct CurrentFunction<'x> {
    function_map: &'x TypedFunctionMap,
    capture_plan_draft_id: Option<ID<FunctionCapturePlanDraft>>,
    function_id: TypedFunctionID,
}

impl<'x> CurrentFunction<'x> {
    fn get_expression(&self, expression_id: TypedExprID) -> &'x TypedExpr {
        self.function_map.get_expression(self.function_id, expression_id)
    }

    fn owns_binding(&self, name_binding_id: NameBindingID) -> bool {
        self.function_map.get_name_binding(name_binding_id).originating_function_id()
            == self.function_id
    }
}

impl Drafts {
    fn visit_body(
        &mut self,
        function_map: &TypedFunctionMap,
        function_id: TypedFunctionID,
        capture_plan_draft_id: Option<ID<FunctionCapturePlanDraft>>,
    ) {
        let current_function = CurrentFunction { function_map, capture_plan_draft_id, function_id };

        let function_body = function_map.get_function(function_id);

        for statement in function_body.statements() {
            self.visit_statement(&current_function, statement);
        }
    }

    #[expect(clippy::too_many_lines)]
    fn visit_expression(
        &mut self,
        current_function: &CurrentFunction<'_>,
        expression_id: TypedExprID,
        use_mode: UseMode,
    ) {
        let expr = current_function.get_expression(expression_id);

        #[expect(clippy::match_same_arms)]
        match expr.kind() {
            TypedExprKind::Identifier(identifier) => {
                self.visit_identifier(current_function, identifier.name_binding_id(), use_mode);
            }

            TypedExprKind::Literal(_) => {}

            // NOTE: This expression has nested function bodies. It will be
            // handled in a separate pass.
            TypedExprKind::Closure(cl) => {
                let draft_id = self.new_draft(
                    current_function.capture_plan_draft_id,
                    std::iter::once(cl.function_id()),
                );
                self.visit_body(current_function.function_map, cl.function_id(), Some(draft_id));
            }

            TypedExprKind::RunWith(rw) => {
                let draft_id = self
                    .new_draft(current_function.capture_plan_draft_id, std::iter::once(rw.body()));
                self.visit_body(current_function.function_map, rw.body(), Some(draft_id));

                // The handlers of one `run ... with` share a capture layout.
                let draft_id =
                    self.new_draft(current_function.capture_plan_draft_id, rw.operation_handlers());
                for handler in rw.operation_handlers() {
                    self.visit_body(current_function.function_map, handler, Some(draft_id));
                }
            }

            TypedExprKind::TupleIndex(tuple_index) => {
                self.visit_expression(current_function, tuple_index.operand(), use_mode);
            }
            TypedExprKind::FieldAccess(field_access) => {
                self.visit_expression(current_function, field_access.operand(), use_mode);
            }

            TypedExprKind::Tuple(tuple) => {
                self.visit_operands(current_function, tuple.elements().iter().copied());
            }

            TypedExprKind::Call(call) => {
                self.visit_operands(current_function, call.arguments().iter().copied());
            }

            TypedExprKind::Coro(coro) => {
                self.visit_operands(current_function, coro.arguments().iter().copied());
            }

            TypedExprKind::Binary(binary) => {
                self.visit_binary(current_function, binary);
            }
            TypedExprKind::IfElse(if_else) => {
                self.visit_operands(
                    current_function,
                    if_else
                        .conditional_arms()
                        .flat_map(|x| [x.condition(), x.arm()])
                        .chain(if_else.else_arm()),
                );
            }

            TypedExprKind::While(w) => {
                self.visit_operand(current_function, w.condition());
                self.visit_statements(current_function, w.body());
            }

            TypedExprKind::RefOf(ref_of) => {
                self.visit_expression(
                    current_function,
                    ref_of.pointee(),
                    UseMode::Known(CaptureMode::Reference(ref_of.mutability())),
                );
            }

            TypedExprKind::Deref(deref) => {
                self.visit_operand(current_function, deref.pointee());
            }

            TypedExprKind::Move(mv) => {
                self.visit_expression(
                    current_function,
                    mv.operand(),
                    UseMode::Known(CaptureMode::Value(LoadKind::Move)),
                );
            }

            TypedExprKind::Paren(paren) => {
                self.visit_expression(current_function, paren.expression(), use_mode);
            }

            TypedExprKind::Handle(handle) => {
                self.visit_operands(
                    current_function,
                    [handle.continuation(), handle.value()].into_iter().chain(handle.arms()),
                );
            }

            TypedExprKind::StructInitialization(struct_initialization) => {
                self.visit_operands(
                    current_function,
                    struct_initialization.initializers().iter().map(FieldInitializer::expression),
                );
            }

            TypedExprKind::Variant(variant) => {
                self.visit_operands(current_function, variant.payload());
            }

            TypedExprKind::StatementBlock(statement_block) => {
                self.visit_statements(current_function, statement_block.statements());
                self.visit_operands(current_function, statement_block.tail());
            }

            TypedExprKind::NeverToAny(never_to_any) => {
                self.visit_operand(current_function, never_to_any.operand());
            }

            TypedExprKind::Match(mat) => {
                self.visit_operands(
                    current_function,
                    std::iter::once(mat.scrutinee()).chain(mat.arms().map(|(_, arm)| arm.arm())),
                );
            }

            TypedExprKind::Return(ret) => {
                self.visit_operands(current_function, ret.value());
            }

            TypedExprKind::Panic(_)
            | TypedExprKind::Hole(_)
            | TypedExprKind::Break(_)
            | TypedExprKind::Continue(_) => {}

            TypedExprKind::Errored(errored) => {
                self.visit_errored(current_function, errored);
            }
        }
    }

    fn visit_identifier(
        &mut self,
        current_function: &CurrentFunction<'_>,
        name_binding_id: NameBindingID,
        use_mode: UseMode,
    ) {
        // NOTE: Root function id should not capture any bindings

        if current_function.owns_binding(name_binding_id) {
            return;
        }

        let draft_id = current_function.capture_plan_draft_id.unwrap();
        self.record_use_order(current_function.function_map, draft_id, name_binding_id);
        self.drafts[draft_id].add_use(name_binding_id, use_mode);
    }

    fn visit_errored(&mut self, current_function: &CurrentFunction<'_>, errored: &Errored) {
        for child in errored.children() {
            match child {
                ErroredChild::Expression(expression) => {
                    self.visit_operand(current_function, *expression);
                }
                ErroredChild::Statement(statement) => {
                    self.visit_statement(current_function, statement);
                }
            }
        }
    }

    fn visit_operand(&mut self, current_function: &CurrentFunction<'_>, operand: TypedExprID) {
        let used_ty = current_function.get_expression(operand).ty().clone();
        self.visit_expression(current_function, operand, UseMode::Implicit { used_ty });
    }

    fn visit_operands(
        &mut self,
        current_function: &CurrentFunction<'_>,
        operands: impl IntoIterator<Item = TypedExprID>,
    ) {
        for operand in operands {
            self.visit_operand(current_function, operand);
        }
    }

    fn visit_statement(&mut self, current_function: &CurrentFunction<'_>, statement: &Statement) {
        let expr_id = match statement {
            Statement::Let(l) => l.expression(),
            Statement::Expression(expression_statement) => Some(expression_statement.expression()),
        };

        if let Some(expr_id) = expr_id {
            self.visit_operand(current_function, expr_id);
        }
    }

    fn visit_statements<'s>(
        &mut self,
        current_function: &CurrentFunction<'_>,
        statements: impl IntoIterator<Item = &'s Statement>,
    ) {
        for statement in statements {
            self.visit_statement(current_function, statement);
        }
    }

    fn visit_binary(
        &mut self,
        current_function: &CurrentFunction<'_>,
        binary: &typed_expr::binary::Binary,
    ) {
        match binary.operator() {
            BinaryOp::Assign => {
                self.visit_expression(
                    current_function,
                    binary.left(),
                    UseMode::Known(CaptureMode::Reference(Mutability::Mutable)),
                );
                self.visit_operand(current_function, binary.right());
            }
            BinaryOp::Equal
            | BinaryOp::NotEqual
            | BinaryOp::Less
            | BinaryOp::LessEqual
            | BinaryOp::Greater
            | BinaryOp::GreaterEqual
            | BinaryOp::Plus
            | BinaryOp::Minus
            | BinaryOp::Multiply
            | BinaryOp::Divide
            | BinaryOp::And
            | BinaryOp::Or => {
                self.visit_operands(current_function, [binary.left(), binary.right()]);
            }
        }
    }
}

#[derive(Debug, Default)]
struct Drafts {
    drafts: Arena<FunctionCapturePlanDraft>,
}

impl Drafts {
    /// Records the use in every body it is captured through.
    fn record_use_order(
        &mut self,
        function_map: &TypedFunctionMap,
        draft_id: ID<FunctionCapturePlanDraft>,
        name_binding_id: NameBindingID,
    ) {
        let owner = function_map.get_name_binding(name_binding_id).originating_function_id();
        let mut next = Some(draft_id);

        while let Some(draft_id) = next {
            let draft = &mut self.drafts[draft_id];
            if draft.designated_function_ids.contains(&owner) {
                break;
            }

            if !draft.use_order.contains(&name_binding_id) {
                draft.use_order.push(name_binding_id);
            }
            next = draft.parent_draft;
        }
    }

    fn new_draft(
        &mut self,
        parent_draft: Option<ID<FunctionCapturePlanDraft>>,
        designated_funcction_ids: impl IntoIterator<Item = TypedFunctionID>,
    ) -> ID<FunctionCapturePlanDraft> {
        let draft = self.drafts.insert(FunctionCapturePlanDraft {
            parent_draft,
            captures: FxHashMap::default(),
            use_order: Vec::new(),
            pending_uses: Vec::new(),
            designated_function_ids: designated_funcction_ids.into_iter().collect(),
            child_drafts: Vec::new(),
        });

        if let Some(parent_draft) = parent_draft {
            self.drafts[parent_draft].child_drafts.push(draft);
        }

        draft
    }
}

/// A captured binding and how it is captured.
#[derive(Debug, Clone, Copy)]
pub struct CapturedBinding<'a> {
    id: NameBindingID,
    binding: &'a NameBinding,
    mode: CaptureMode,
}

impl CapturedBinding<'_> {
    #[must_use]
    pub const fn name_binding_id(&self) -> NameBindingID { self.id }

    #[must_use]
    pub const fn binding_ty(&self) -> &Interned<Ty> { self.binding.ty() }

    #[must_use]
    pub const fn mode(&self) -> CaptureMode { self.mode }

    #[must_use]
    pub const fn span(&self) -> RelativeSpan { *self.binding.span() }

    /// Returns the type of the environment field that holds the capture.
    #[must_use]
    pub fn storage_ty(&self, engine: &TrackedEngine) -> Interned<Ty> {
        let ty = self.binding_ty().clone();
        match self.mode {
            CaptureMode::Value(_) => ty,
            CaptureMode::Reference(mutability) => Ty::new_erased_reference(ty, mutability, engine),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, StableHash, Encode, Decode, Identifiable)]
pub struct FunctionCapturePlan {
    /// In the order of their first use.
    captures: Vec<(NameBindingID, CaptureMode)>,
    designated_function_ids: Vec<TypedFunctionID>,
}

pub type FunctionCapturePlanID = ID<FunctionCapturePlan>;

impl FunctionCapturePlan {
    /// Returns the captures in the order of the environment's fields.
    pub fn captures<'a>(
        &'a self,
        function_map: &'a TypedFunctionMap,
    ) -> impl ExactSizeIterator<Item = CapturedBinding<'a>> {
        self.captures.iter().map(|&(id, mode)| CapturedBinding {
            id,
            binding: function_map.get_name_binding(id),
            mode,
        })
    }

    #[must_use]
    pub fn capture_tuple(
        &self,
        function_map: &TypedFunctionMap,
        engine: &TrackedEngine,
    ) -> Interned<Ty> {
        let fields = self
            .captures(function_map)
            .map(|capture| capture.storage_ty(engine))
            .collect::<Vec<_>>();

        Ty::new_tuple(engine.intern_unsized(fields), engine)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, StableHash, Encode, Decode, Default)]
pub struct CapturePlan {
    capture_plans: VecArena<FunctionCapturePlan>,
    capture_plans_by_function_id: FxHashMap<TypedFunctionID, FunctionCapturePlanID>,
}

impl CapturePlan {
    /// Returns the plan of `function_id`, or `None` if it has none, as the root
    /// does. The handlers of one `run ... with` share a plan.
    #[must_use]
    pub fn plan_id(&self, function_id: TypedFunctionID) -> Option<FunctionCapturePlanID> {
        self.capture_plans_by_function_id.get(&function_id).copied()
    }

    #[must_use]
    pub fn plan(&self, function_id: TypedFunctionID) -> &FunctionCapturePlan {
        &self.capture_plans[self.capture_plans_by_function_id[&function_id]]
    }
}

#[derive(Debug)]
pub struct CapturePlanBuilder {
    capture_plans: CapturePlan,

    drafts_to_capture_plan: FxHashMap<ID<FunctionCapturePlanDraft>, FunctionCapturePlanID>,

    drafts: Drafts,
}

impl CapturePlanBuilder {
    #[must_use]
    pub fn new(typed_function_map: &TypedFunctionMap) -> Self {
        let mut drafts = Drafts::default();

        drafts.visit_body(typed_function_map, typed_function_map.root_id(), None);

        Self {
            capture_plans: CapturePlan::default(),
            drafts_to_capture_plan: FxHashMap::default(),
            drafts,
        }
    }

    /// Materializes all drafts available to concrete capture plans, returning
    /// the function ids whose capture plans are now available.
    pub async fn try_materialize(
        &mut self,
        typed_function_map: &TypedFunctionMap,
        copy_oracle: &mut impl CopyOracle,
    ) -> Vec<TypedFunctionID> {
        // refine the captures, may unlock more drafts to materialize
        self.try_copy_refine(copy_oracle).await;

        let mut unlocked_functions = Vec::new();

        let mut works =
            self.drafts.drafts.ids().filter(|x| self.can_materialize(*x)).collect::<Vec<_>>();

        while let Some(draft_id) = works.pop() {
            let mut draft = self.drafts.drafts.remove(draft_id).unwrap();

            // propagate the captures of the child to the parent
            for child_draft_id in std::mem::take(&mut draft.child_drafts) {
                let child_plan_id = self.drafts_to_capture_plan[&child_draft_id];
                draft.merge_child(
                    typed_function_map,
                    &self.capture_plans.capture_plans[child_plan_id],
                );
            }

            let parent_draft_id = draft.parent_draft;
            let plan_id = self.capture_plans.capture_plans.insert(FunctionCapturePlan {
                captures: draft.use_order.into_iter().map(|id| (id, draft.captures[&id])).collect(),
                designated_function_ids: draft.designated_function_ids,
            });
            self.drafts_to_capture_plan.insert(draft_id, plan_id);
            for designated_functino_id in
                self.capture_plans.capture_plans[plan_id].designated_function_ids.iter().copied()
            {
                self.capture_plans
                    .capture_plans_by_function_id
                    .insert(designated_functino_id, plan_id);
                unlocked_functions.push(designated_functino_id);
            }

            // enqueue the parent draft for materialization if it can be
            // materialized
            let Some(parent_draft_id) = parent_draft_id else {
                continue;
            };

            if self.can_materialize(parent_draft_id) {
                works.push(parent_draft_id);
            }
        }

        unlocked_functions
    }

    /// Materializes every remaining draft, treating a type as not `Copy` when
    /// that is undecided.
    pub async fn force_materialize(
        &mut self,
        typed_function_map: &TypedFunctionMap,
        copy_oracle: &mut (impl CopyOracle + Send),
    ) -> Vec<TypedFunctionID> {
        self.try_materialize(typed_function_map, &mut UndecidedIsNotCopy(copy_oracle)).await
    }

    fn can_materialize(&self, draft_id: ID<FunctionCapturePlanDraft>) -> bool {
        if self.drafts_to_capture_plan.contains_key(&draft_id) {
            // already materialized
            return false;
        }

        let draft = &self.drafts.drafts[draft_id];

        // has some use left to refine, so we can't materialize yet
        if !draft.pending_uses.is_empty() {
            return false;
        }

        // all of it children must be materialized
        draft
            .child_drafts
            .iter()
            .all(|&child_id| self.drafts_to_capture_plan.contains_key(&child_id))
    }

    async fn try_copy_refine(&mut self, copy_oracle: &mut impl CopyOracle) {
        for draft in self.drafts.drafts.items_mut() {
            draft.refine_pending_uses(copy_oracle).await;
        }
    }

    /// Returns the plan of `function_id`, or `None` until it is materialized.
    /// The handlers of one `run ... with` share a plan.
    #[must_use]
    pub fn plan_id(&self, function_id: TypedFunctionID) -> Option<FunctionCapturePlanID> {
        self.capture_plans.plan_id(function_id)
    }

    /// Returns the plans materialized so far.
    #[must_use]
    pub const fn plans(&self) -> &CapturePlan { &self.capture_plans }

    #[must_use]
    pub fn capture_plan_of_function_id(
        &self,
        function_id: TypedFunctionID,
    ) -> &FunctionCapturePlan {
        self.capture_plans.plan(function_id)
    }

    /// Returns the plans, all of which must be materialized.
    #[must_use]
    pub fn finish(self) -> CapturePlan {
        assert!(self.drafts.drafts.is_empty(), "every capture plan should be materialized");
        self.capture_plans
    }
}

#[cfg(test)]
mod tests;
