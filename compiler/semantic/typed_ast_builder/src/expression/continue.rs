use rayc_source_file::SourceElement;
use rayc_syntax::expression::Continue as ContinueSyntax;
use rayc_type::ty::Ty;
use rayc_typed_ast::typed_expr::{TypedExprID, r#continue::Continue};

use crate::{
    bind::Bind,
    diagnostic::{ContinueOutsideLoop, Diagnostic},
    tast_builder::TAstBuilder,
};

impl Bind<ContinueSyntax> for TAstBuilder {
    async fn bind(&mut self, syn: ContinueSyntax) -> TypedExprID {
        let span = syn.span();
        if !self.is_inside_loop() {
            self.push_diagnostic(Diagnostic::ContinueOutsideLoop(ContinueOutsideLoop::new(span)));
        }

        self.insert_expression(Continue, span, Ty::new_never(self.engine()))
    }
}
