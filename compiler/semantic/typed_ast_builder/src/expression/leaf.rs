use rayc_syntax::expression::Leaf;
use rayc_typed_ast::typed_expr::TypedExprID;

use crate::{bind::Bind, tast_builder::TAstBuilder};

impl Bind<Leaf> for TAstBuilder {
    async fn bind(&mut self, syn: Leaf) -> TypedExprID {
        match syn {
            Leaf::Move(move_expr) => self.bind(move_expr).await,
            Leaf::Coro(coro) => self.bind(coro).await,
            Leaf::StructInitialization(initialization) => self.bind(initialization).await,
            Leaf::DirectCall(call) => self.bind(call).await,
            Leaf::Path(path) => self.bind(path).await,
            Leaf::Literal(literal) => self.bind(literal).await,
            Leaf::Parenthesized(parenthesized) => self.bind(parenthesized).await,
            Leaf::Panic(panic) => self.bind(panic).await,
            Leaf::Hole(hole) => self.bind(hole).await,
        }
    }
}
