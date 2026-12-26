use qbice::storage::intern::Interned;
use rayc_hash::{FxHashMap, FxHashSet};
use rayc_type::{
    capture::{CaptureMode, LoadKind},
    ty::{Mutability, Ty},
};

use crate::{
    body_dependency_graph::BodyDependencyGraph,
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
    captures: FxHashMap<NameBindingID, CaptureMode>,
    not_copy_refined: FxHashSet<NameBindingID>,
}

struct CurrentFunction<'x> {
    function_map: &'x TypedFunctionMap,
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

impl FunctionCapturePlanDraft {
    #[expect(clippy::too_many_lines)]
    async fn visit_expression(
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
            TypedExprKind::Closure(_) | TypedExprKind::RunWith(_) => {}

            TypedExprKind::TupleIndex(tuple_index) => {
                self.visit_projection_operand(
                    current_function,
                    tuple_index.operand(),
                    capture_mode,
                )
                .await;
            }
            TypedExprKind::FieldAccess(field_access) => {
                self.visit_projection_operand(
                    current_function,
                    field_access.operand(),
                    capture_mode,
                )
                .await;
            }

            TypedExprKind::Tuple(tuple) => {
                self.visit_operands(current_function, tuple.elements().iter().copied()).await;
            }

            TypedExprKind::Call(call) => {
                self.visit_operands(current_function, call.arguments().iter().copied()).await;
            }

            TypedExprKind::Coro(coro) => {
                self.visit_operands(current_function, coro.arguments().iter().copied()).await;
            }

            TypedExprKind::Binary(binary) => {
                Box::pin(self.visit_binary(current_function, binary)).await;
            }
            TypedExprKind::IfElse(if_else) => {
                self.visit_operands(
                    current_function,
                    if_else
                        .conditional_arms()
                        .flat_map(|x| [x.condition(), x.arm()])
                        .chain(if_else.else_arm()),
                )
                .await;
            }

            TypedExprKind::While(w) => {
                Box::pin(self.visit_expression(
                    current_function,
                    w.condition(),
                    CaptureMode::Value(LoadKind::Implicit),
                ))
                .await;
                self.visit_statements(current_function, w.body()).await;
            }

            TypedExprKind::RefOf(ref_of) => {
                Box::pin(self.visit_expression(
                    current_function,
                    ref_of.pointee(),
                    CaptureMode::Reference(ref_of.mutability()),
                ))
                .await;
            }

            TypedExprKind::Deref(deref) => {
                self.visit_operand(current_function, deref.pointee()).await;
            }

            TypedExprKind::Move(mv) => {
                Box::pin(self.visit_expression(
                    current_function,
                    mv.operand(),
                    CaptureMode::Value(LoadKind::Move),
                ))
                .await;
            }

            TypedExprKind::Paren(paren) => {
                self.visit_projection_operand(current_function, paren.expression(), capture_mode)
                    .await;
            }

            TypedExprKind::Handle(handle) => {
                self.visit_operands(
                    current_function,
                    [handle.continuation(), handle.value()].into_iter().chain(handle.arms()),
                )
                .await;
            }

            TypedExprKind::StructInitialization(struct_initialization) => {
                self.visit_operands(
                    current_function,
                    struct_initialization.initializers().iter().map(FieldInitializer::expression),
                )
                .await;
            }

            TypedExprKind::Variant(variant) => {
                self.visit_operands(current_function, variant.payload()).await;
            }

            TypedExprKind::StatementBlock(statement_block) => {
                self.visit_statements(current_function, statement_block.statements()).await;
                self.visit_operands(current_function, statement_block.tail()).await;
            }

            TypedExprKind::NeverToAny(never_to_any) => {
                self.visit_operand(current_function, never_to_any.operand()).await;
            }

            TypedExprKind::Match(mat) => {
                self.visit_operands(
                    current_function,
                    std::iter::once(mat.scrutinee()).chain(mat.arms().map(|(_, arm)| arm.arm())),
                )
                .await;
            }

            TypedExprKind::Return(ret) => {
                self.visit_operands(current_function, ret.value()).await;
            }

            TypedExprKind::Panic(_)
            | TypedExprKind::Hole(_)
            | TypedExprKind::Break(_)
            | TypedExprKind::Continue(_) => {}

            TypedExprKind::Errored(errored) => {
                Box::pin(self.visit_errored(current_function, errored)).await;
            }
        }
    }

    fn visit_identifier(
        &mut self,
        current_function: &CurrentFunction<'_>,
        name_binding_id: NameBindingID,
        capture_mode: CaptureMode,
    ) {
        if current_function.owns_binding(name_binding_id) {
            return;
        }

        self.captures
            .entry(name_binding_id)
            .and_modify(|mode| *mode = mode.join(capture_mode))
            .or_insert(capture_mode);
        self.not_copy_refined.insert(name_binding_id);
    }

    async fn visit_errored(&mut self, current_function: &CurrentFunction<'_>, errored: &Errored) {
        for child in errored.children() {
            match child {
                ErroredChild::Expression(expression) => {
                    self.visit_operand(current_function, *expression).await;
                }
                ErroredChild::Statement(statement) => {
                    self.visit_statement(current_function, statement).await;
                }
            }
        }
    }

    async fn visit_projection_operand(
        &mut self,
        current_function: &CurrentFunction<'_>,
        projection: TypedExprID,
        capture_mode: CaptureMode,
    ) {
        Box::pin(self.visit_expression(current_function, projection, capture_mode)).await;
    }

    async fn visit_operand(
        &mut self,
        current_function: &CurrentFunction<'_>,
        projection: TypedExprID,
    ) {
        Box::pin(self.visit_expression(
            current_function,
            projection,
            CaptureMode::Value(LoadKind::Implicit),
        ))
        .await;
    }

    async fn visit_operands(
        &mut self,
        current_function: &CurrentFunction<'_>,
        operands: impl IntoIterator<Item = TypedExprID>,
    ) {
        Box::pin(async move {
            for operand in operands {
                self.visit_expression(
                    current_function,
                    operand,
                    CaptureMode::Value(LoadKind::Implicit),
                )
                .await;
            }
        })
        .await;
    }

    async fn visit_statement(
        &mut self,
        current_function: &CurrentFunction<'_>,
        statement: &Statement,
    ) {
        let expr_id = match statement {
            Statement::Let(l) => l.expression(),
            Statement::Expression(expression_statement) => Some(expression_statement.expression()),
        };

        if let Some(expr_id) = expr_id {
            self.visit_expression(
                current_function,
                expr_id,
                CaptureMode::Value(LoadKind::Implicit),
            )
            .await;
        }
    }

    async fn visit_statements<'s>(
        &mut self,
        current_function: &CurrentFunction<'_>,
        statements: impl IntoIterator<Item = &'s Statement>,
    ) {
        Box::pin(async move {
            for statement in statements {
                self.visit_statement(current_function, statement).await;
            }
        })
        .await;
    }

    async fn visit_binary(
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
                )
                .await;
                self.visit_expression(
                    current_function,
                    binary.right(),
                    CaptureMode::Value(LoadKind::Implicit),
                )
                .await;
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
                self.visit_operands(current_function, [binary.left(), binary.right()]).await;
            }
        }
    }
}

#[derive(Debug)]
pub struct CapturePlanBuilder {
    dependency_graph: BodyDependencyGraph,

    drafts_by_function_id: FxHashMap<TypedFunctionID, FunctionCapturePlanDraft>,
}

impl CapturePlanBuilder {
    #[must_use]
    pub async fn new(typed_function_map: &TypedFunctionMap) -> Self {
        let dependency_graph = BodyDependencyGraph::new(typed_function_map);

        for (id, func) in typed_function_map.functions() {
            let mut draft = FunctionCapturePlanDraft {
                captures: FxHashMap::default(),
                not_copy_refined: FxHashSet::default(),
            };
            let current_function =
                CurrentFunction { function_map: typed_function_map, function_id: id };

            draft.visit_statements(&current_function, func.statements()).await;
        }

        Self { dependency_graph, drafts_by_function_id: FxHashMap::default() }
    }

    pub async fn try_copy_refine(
        &mut self,
        typed_function_map: &TypedFunctionMap,
        copy_oracle: &mut impl CopyOracle,
    ) {
        for draft in self.drafts_by_function_id.values_mut() {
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
}
