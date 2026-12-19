use rayc_syntax::expression::Expression;
use rayc_typed_ast::typed_expr::TypedExprID;

use crate::{bind::Bind, tast_builder::TAstBuilder};

pub mod binary;
pub mod r#break;
pub mod call;
pub mod closure;
pub mod r#continue;
pub mod coro;
pub mod diverge;
pub mod handle;
pub mod hole;
pub mod identifier;
pub mod if_else;
pub mod leaf;
pub mod literal;
pub mod r#match;
pub mod method_call;
pub mod r#move;
pub mod panic;
pub mod parenthesized;
pub mod path;
pub mod postfix;
pub mod r#return;
pub mod run_with;
pub mod struct_initialization;
pub mod r#unsafe;
pub mod variant;
pub mod while_loop;

impl Bind<Expression> for TAstBuilder {
    async fn bind(&mut self, syn: Expression) -> TypedExprID {
        match syn {
            Expression::RunWith(run_with) => Box::pin(self.bind(run_with)).await,
            Expression::Handle(handle) => Box::pin(self.bind(handle)).await,
            Expression::Closure(closure) => Box::pin(self.bind(closure)).await,
            Expression::IfElse(if_else) => Box::pin(self.bind(if_else)).await,
            Expression::While(while_loop) => Box::pin(self.bind(while_loop)).await,
            Expression::Unsafe(unsafe_expression) => Box::pin(self.bind(unsafe_expression)).await,
            Expression::Binary(binary) => Box::pin(self.bind(binary)).await,
            Expression::Match(ma) => Box::pin(self.bind(ma)).await,
            Expression::Return(ret) => Box::pin(self.bind(ret)).await,
            Expression::Break(brk) => Box::pin(self.bind(brk)).await,
            Expression::Continue(cont) => Box::pin(self.bind(cont)).await,
        }
    }
}
