use rayc_source_file::SourceElement;
use rayc_syntax::expression::While as WhileSyntax;
use rayc_type::ty::{Primitive, Ty};
use rayc_typed_ast::typed_expr::{TypedExprID, while_loop::While};

use crate::{
    bind::Bind,
    tast_builder::{StatementBlockKind, TAstBuilder},
};

impl Bind<WhileSyntax> for TAstBuilder {
    async fn bind(&mut self, syn: WhileSyntax) -> TypedExprID {
        // Bind the condition outside the body's lexical scope.
        let Some(condition) = syn.condition() else {
            return self.push_error_expression(syn.span());
        };
        let condition = Box::pin(self.bind(condition)).await;
        let bool_ty = Ty::new_primitive(Primitive::Bool, self.engine());
        self.push_while_condition_constraint(&bool_ty, condition).await;

        // A while body is a nested statement scope in which break and continue
        // are valid.
        let block = syn.block();
        self.enter_block_scope(
            StatementBlockKind::LoopBody,
            block.as_ref().map_or_else(|| syn.span(), SourceElement::span),
        );
        let mut body = Vec::new();
        if let Some(block) = block {
            for statement in block.statements().filter_map(rayc_syntax::Passable::into_option) {
                body.push(Box::pin(self.bind_statement(&statement)).await);
            }
        }
        self.exit_block_scope();

        self.insert_expression(While::new(condition, body), syn.span(), Ty::new_unit(self.engine()))
    }
}
