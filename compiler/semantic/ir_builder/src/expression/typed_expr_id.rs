use rayc_ir::cfg::Terminator;
use rayc_typed_ast::typed_expr::{TypedExprID, TypedExprKind};

use crate::{
    builder::BodyBuilder,
    context::LoweringContext,
    expression::{Lower, LoweredExpression},
};

/// An expression with its ID, which only [`BodyBuilder::lower_by_id`] creates,
/// so that every expression is lowered through it.
#[derive(Debug, Clone, Copy)]
pub struct TypedExprWithID<E> {
    node: E,
    id: TypedExprID,
}

impl<E> TypedExprWithID<E> {
    const fn new(node: E, id: TypedExprID) -> Self { Self { node, id } }

    pub const fn id(&self) -> TypedExprID { self.id }

    pub const fn node(&self) -> E
    where
        E: Copy,
    {
        self.node
    }
}

impl BodyBuilder<'_> {
    /// Every expression is lowered through here, which boxes the recursion
    /// and leaves dead code after an expression of type `!`.
    pub async fn lower_by_id(
        &mut self,
        context: &LoweringContext<'_>,
        expression_id: TypedExprID,
    ) -> LoweredExpression {
        let lowered = Box::pin(self.lower_expression_kind(context, expression_id)).await;

        // control never continues past a value of type `!`
        let expression = context.expression(expression_id);
        if !expression.ty().is_never() {
            return lowered;
        }

        let unreachable =
            self.diverge(Terminator::Unreachable, expression.span(), expression.ty().clone());
        match lowered {
            LoweredExpression::LValue(address) => LoweredExpression::LValue(address),
            LoweredExpression::RValue(_) => LoweredExpression::RValue(unreachable),
        }
    }

    #[expect(clippy::cognitive_complexity, reason = "one arm per expression kind")]
    async fn lower_expression_kind(
        &mut self,
        context: &LoweringContext<'_>,
        expression_id: TypedExprID,
    ) -> LoweredExpression {
        let expression = context.expression(expression_id);
        match expression.kind() {
            TypedExprKind::Identifier(identifier) => {
                self.lower(context, TypedExprWithID::new(identifier, expression_id)).await
            }
            TypedExprKind::Literal(literal) => {
                self.lower(context, TypedExprWithID::new(literal, expression_id)).await
            }
            TypedExprKind::TupleIndex(tuple_index) => {
                self.lower(context, TypedExprWithID::new(tuple_index, expression_id)).await
            }
            TypedExprKind::FieldAccess(field) => {
                self.lower(context, TypedExprWithID::new(field, expression_id)).await
            }
            TypedExprKind::Tuple(tuple) => {
                self.lower(context, TypedExprWithID::new(tuple, expression_id)).await
            }
            TypedExprKind::Call(call) => {
                self.lower(context, TypedExprWithID::new(call, expression_id)).await
            }
            TypedExprKind::Closure(closure) => {
                self.lower(context, TypedExprWithID::new(closure, expression_id)).await
            }
            TypedExprKind::Coro(coro) => {
                self.lower(context, TypedExprWithID::new(coro, expression_id)).await
            }
            TypedExprKind::Binary(binary) => {
                self.lower(context, TypedExprWithID::new(binary, expression_id)).await
            }
            TypedExprKind::IfElse(if_else) => {
                self.lower(context, TypedExprWithID::new(if_else, expression_id)).await
            }
            TypedExprKind::While(while_loop) => {
                self.lower(context, TypedExprWithID::new(while_loop, expression_id)).await
            }
            TypedExprKind::StatementBlock(block) => {
                self.lower(context, TypedExprWithID::new(block, expression_id)).await
            }
            TypedExprKind::RefOf(reference) => {
                self.lower(context, TypedExprWithID::new(reference, expression_id)).await
            }
            TypedExprKind::Deref(deref) => {
                self.lower(context, TypedExprWithID::new(deref, expression_id)).await
            }
            TypedExprKind::Move(move_expr) => {
                self.lower(context, TypedExprWithID::new(move_expr, expression_id)).await
            }
            TypedExprKind::Paren(paren) => {
                self.lower(context, TypedExprWithID::new(paren, expression_id)).await
            }
            TypedExprKind::RunWith(run_with) => {
                self.lower(context, TypedExprWithID::new(run_with, expression_id)).await
            }
            TypedExprKind::Handle(handle) => {
                self.lower(context, TypedExprWithID::new(handle, expression_id)).await
            }
            TypedExprKind::StructInitialization(st) => {
                self.lower(context, TypedExprWithID::new(st, expression_id)).await
            }
            TypedExprKind::Variant(variant) => {
                self.lower(context, TypedExprWithID::new(variant, expression_id)).await
            }
            TypedExprKind::Panic(panic) => {
                self.lower(context, TypedExprWithID::new(panic, expression_id)).await
            }
            TypedExprKind::NeverToAny(coercion) => {
                self.lower(context, TypedExprWithID::new(coercion, expression_id)).await
            }
            TypedExprKind::Hole(hole) => {
                self.lower(context, TypedExprWithID::new(hole, expression_id)).await
            }
            TypedExprKind::Match(r#match) => {
                self.lower(context, TypedExprWithID::new(r#match, expression_id)).await
            }
            TypedExprKind::Return(ret) => {
                self.lower(context, TypedExprWithID::new(ret, expression_id)).await
            }
            TypedExprKind::Break(brk) => {
                self.lower(context, TypedExprWithID::new(brk, expression_id)).await
            }
            TypedExprKind::Continue(cont) => {
                self.lower(context, TypedExprWithID::new(cont, expression_id)).await
            }
            TypedExprKind::Errored(errored) => {
                self.lower(context, TypedExprWithID::new(errored, expression_id)).await
            }
        }
    }
}
