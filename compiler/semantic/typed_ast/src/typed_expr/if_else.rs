use qbice::{Decode, Encode, StableHash};
use rayc_lexical::tree::RelativeSpan;
use rayc_qbice::TrackedEngine;
use rayc_type::subst::{MutSubstitutable, Subst};

use crate::typed_expr::{
    SubExpr, SubExprs, TypedExprID,
    arm::{Arm, ArmWithSpan},
};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
pub struct ConditionalArm {
    condition: TypedExprID,
    arm: ArmWithSpan,
}

impl ConditionalArm {
    #[must_use]
    pub const fn new(condition: TypedExprID, arm: ArmWithSpan) -> Self { Self { condition, arm } }

    #[must_use]
    pub const fn condition(&self) -> TypedExprID { self.condition }

    #[must_use]
    pub const fn arm(&self) -> &Arm { self.arm.arm() }

    #[must_use]
    pub fn into_arm(self) -> Arm { self.arm.into_arm() }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
pub struct IfElse {
    conditional_arms: Vec<ConditionalArm>,
    else_arm: Option<ArmWithSpan>,
}

impl IfElse {
    #[must_use]
    pub const fn new(conditional_arms: Vec<ConditionalArm>, else_arm: Option<ArmWithSpan>) -> Self {
        Self { conditional_arms, else_arm }
    }

    pub fn conditional_arms(&self) -> impl Iterator<Item = &ConditionalArm> {
        self.conditional_arms.iter()
    }

    #[must_use]
    pub fn else_arm(&self) -> Option<&Arm> { self.else_arm.as_ref().map(ArmWithSpan::arm) }

    /// Returns every arm in source order, the `else` arm last.
    pub fn arms(&self) -> impl Iterator<Item = &Arm> { self.spanned_arms().map(|(arm, _)| arm) }

    /// Returns every arm with where it is written, the `else` arm last.
    pub fn spanned_arms(&self) -> impl Iterator<Item = (&Arm, RelativeSpan)> {
        self.conditional_arms
            .iter()
            .map(|conditional| &conditional.arm)
            .chain(self.else_arm.iter())
            .map(|arm| (arm.arm(), arm.span()))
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
