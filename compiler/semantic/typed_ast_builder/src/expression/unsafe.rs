use rayc_source_file::SourceElement;
use rayc_syntax::expression::{Arm as ArmSyntax, Unsafe as UnsafeSyntax};
use rayc_typed_ast::typed_expr::TypedExprID;

use crate::tast_builder::{Position, StatementBlockKind, TAstBuilder};

impl TAstBuilder {
    pub(crate) async fn bind_unsafe(
        &mut self,
        syn: UnsafeSyntax,
        position: Position,
    ) -> TypedExprID {
        let Some(arm) = syn.arm() else {
            return self.push_error_expression(syn.span());
        };

        self.enter_unsafe();
        let expression = match arm {
            ArmSyntax::Expression(expression_arm) => {
                if let Some(expression) = expression_arm.expression() {
                    Box::pin(self.bind_in_position(expression, position)).await
                } else {
                    self.push_error_expression(syn.span())
                }
            }
            ArmSyntax::Block(block) => {
                self.enter_block_scope(StatementBlockKind::Plain, block.span());
                let body = self.bind_block_statements(&block, position).await;
                self.exit_block_scope();

                self.bind_bound_block(body, syn.span())
            }
        };
        self.exit_unsafe();

        expression
    }
}
