use qbice::{Decode, Encode, StableHash};
use rayc_lexical::tree::RelativeSpan;
use rayc_qbice::TrackedEngine;
use rayc_type::subst::{MutSubstitutable, Subst};

use crate::{
    statement::Statement,
    typed_expr::{SubExpr, SubExprs, TypedExprID, errored::ErroredChild},
};

/// A branch of an expression that chooses between several, such as an arm of
/// an `if` or a clause of a `handle`: either one expression, or a block of
/// statements.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
pub enum Arm {
    Expression(TypedExprID),
    Block(Vec<Statement>),
}

impl Arm {
    #[must_use]
    pub const fn expression(&self) -> Option<TypedExprID> {
        match self {
            Self::Expression(expression) => Some(*expression),
            Self::Block(_) => None,
        }
    }

    /// Returns the children of the arm, as they run when the arm does.
    pub(crate) fn sub_exprs(&self) -> impl Iterator<Item = SubExpr> {
        let expression = match self {
            Self::Expression(expression) => Some(*expression),
            Self::Block(_) => None,
        };
        let statements = match self {
            Self::Expression(_) => [].as_slice(),
            Self::Block(statements) => statements.as_slice(),
        };

        expression
            .into_iter()
            .map(SubExpr::unconditional)
            .chain(statements.iter().flat_map(SubExprs::sub_exprs))
    }

    /// Turns the arm into the children an errored expression keeps of it:
    /// its expression, or the statements of its block.
    pub fn into_errored_children(self) -> impl Iterator<Item = ErroredChild> {
        let (expression, statements) = match self {
            Self::Expression(expression) => (Some(expression), Vec::new()),
            Self::Block(statements) => (None, statements),
        };

        expression
            .into_iter()
            .map(ErroredChild::from)
            .chain(statements.into_iter().map(ErroredChild::from))
    }
}

impl MutSubstitutable for Arm {
    async fn apply_mut_subst(&mut self, subst: &Subst, engine: &TrackedEngine) {
        match self {
            Self::Expression(_) => {}
            Self::Block(statements) => {
                for statement in statements {
                    statement.apply_mut_subst(subst, engine).await;
                }
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
pub struct ArmWithSpan {
    arm: Arm,
    span: RelativeSpan,
}

impl ArmWithSpan {
    #[must_use]
    pub const fn new(arm: Arm, span: RelativeSpan) -> Self { Self { arm, span } }

    #[must_use]
    pub const fn arm(&self) -> &Arm { &self.arm }

    #[must_use]
    pub const fn span(&self) -> RelativeSpan { self.span }

    #[must_use]
    pub fn into_arm(self) -> Arm { self.arm }

    #[must_use]
    pub const fn new_expression(arm: TypedExprID, span: RelativeSpan) -> Self {
        Self { arm: Arm::Expression(arm), span }
    }

    #[must_use]
    pub const fn new_block(arm: Vec<Statement>, span: RelativeSpan) -> Self {
        Self { arm: Arm::Block(arm), span }
    }
}

impl MutSubstitutable for ArmWithSpan {
    async fn apply_mut_subst(&mut self, subst: &Subst, engine: &TrackedEngine) {
        self.arm.apply_mut_subst(subst, engine).await;
    }
}
