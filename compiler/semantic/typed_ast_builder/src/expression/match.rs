use rayc_syntax::expression::Match as MatchSyntax;
use rayc_typed_ast::typed_expr::TypedExprID;

use crate::{bind::Bind, tast_builder::TAstBuilder};

impl Bind<MatchSyntax> for TAstBuilder {
    async fn bind(&mut self, syn: MatchSyntax) -> TypedExprID { todo!() }
}
