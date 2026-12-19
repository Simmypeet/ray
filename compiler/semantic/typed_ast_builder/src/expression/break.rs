use rayc_source_file::SourceElement;
use rayc_syntax::expression::Break as BreakSyntax;
use rayc_type::ty::Ty;
use rayc_typed_ast::typed_expr::{TypedExprID, r#break::Break};

use crate::{
    bind::Bind,
    diagnostic::{BreakOutsideLoop, Diagnostic},
    tast_builder::TAstBuilder,
};

impl Bind<BreakSyntax> for TAstBuilder {
    async fn bind(&mut self, syn: BreakSyntax) -> TypedExprID {
        let span = syn.span();
        if !self.is_inside_loop() {
            self.push_diagnostic(Diagnostic::BreakOutsideLoop(BreakOutsideLoop::new(span)));
        }

        self.insert_expression(Break, span, Ty::new_never(self.engine()))
    }
}
