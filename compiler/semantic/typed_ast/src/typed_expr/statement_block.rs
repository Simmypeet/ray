use qbice::{Decode, Encode, StableHash};
use rayc_qbice::TrackedEngine;
use rayc_type::subst::{MutSubstitutable, Subst};

use crate::{
    is_solved::IsSolved,
    statement::Statement,
    typed_expr::{SubExpr, SubExprs, TypedExprID},
};

/// A lexical block of statements used as an expression, such as the block of
/// `unsafe:`. Its value is its tail expression, or unit without one.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
pub struct StatementBlock {
    statements: Vec<Statement>,
    tail: Option<TypedExprID>,
}

impl StatementBlock {
    #[must_use]
    pub const fn new(statements: Vec<Statement>, tail: Option<TypedExprID>) -> Self {
        Self { statements, tail }
    }

    pub fn statements(&self) -> impl Iterator<Item = &Statement> { self.statements.iter() }

    #[must_use]
    pub const fn tail(&self) -> Option<TypedExprID> { self.tail }
}

impl MutSubstitutable for StatementBlock {
    async fn apply_mut_subst(&mut self, subst: &Subst, engine: &TrackedEngine) {
        for statement in &mut self.statements {
            statement.apply_mut_subst(subst, engine).await;
        }
    }
}

impl IsSolved for StatementBlock {
    fn is_solved(&self) -> bool { self.statements.iter().all(IsSolved::is_solved) }
}

impl SubExprs for StatementBlock {
    fn sub_exprs(&self) -> impl Iterator<Item = SubExpr> {
        self.statements
            .iter()
            .flat_map(SubExprs::sub_exprs)
            .chain(self.tail.into_iter().map(SubExpr::unconditional))
    }
}
