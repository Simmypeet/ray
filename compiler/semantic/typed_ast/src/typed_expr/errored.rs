use qbice::{Decode, Encode, StableHash};
use rayc_qbice::TrackedEngine;
use rayc_type::subst::{MutSubstitutable, Subst};

use crate::{
    is_solved::IsSolved,
    statement::Statement,
    typed_expr::{SubExpr, SubExprs, TypedExprID},
};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
pub enum ErroredChild {
    Expression(TypedExprID),
    Statement(Statement),
}

impl From<TypedExprID> for ErroredChild {
    fn from(expression: TypedExprID) -> Self { Self::Expression(expression) }
}

impl From<Statement> for ErroredChild {
    fn from(statement: Statement) -> Self { Self::Statement(statement) }
}

impl ErroredChild {
    fn sub_exprs(&self) -> impl Iterator<Item = SubExpr> {
        let expression = match self {
            Self::Expression(expression) => Some(*expression),
            Self::Statement(_) => None,
        };
        let statement = match self {
            Self::Expression(_) => None,
            Self::Statement(statement) => Some(statement),
        };

        expression
            .into_iter()
            .map(SubExpr::unconditional)
            .chain(statement.into_iter().flat_map(SubExprs::sub_exprs))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
pub struct Errored {
    children: Vec<ErroredChild>,
}

impl Errored {
    #[must_use]
    pub const fn new_empty() -> Self { Self { children: Vec::new() } }

    #[must_use]
    pub const fn new(children: Vec<ErroredChild>) -> Self { Self { children } }

    #[must_use]
    pub fn children(&self) -> &[ErroredChild] { &self.children }
}

impl MutSubstitutable for Errored {
    async fn apply_mut_subst(&mut self, subst: &Subst, engine: &TrackedEngine) {
        for child in &mut self.children {
            match child {
                ErroredChild::Expression(_) => {}
                ErroredChild::Statement(statement) => {
                    statement.apply_mut_subst(subst, engine).await;
                }
            }
        }
    }
}

impl IsSolved for Errored {
    fn is_solved(&self) -> bool {
        self.children.iter().all(|child| match child {
            ErroredChild::Expression(_) => true,
            ErroredChild::Statement(statement) => statement.is_solved(),
        })
    }
}

impl SubExprs for Errored {
    fn sub_exprs(&self) -> impl Iterator<Item = SubExpr> {
        // the children of an errored expression never run
        self.children.iter().flat_map(ErroredChild::sub_exprs).map(SubExpr::into_conditional)
    }
}
