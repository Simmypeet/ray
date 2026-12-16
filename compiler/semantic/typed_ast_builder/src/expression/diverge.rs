use qbice::storage::intern::Interned;
use rayc_type::ty::Ty;
use rayc_typed_ast::{
    statement::Statement,
    typed_expr::{SubExpr, SubExprs, TypedExprID, arm::Arm},
};

use crate::tast_builder::TAstBuilder;

impl TAstBuilder {
    async fn diverge(&mut self, expr_id: TypedExprID) -> bool {
        let ty = self.type_of_expression(expr_id);
        let ty = self.force_latest_head(&ty).await;

        ty.is_never()
    }

    async fn expression_diverges(&mut self, expr: TypedExprID) -> bool {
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

    async fn statement_diverges(&mut self, statment: &Statement) -> bool {
        match statment {
            Statement::Let(l) => match l.expression() {
                Some(expr) => self.expression_diverges(expr).await,
                None => false,
            },
            Statement::Return(_) | Statement::Break(_) | Statement::Continue(_) => true,
            Statement::Expression(expression) => {
                self.expression_diverges(expression.expression()).await
            }
        }
    }

    pub(super) async fn arm_diverges(&mut self, arm: &Arm) -> bool {
        match arm {
            Arm::Expression(expr) => self.expression_diverges(*expr).await,
            Arm::Block(block) => {
                for statement in block {
                    if self.statement_diverges(statement).await {
                        return true;
                    }
                }

                false
            }
        }
    }

    /// Returns the type `arm` produces, or `None` if it diverges.
    pub(super) async fn converging_arm_type(&mut self, arm: &Arm) -> Option<Interned<Ty>> {
        if self.arm_diverges(arm).await {
            return None;
        }

        match arm {
            Arm::Expression(id) => Some(self.type_of_expression(*id)),
            Arm::Block(_) => Some(Ty::new_unit(self.engine())),
        }
    }
}
