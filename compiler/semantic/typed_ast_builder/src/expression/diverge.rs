use rayc_typed_ast::{
    statement::Statement,
    typed_expr::{SubExprs, TypedExprID, arm::Arm},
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

            let curr_expr = self.get_expression(expr);
            queue.extend(curr_expr.kind().sub_exprs());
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
}
