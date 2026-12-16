use qbice::{Decode, Encode, StableHash};
use rayc_qbice::TrackedEngine;
use rayc_type::subst::{MutSubstitutable, Subst};

use crate::typed_expr::{SubExpr, SubExprs, TypedExprID, arm::Arm};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
pub struct ConditionalArm {
    condition: TypedExprID,
    arm: Arm,
}

impl ConditionalArm {
    #[must_use]
    pub const fn new(condition: TypedExprID, arm: Arm) -> Self { Self { condition, arm } }

    #[must_use]
    pub const fn condition(&self) -> TypedExprID { self.condition }

    #[must_use]
    pub const fn arm(&self) -> &Arm { &self.arm }

    #[must_use]
    pub fn into_arm(self) -> Arm { self.arm }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
pub struct IfElse {
    conditional_arms: Vec<ConditionalArm>,
    else_arm: Option<Arm>,
}

impl IfElse {
    #[must_use]
    pub const fn new(conditional_arms: Vec<ConditionalArm>, else_arm: Option<Arm>) -> Self {
        Self { conditional_arms, else_arm }
    }

    pub fn conditional_arms(&self) -> impl Iterator<Item = &ConditionalArm> {
        self.conditional_arms.iter()
    }

    #[must_use]
    pub const fn else_arm(&self) -> Option<&Arm> { self.else_arm.as_ref() }

    /// Returns every arm in source order, the `else` arm last.
    pub fn arms(&self) -> impl Iterator<Item = &Arm> {
        self.conditional_arms.iter().map(ConditionalArm::arm).chain(self.else_arm.iter())
    }
}

impl MutSubstitutable for IfElse {
    async fn apply_mut_subst(&mut self, subst: &Subst, engine: &TrackedEngine) {
        for conditional_arm in &mut self.conditional_arms {
            conditional_arm.arm.apply_mut_subst(subst, engine).await;
        }
        if let Some(else_arm) = &mut self.else_arm {
            else_arm.apply_mut_subst(subst, engine).await;
        }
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
        let arms = self.arms().flat_map(Arm::sub_exprs).map(SubExpr::into_conditional);

        conditions.chain(arms)
    }
}
