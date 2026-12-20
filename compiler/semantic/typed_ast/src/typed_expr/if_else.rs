use qbice::{Decode, Encode, StableHash};

use crate::typed_expr::{SubExpr, SubExprs, TypedExprID};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
pub struct ConditionalArm {
    condition: TypedExprID,
    arm: TypedExprID,
}

impl ConditionalArm {
    #[must_use]
    pub const fn new(condition: TypedExprID, arm: TypedExprID) -> Self { Self { condition, arm } }

    #[must_use]
    pub const fn condition(&self) -> TypedExprID { self.condition }

    #[must_use]
    pub const fn arm(&self) -> TypedExprID { self.arm }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
pub struct IfElse {
    conditional_arms: Vec<ConditionalArm>,
    else_arm: Option<TypedExprID>,
}

impl IfElse {
    #[must_use]
    pub const fn new(conditional_arms: Vec<ConditionalArm>, else_arm: Option<TypedExprID>) -> Self {
        Self { conditional_arms, else_arm }
    }

    pub fn conditional_arms(&self) -> impl Iterator<Item = &ConditionalArm> {
        self.conditional_arms.iter()
    }

    #[must_use]
    pub const fn else_arm(&self) -> Option<TypedExprID> { self.else_arm }

    /// Returns every arm in source order, the `else` arm last.
    pub fn arms(&self) -> impl Iterator<Item = TypedExprID> {
        self.conditional_arms.iter().map(ConditionalArm::arm).chain(self.else_arm)
    }
}

impl SubExprs for IfElse {
    fn sub_exprs(&self) -> impl Iterator<Item = SubExpr> {
        // only the first condition is sure to run
        let conditions = self.conditional_arms.iter().enumerate().map(|(index, arm)| {
            if index == 0 {
                SubExpr::unconditional(arm.condition)
            } else {
                SubExpr::conditional(arm.condition)
            }
        });

        conditions.chain(self.arms().map(SubExpr::conditional))
    }
}
