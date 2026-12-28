use qbice::{Decode, Encode, Identifiable, StableHash, storage::intern::Interned};
use rayc_arena::{ID, OrderedArena};
use rayc_lexical::tree::RelativeSpan;
use rayc_qbice::TrackedEngine;
use rayc_type::{
    subst::{MutSubstitutable, Subst, Substitutable},
    ty::Ty,
};

use crate::{is_solved::IsSolved, name_binding::NameBindingGroupID};

#[derive(Debug, Clone, PartialEq, Eq, StableHash, Encode, Decode, Identifiable)]
pub struct TypedClosureContext {
    parameters: TypedClosureParameterMap,
    parameter_name_binding_group_id: NameBindingGroupID,
    return_type: Interned<Ty>,
}

impl TypedClosureContext {
    pub(crate) fn new(
        parameter_name_binding_group_id: NameBindingGroupID,
        return_type: Interned<Ty>,
    ) -> Self {
        Self {
            parameters: TypedClosureParameterMap::new(),
            parameter_name_binding_group_id,
            return_type,
        }
    }

    #[must_use]
    pub const fn parameter_name_binding_group_id(&self) -> NameBindingGroupID {
        self.parameter_name_binding_group_id
    }

    pub fn parameters(
        &self,
    ) -> impl ExactSizeIterator<Item = (TypedClosureParameterID, &TypedClosureParameter)> {
        self.parameters.iter()
    }

    #[must_use]
    pub fn get_parameter(&self, id: TypedClosureParameterID) -> &TypedClosureParameter {
        self.parameters.get_parameter(id)
    }

    #[must_use]
    pub const fn return_type(&self) -> &Interned<Ty> { &self.return_type }

    pub(crate) fn insert_parameter(
        &mut self,
        parameter: TypedClosureParameter,
    ) -> TypedClosureParameterID {
        self.parameters.insert_parameter(parameter)
    }
}

impl MutSubstitutable for TypedClosureContext {
    async fn apply_mut_subst(&mut self, subst: &Subst, engine: &TrackedEngine) {
        self.parameters.apply_mut_subst(subst, engine).await;
        self.return_type.apply_in_place(subst, engine).await;
    }
}

impl IsSolved for TypedClosureContext {
    fn is_solved(&self) -> bool { self.parameters.is_solved() && self.return_type.is_solved() }
}

#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode, Identifiable,
)]
pub struct TypedClosureParameter {
    ty: Interned<Ty>,
    span: RelativeSpan,
}

impl TypedClosureParameter {
    #[must_use]
    pub const fn new(ty: Interned<Ty>, span: RelativeSpan) -> Self { Self { ty, span } }

    #[must_use]
    pub const fn ty(&self) -> &Interned<Ty> { &self.ty }

    #[must_use]
    pub const fn span(&self) -> RelativeSpan { self.span }
}

impl MutSubstitutable for TypedClosureParameter {
    async fn apply_mut_subst(&mut self, subst: &Subst, engine: &TrackedEngine) {
        self.ty.apply_in_place(subst, engine).await;
    }
}

impl IsSolved for TypedClosureParameter {
    fn is_solved(&self) -> bool { self.ty.is_solved() }
}

pub type TypedClosureParameterID = ID<TypedClosureParameter>;

#[derive(Debug, Clone, PartialEq, Eq, StableHash, Encode, Decode, Default, Identifiable)]
pub struct TypedClosureParameterMap {
    parameters: OrderedArena<TypedClosureParameter>,
}

impl TypedClosureParameterMap {
    #[must_use]
    pub fn new() -> Self { Self::default() }

    #[must_use]
    pub fn get_parameter(&self, id: TypedClosureParameterID) -> &TypedClosureParameter {
        self.parameters.get(id).expect("ClosureParameterID should be valid")
    }

    pub fn insert_parameter(
        &mut self,
        parameter: TypedClosureParameter,
    ) -> TypedClosureParameterID {
        self.parameters.insert(parameter)
    }

    pub fn iter(
        &self,
    ) -> impl ExactSizeIterator<Item = (TypedClosureParameterID, &TypedClosureParameter)> {
        self.parameters.iter()
    }
}

impl MutSubstitutable for TypedClosureParameterMap {
    async fn apply_mut_subst(&mut self, subst: &Subst, engine: &TrackedEngine) {
        for (_, parameter) in self.parameters.iter_mut_unordered() {
            parameter.apply_mut_subst(subst, engine).await;
        }
    }
}

impl IsSolved for TypedClosureParameterMap {
    fn is_solved(&self) -> bool {
        self.parameters.iter().all(|(_, parameter)| parameter.is_solved())
    }
}
