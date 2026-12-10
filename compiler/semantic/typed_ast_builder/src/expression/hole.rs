use rayc_source_file::SourceElement;
use rayc_syntax::expression::Hole as HoleSyntax;
use rayc_typed_ast::typed_expr::{TypedExprID, TypedExprKind, hole::Hole};

use crate::{bind::Bind, tast_builder::TAstBuilder};

impl Bind<HoleSyntax> for TAstBuilder {
    async fn bind(&mut self, syn: HoleSyntax) -> TypedExprID {
        let Some(name) = syn.name() else {
            return self.push_syntax_error_expression(syn.span());
        };

        let ty = self.new_type_inference();
        self.insert_expression(TypedExprKind::Hole(Hole::new(name.kind.0)), syn.span(), ty)
    }
}
