use rayc_source_file::SourceElement;
use rayc_syntax::expression::Panic as PanicSyntax;
use rayc_type::ty::Ty;
use rayc_typed_ast::typed_expr::{TypedExprID, TypedExprKind, panic::Panic};

use crate::{
    bind::Bind,
    diagnostic::{Diagnostic, EmbeddedNulString},
    tast_builder::TAstBuilder,
};

impl Bind<PanicSyntax> for TAstBuilder {
    async fn bind(&mut self, syn: PanicSyntax) -> TypedExprID {
        let message = if let Some(message) = syn.message() {
            if message.kind.0.as_bytes().contains(&0) {
                self.push_diagnostic(Diagnostic::EmbeddedNulString(
                    EmbeddedNulString::builder().span(syn.span()).build(),
                ));
                None
            } else {
                Some(message.kind.0)
            }
        } else {
            None
        };

        self.insert_expression(
            TypedExprKind::Panic(Panic::new(message)),
            syn.span(),
            Ty::new_never(self.engine()),
        )
    }
}
