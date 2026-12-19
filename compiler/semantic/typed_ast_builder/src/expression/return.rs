use rayc_source_file::SourceElement;
use rayc_syntax::expression::Return as ReturnSyntax;
use rayc_type::ty::Ty;
use rayc_typed_ast::typed_expr::{TypedExprID, r#return::Return};

use crate::{
    bind::Bind,
    diagnostic::{Diagnostic, ReturnInsideClosure},
    tast_builder::TAstBuilder,
};

impl Bind<ReturnSyntax> for TAstBuilder {
    async fn bind(&mut self, syn: ReturnSyntax) -> TypedExprID {
        if !self.allows_return() {
            self.push_diagnostic(Diagnostic::ReturnInsideClosure(ReturnInsideClosure::new(
                syn.span(),
            )));

            let value = match syn.expression() {
                Some(expression) => Some(Box::pin(self.bind(expression)).await),
                None => None,
            };
            let ret = value.map_or_else(Return::new_unit, Return::new_with_value);
            return self.insert_expression(ret, syn.span(), Ty::new_never(self.engine()));
        }

        let ret = if let Some(expression) = syn.expression() {
            // A returned value is a coercion site.
            let expression = Box::pin(self.bind(expression)).await;
            let return_type = self.return_type_of_current_function().await;
            let expression = self.coerce(expression, &return_type).await;
            self.push_return_type_constraint(expression).await;

            Return::new_with_value(expression)
        } else {
            self.push_unit_return_type_constraint(syn.span()).await;

            Return::new_unit()
        };

        self.insert_expression(ret, syn.span(), Ty::new_never(self.engine()))
    }
}
