use qbice::{Decode, Encode, StableHash};
use rayc_arena::{ID, VecArena};
use rayc_hash::FxHashMap;
use rayc_lexical::tree::RelativeSpan;
use rayc_qbice::TrackedEngine;
use rayc_symbol::GlobalSymbolID;
use rayc_type::subst::{MutSubstitutable, Subst};

use crate::{
    name_binding::{NameBindingGroupID, PatternProjection},
    typed_expr::{SubExpr, SubExprs, TypedExprID, arm::Arm},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
pub struct VariantCheck {
    variant_id: GlobalSymbolID,
}

impl VariantCheck {
    #[must_use]
    pub const fn variant_id(&self) -> GlobalSymbolID { self.variant_id }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
pub enum CheckKind {
    Variant(VariantCheck),
}

impl CheckKind {
    #[must_use]
    pub const fn new_variant_check(variant_id: GlobalSymbolID) -> Self {
        Self::Variant(VariantCheck { variant_id })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
pub struct Check {
    kind: CheckKind,
    projections: Vec<PatternProjection>,
    pattern_span: RelativeSpan,
}

impl Check {
    #[must_use]
    pub const fn new_variant_check(
        variant_id: GlobalSymbolID,
        projections: Vec<PatternProjection>,
        pattern_span: RelativeSpan,
    ) -> Self {
        Self { kind: CheckKind::Variant(VariantCheck { variant_id }), projections, pattern_span }
    }

    #[must_use]
    pub const fn pattern_span(&self) -> RelativeSpan { self.pattern_span }

    #[must_use]
    pub fn projections(&self) -> &[PatternProjection] { &self.projections }

    #[must_use]
    pub const fn kind(&self) -> &CheckKind { &self.kind }
}

#[derive(Debug, Clone, PartialEq, Eq, StableHash, Encode, Decode)]
pub struct VariantSwitch {
    projections: Vec<PatternProjection>,
    cases: FxHashMap<GlobalSymbolID, DecisionTree>,
    otherwise: Option<Box<DecisionTree>>,
}

impl VariantSwitch {
    #[must_use]
    pub const fn new(
        projections: Vec<PatternProjection>,
        cases: FxHashMap<GlobalSymbolID, DecisionTree>,
        otherwise: Option<Box<DecisionTree>>,
    ) -> Self {
        Self { projections, cases, otherwise }
    }

    #[must_use]
    pub fn projections(&self) -> &[PatternProjection] { &self.projections }

    #[must_use]
    pub fn cases(&self) -> impl ExactSizeIterator<Item = (GlobalSymbolID, &DecisionTree)> {
        self.cases.iter().map(|(id, tree)| (*id, tree))
    }

    #[must_use]
    pub fn otherwise(&self) -> Option<&DecisionTree> { self.otherwise.as_deref() }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
pub struct MatchArm {
    arm: Arm,
    span: RelativeSpan,
    name_binding_group_id: NameBindingGroupID,
}

impl MatchArm {
    #[must_use]
    pub const fn new(
        arm: Arm,
        span: RelativeSpan,
        name_binding_group_id: NameBindingGroupID,
    ) -> Self {
        Self { arm, span, name_binding_group_id }
    }

    #[must_use]
    pub const fn arm(&self) -> &Arm { &self.arm }

    #[must_use]
    pub const fn span(&self) -> RelativeSpan { self.span }

    #[must_use]
    pub const fn name_binding_group_id(&self) -> NameBindingGroupID { self.name_binding_group_id }
}

#[derive(Debug, Clone, PartialEq, Eq, StableHash, Encode, Decode)]
pub enum DecisionTree {
    Leaf(ID<MatchArm>),
    VariantSwitch(VariantSwitch),
    Missing,
    Uninhabited,
}

impl DecisionTree {
    #[must_use]
    pub fn has_missing(&self) -> bool {
        match self {
            Self::Leaf(_) | Self::Uninhabited => false,
            Self::VariantSwitch(variant_switch) => {
                variant_switch.cases.values().any(Self::has_missing)
                    || variant_switch.otherwise.as_ref().is_some_and(|tree| tree.has_missing())
            }
            Self::Missing => true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, StableHash, Encode, Decode)]
pub struct Match {
    scrutinee: TypedExprID,
    arms: VecArena<MatchArm>,
    decision_tree: DecisionTree,
}

impl Match {
    #[must_use]
    pub const fn new(
        scrutinee: TypedExprID,
        arms: VecArena<MatchArm>,
        decision_tree: DecisionTree,
    ) -> Self {
        Self { scrutinee, arms, decision_tree }
    }

    #[must_use]
    pub const fn decision_tree(&self) -> &DecisionTree { &self.decision_tree }

    #[must_use]
    pub fn match_arms_in_order(&self) -> impl ExactSizeIterator<Item = (ID<MatchArm>, &MatchArm)> {
        self.arms.iter()
    }
}

impl Match {
    #[must_use]
    pub const fn scrutinee(&self) -> TypedExprID { self.scrutinee }

    #[must_use]
    pub fn arms(&self) -> impl ExactSizeIterator<Item = (ID<MatchArm>, &MatchArm)> {
        self.arms.iter()
    }
}

impl SubExprs for Match {
    fn sub_exprs(&self) -> impl Iterator<Item = SubExpr> {
        std::iter::once(SubExpr::unconditional(self.scrutinee)).chain(
            self.arms.iter().flat_map(|arm| arm.1.arm.sub_exprs()).map(SubExpr::into_conditional),
        )
    }
}

impl MutSubstitutable for Match {
    async fn apply_mut_subst(&mut self, subst: &Subst, engine: &TrackedEngine) {
        for arm in self.arms.iter_mut() {
            arm.1.arm.apply_mut_subst(subst, engine).await;
        }
    }
}
