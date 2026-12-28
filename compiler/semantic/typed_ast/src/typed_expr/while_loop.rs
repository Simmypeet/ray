use qbice::{Decode, Encode, StableHash};
use rayc_qbice::TrackedEngine;
use rayc_type::subst::{MutSubstitutable, Subst};

use crate::{
    is_solved::IsSolved,
    statement::Statement,
    typed_expr::{SubExpr, SubExprs, TypedExprID},
};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
pub struct While {
    condition: TypedExprID,
    body: Vec<Statement>,
}

impl While {
    #[must_use]
    pub const fn new(condition: TypedExprID, body: Vec<Statement>) -> Self {
        Self { condition, body }
    }

    #[must_use]
    pub const fn condition(&self) -> TypedExprID { self.condition }

    pub fn body(&self) -> impl Iterator<Item = &Statement> { self.body.iter() }
}

impl MutSubstitutable for While {
    async fn apply_mut_subst(&mut self, subst: &Subst, engine: &TrackedEngine) {
        for statement in &mut self.body {
            statement.apply_mut_subst(subst, engine).await;
        }
    }
}

impl IsSolved for While {
    fn is_solved(&self) -> bool { self.body.iter().all(IsSolved::is_solved) }
}

impl SubExprs for While {
    fn sub_exprs(&self) -> impl Iterator<Item = SubExpr> {
        std::iter::once(SubExpr::unconditional(self.condition))
            .chain(self.body.iter().flat_map(SubExprs::sub_exprs).map(SubExpr::into_conditional))
    }
}
