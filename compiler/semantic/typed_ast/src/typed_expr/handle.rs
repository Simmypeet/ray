use qbice::{Decode, Encode, StableHash, storage::intern::Interned};
use rayc_hash::FxHashMap;
use rayc_lexical::tree::RelativeSpan;
use rayc_qbice::TrackedEngine;
use rayc_symbol::{
    GlobalSymbolID,
    core_item::{CoreItem, get_core_item},
};
use rayc_type::{
    subst::{MutSubstitutable, Subst, Substitutable},
    ty::Ty,
};

use crate::{
    name_binding::NameBindingGroupID,
    typed_expr::{SubExprs, TypedExprID, arm::Arm},
    typed_variable::TypedVariableID,
};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
pub struct OperationClause {
    operation: GlobalSymbolID,

    span: RelativeSpan,
    parameters: Vec<TypedVariableID>,

    continuation: Option<TypedVariableID>,

    name_binding_group_id: NameBindingGroupID,

    continuation_ty: Interned<Ty>,
    arm: Arm,
}

impl OperationClause {
    #[must_use]
    pub const fn new(
        operation: GlobalSymbolID,
        span: RelativeSpan,
        parameters: Vec<TypedVariableID>,
        continuation: Option<TypedVariableID>,
        name_binding_group_id: NameBindingGroupID,
        continuation_ty: Interned<Ty>,
        arm: Arm,
    ) -> Self {
        Self {
            operation,
            span,
            parameters,
            continuation,
            name_binding_group_id,
            continuation_ty,
            arm,
        }
    }

    #[must_use]
    pub const fn operation(&self) -> GlobalSymbolID { self.operation }

    #[must_use]
    pub const fn span(&self) -> RelativeSpan { self.span }

    #[must_use]
    pub fn parameters(&self) -> &[TypedVariableID] { &self.parameters }

    #[must_use]
    pub const fn continuation(&self) -> Option<TypedVariableID> { self.continuation }

    #[must_use]
    pub const fn continuation_ty(&self) -> &Interned<Ty> { &self.continuation_ty }

    #[must_use]
    pub const fn arm(&self) -> &Arm { &self.arm }

    #[must_use]
    pub fn into_arm(self) -> Arm { self.arm }

    #[must_use]
    pub const fn name_binding_group_id(&self) -> NameBindingGroupID { self.name_binding_group_id }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
pub struct HandledEffect {
    effect_substitution: Subst,
    clauses: Vec<OperationClause>,
}

impl HandledEffect {
    #[must_use]
    pub const fn new(effect_substitution: Subst, clauses: Vec<OperationClause>) -> Self {
        Self { effect_substitution, clauses }
    }

    #[must_use]
    pub const fn effect_substitution(&self) -> &Subst { &self.effect_substitution }

    #[must_use]
    pub fn clauses(&self) -> &[OperationClause] { &self.clauses }

    #[must_use]
    pub fn into_clauses(self) -> Vec<OperationClause> { self.clauses }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
pub struct ReturnClause {
    variable: Option<TypedVariableID>,
    name_binding_group_id: NameBindingGroupID,
    span: RelativeSpan,
    arm: Arm,
}

impl ReturnClause {
    #[must_use]
    pub const fn new(
        variable: Option<TypedVariableID>,
        name_binding_group_id: NameBindingGroupID,
        span: RelativeSpan,
        arm: Arm,
    ) -> Self {
        Self { variable, name_binding_group_id, span, arm }
    }

    #[must_use]
    pub const fn variable(&self) -> Option<TypedVariableID> { self.variable }

    #[must_use]
    pub const fn span(&self) -> RelativeSpan { self.span }

    #[must_use]
    pub const fn arm(&self) -> &Arm { &self.arm }

    #[must_use]
    pub fn into_arm(self) -> Arm { self.arm }

    #[must_use]
    pub const fn name_binding_group_id(&self) -> NameBindingGroupID { self.name_binding_group_id }
}

/// Resumes a coroutine: `handle continuation(value): case ...`.
#[derive(Debug, Clone, PartialEq, Eq, StableHash, Encode, Decode)]
pub struct Handle {
    continuation: TypedExprID,
    value: TypedExprID,

    coroutine_instance: Interned<Ty>,

    handled_effects: FxHashMap<GlobalSymbolID, HandledEffect>,
    return_clause: Option<ReturnClause>,

    forwarded_effect: Interned<Ty>,
}

impl Handle {
    #[must_use]
    pub const fn new(
        continuation: TypedExprID,
        value: TypedExprID,
        coroutine_instance: Interned<Ty>,
        handled_effects: FxHashMap<GlobalSymbolID, HandledEffect>,
        return_clause: Option<ReturnClause>,
        forwarded_effect: Interned<Ty>,
    ) -> Self {
        Self {
            continuation,
            value,
            coroutine_instance,
            handled_effects,
            return_clause,
            forwarded_effect,
        }
    }

    #[must_use]
    pub const fn continuation(&self) -> TypedExprID { self.continuation }

    #[must_use]
    pub const fn value(&self) -> TypedExprID { self.value }

    #[must_use]
    pub const fn coroutine_instance(&self) -> &Interned<Ty> { &self.coroutine_instance }

    pub async fn coro_return_ty(&self, engine: &TrackedEngine) -> Interned<Ty> {
        let member = engine.get_core_item(CoreItem::CoroutineReturn).await;
        Ty::new_instance_associated(member, self.coroutine_instance.clone(), [], engine).await
    }

    pub fn handled_effects(&self) -> impl Iterator<Item = (GlobalSymbolID, &HandledEffect)> {
        self.handled_effects.iter().map(|(effect, handled)| (*effect, handled))
    }

    #[must_use]
    pub const fn return_clause(&self) -> Option<&ReturnClause> { self.return_clause.as_ref() }

    #[must_use]
    pub const fn forwarded_effect(&self) -> &Interned<Ty> { &self.forwarded_effect }

    pub fn arms(&self) -> impl Iterator<Item = &Arm> {
        self.handled_effects
            .values()
            .flat_map(|effect| effect.clauses.iter().map(OperationClause::arm))
            .chain(self.return_clause.iter().map(ReturnClause::arm))
    }
}

impl MutSubstitutable for Handle {
    async fn apply_mut_subst(&mut self, subst: &Subst, engine: &TrackedEngine) {
        self.coroutine_instance.apply_in_place(subst, engine).await;
        self.forwarded_effect.apply_in_place(subst, engine).await;
        for effect in self.handled_effects.values_mut() {
            effect.effect_substitution.apply_mut_subst(subst, engine).await;
            for clause in &mut effect.clauses {
                clause.continuation_ty.apply_in_place(subst, engine).await;
                clause.arm.apply_mut_subst(subst, engine).await;
            }
        }
        if let Some(clause) = &mut self.return_clause {
            clause.arm.apply_mut_subst(subst, engine).await;
        }
    }
}

impl SubExprs for Handle {
    fn sub_exprs(&self) -> impl Iterator<Item = TypedExprID> {
        [self.continuation, self.value].into_iter().chain(self.arms().flat_map(Arm::sub_exprs))
    }
}
