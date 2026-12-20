use qbice::storage::intern::Interned;
use rayc_type::ty::Ty;
use rayc_typed_ast::typed_expr::{SubExpr, SubExprs, TypedExprID};

use crate::tast_builder::TAstBuilder;

impl TAstBuilder {
    async fn diverge(&mut self, expr_id: TypedExprID) -> bool {
        let ty = self.type_of_expression(expr_id);
        let ty = self.force_latest_head(&ty).await;

        ty.is_never()
    }

    pub(crate) async fn expression_diverges(&mut self, expr: TypedExprID) -> bool {
        let mut queue = vec![expr];
        while let Some(curr) = queue.pop() {
            if self.diverge(curr).await {
                return true;
            }

            let curr_expr = self.get_expression(curr);
            queue.extend(
                curr_expr.kind().sub_exprs().filter(|sub| sub.is_unconditional()).map(SubExpr::id),
            );
        }

        false
    }

    /// Returns the type `expr` produces, or `None` if it diverges.
    pub(super) async fn converging_type(&mut self, expr: TypedExprID) -> Option<Interned<Ty>> {
        if self.expression_diverges(expr).await {
            return None;
        }

        Some(self.type_of_expression(expr))
    }
}
