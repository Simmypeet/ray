use qbice::storage::intern::Interned;
use rayc_arena::{Arena, ID, VecArena};
use rayc_hash::{FxHashMap, FxHashSet};
use rayc_type::{
    capture::{CaptureMode, LoadKind},
    ty::{Mutability, Ty},
};

use crate::{
    name_binding::NameBindingID,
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

#[derive(Debug)]
struct FunctionCapturePlanDraft {
    parent_draft: Option<ID<Self>>,
    captures: FxHashMap<NameBindingID, CaptureMode>,
    child_drafts: Vec<ID<Self>>,
    designated_function_ids: Vec<TypedFunctionID>,

    not_copy_refined: FxHashSet<NameBindingID>,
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
        capture_mode: CaptureMode,
    ) {
        let expr = current_function.get_expression(expression_id);

        #[expect(clippy::match_same_arms)]
        match expr.kind() {
            TypedExprKind::Identifier(identifier) => {
                self.visit_identifier(current_function, identifier.name_binding_id(), capture_mode);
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

                self.new_draft(current_function.capture_plan_draft_id, rw.operation_handlers());
                for handler in rw.operation_handlers() {
                    self.visit_body(current_function.function_map, handler, Some(draft_id));
                }
            }

            TypedExprKind::TupleIndex(tuple_index) => {
                self.visit_expression(current_function, tuple_index.operand(), capture_mode);
            }
            TypedExprKind::FieldAccess(field_access) => {
                self.visit_expression(current_function, field_access.operand(), capture_mode);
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
                self.visit_expression(
                    current_function,
                    w.condition(),
                    CaptureMode::Value(LoadKind::Implicit),
                );
                self.visit_statements(current_function, w.body());
            }

            TypedExprKind::RefOf(ref_of) => {
                self.visit_expression(
                    current_function,
                    ref_of.pointee(),
                    CaptureMode::Reference(ref_of.mutability()),
                );
            }

            TypedExprKind::Deref(deref) => {
                self.visit_operand(current_function, deref.pointee());
            }

            TypedExprKind::Move(mv) => {
                self.visit_expression(
                    current_function,
                    mv.operand(),
                    CaptureMode::Value(LoadKind::Move),
                );
            }

            TypedExprKind::Paren(paren) => {
                self.visit_expression(current_function, paren.expression(), capture_mode);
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
        capture_mode: CaptureMode,
    ) {
        // NOTE: Root function id should not capture any bindings

        if current_function.owns_binding(name_binding_id) {
            return;
        }

        let draft = &mut self.drafts[current_function.capture_plan_draft_id.unwrap()];
        draft
            .captures
            .entry(name_binding_id)
            .and_modify(|mode| *mode = mode.join(capture_mode))
            .or_insert(capture_mode);
        draft.not_copy_refined.insert(name_binding_id);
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

    fn visit_operand(&mut self, current_function: &CurrentFunction<'_>, projection: TypedExprID) {
        self.visit_expression(current_function, projection, CaptureMode::Value(LoadKind::Implicit));
    }

    fn visit_operands(
        &mut self,
        current_function: &CurrentFunction<'_>,
        operands: impl IntoIterator<Item = TypedExprID>,
    ) {
        for operand in operands {
            self.visit_expression(
                current_function,
                operand,
                CaptureMode::Value(LoadKind::Implicit),
            );
        }
    }

    fn visit_statement(&mut self, current_function: &CurrentFunction<'_>, statement: &Statement) {
        let expr_id = match statement {
            Statement::Let(l) => l.expression(),
            Statement::Expression(expression_statement) => Some(expression_statement.expression()),
        };

        if let Some(expr_id) = expr_id {
            self.visit_expression(
                current_function,
                expr_id,
                CaptureMode::Value(LoadKind::Implicit),
            );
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
                    CaptureMode::Reference(Mutability::Mutable),
                );
                self.visit_expression(
                    current_function,
                    binary.right(),
                    CaptureMode::Value(LoadKind::Implicit),
                );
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
    fn materialize_draft(
        &mut self,
        id: ID<FunctionCapturePlanDraft>,
    ) -> (
        FunctionCapturePlan,
        Vec<ID<FunctionCapturePlanDraft>>,
        Option<ID<FunctionCapturePlanDraft>>,
    ) {
        let pop = self.drafts.remove(id).unwrap();

        (
            FunctionCapturePlan {
                captures: pop.captures,
                designated_function_ids: pop.designated_function_ids,
            },
            pop.child_drafts,
            pop.parent_draft,
        )
    }

    fn new_draft(
        &mut self,
        parent_draft: Option<ID<FunctionCapturePlanDraft>>,
        designated_funcction_ids: impl IntoIterator<Item = TypedFunctionID>,
    ) -> ID<FunctionCapturePlanDraft> {
        let draft = self.drafts.insert(FunctionCapturePlanDraft {
            parent_draft,
            captures: FxHashMap::default(),
            not_copy_refined: FxHashSet::default(),
            designated_function_ids: designated_funcction_ids.into_iter().collect(),
            child_drafts: Vec::new(),
        });

        if let Some(parent_draft) = parent_draft {
            self.drafts[parent_draft].child_drafts.push(draft);
        }

        draft
    }
}

#[derive(Debug, Default)]
pub struct FunctionCapturePlan {
    captures: FxHashMap<NameBindingID, CaptureMode>,
    designated_function_ids: Vec<TypedFunctionID>,
}

impl FunctionCapturePlan {
    fn merge_for_child(&mut self, typed_function_map: &TypedFunctionMap, child: &Self) {
        for (name_binding_id, capture_mode) in &child.captures {
            let owning_function_id =
                typed_function_map.get_name_binding(*name_binding_id).originating_function_id();

            if self.designated_function_ids.contains(&owning_function_id) {
                self.captures
                    .entry(*name_binding_id)
                    .and_modify(|mode| *mode = mode.join(*capture_mode))
                    .or_insert(*capture_mode);
            }
        }
    }

    #[must_use]
    pub fn capture_tuple(
        &self,
        function_map: &TypedFunctionMap,
        engine: &rayc_qbice::TrackedEngine,
    ) -> Interned<Ty> {
        let mut capture_types = Vec::new();

        for (&name_binding_id, capture_mode) in &self.captures {
            let ty = function_map.get_name_binding(name_binding_id).ty().clone();
            let ty = match capture_mode {
                CaptureMode::Value(_) => ty,
                CaptureMode::Reference(mutability) => {
                    Ty::new_erased_reference(ty, *mutability, engine)
                }
            };

            capture_types.push(ty);
        }

        Ty::new_tuple(engine.intern_unsized(capture_types), engine)
    }
}

#[derive(Debug, Default)]
pub struct CapturePlan {
    capture_plans: VecArena<FunctionCapturePlan>,
    capture_plans_by_function_id: FxHashMap<TypedFunctionID, ID<FunctionCapturePlan>>,
}

#[derive(Debug)]
pub struct CapturePlanBuilder {
    capture_plans: CapturePlan,

    drafts_to_capture_plan: FxHashMap<ID<FunctionCapturePlanDraft>, ID<FunctionCapturePlan>>,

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
        self.try_copy_refine(typed_function_map, copy_oracle).await;

        let mut unlocked_functions = Vec::new();

        let mut works =
            self.drafts.drafts.ids().filter(|x| self.can_materialize(*x)).collect::<Vec<_>>();

        while let Some(draft_id) = works.pop() {
            let (mut plan, designated_function_ids, parent_draft_id) =
                self.drafts.materialize_draft(draft_id);

            // propagate the captures of the child to the parent
            for child_draft_id in designated_function_ids {
                let child_plan_id = self.drafts_to_capture_plan[&child_draft_id];
                plan.merge_for_child(
                    typed_function_map,
                    &self.capture_plans.capture_plans[child_plan_id],
                );
            }

            let plan_id = self.capture_plans.capture_plans.insert(plan);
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

    fn can_materialize(&self, draft_id: ID<FunctionCapturePlanDraft>) -> bool {
        if self.drafts_to_capture_plan.contains_key(&draft_id) {
            // already materialized
            return false;
        }

        let draft = &self.drafts.drafts[draft_id];

        // has some type left to refine, so we can't materialize yet
        if !draft.not_copy_refined.is_empty() {
            return false;
        }

        // all of it children must be materialized
        draft
            .child_drafts
            .iter()
            .all(|&child_id| self.drafts_to_capture_plan.contains_key(&child_id))
    }

    pub async fn try_copy_refine(
        &mut self,
        typed_function_map: &TypedFunctionMap,
        copy_oracle: &mut impl CopyOracle,
    ) {
        for draft in self.drafts.drafts.items_mut() {
            let mut refined = Vec::new();

            for name_binding_id in draft.not_copy_refined.iter().copied() {
                let name_binding = typed_function_map.get_name_binding(name_binding_id);
                let ty = name_binding.ty();

                let Some(is_copy) = copy_oracle.is_copy(ty).await else {
                    continue;
                };

                refined.push(name_binding_id);
                let capture = draft.captures.get_mut(&name_binding_id).unwrap();

                if is_copy && *capture == CaptureMode::Value(LoadKind::Implicit) {
                    *capture = CaptureMode::Reference(Mutability::Immutable);
                }
            }

            for name_binding_id in refined {
                draft.not_copy_refined.remove(&name_binding_id);
            }
        }
    }

    #[must_use]
    pub fn capture_plan_of_function_id(
        &self,
        function_id: TypedFunctionID,
    ) -> &FunctionCapturePlan {
        let plan_id = self.capture_plans.capture_plans_by_function_id[&function_id];
        &self.capture_plans.capture_plans[plan_id]
    }
}
