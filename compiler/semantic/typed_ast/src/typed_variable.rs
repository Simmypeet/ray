use qbice::{Decode, Encode, StableHash, storage::intern::Interned};
use rayc_arena::{Arena, ID};
use rayc_lexical::tree::RelativeSpan;
use rayc_qbice::TrackedEngine;
use rayc_resolution::Obligation;
use rayc_type::{
    subst::{MutSubstitutable, Subst, Substitutable},
    ty::Ty,
};

use crate::is_solved::IsSolved;

/// Stores the type and obligations of the explicit type annotation of a
/// variable, with inference holes still intact.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode)]
pub struct ExplicitTypeAnnotation {
    ty: Interned<Ty>,
    resolution_obligations: Vec<Obligation>,
}

impl ExplicitTypeAnnotation {
    #[must_use]
    pub const fn new(ty: Interned<Ty>, resolution_obligations: Vec<Obligation>) -> Self {
        Self { ty, resolution_obligations }
    }

    #[must_use]
    pub const fn ty(&self) -> &Interned<Ty> { &self.ty }

    #[must_use]
    pub fn resolution_obligations(&self) -> &[Obligation] { &self.resolution_obligations }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode)]
pub struct TypedVariable {
    ty: Interned<Ty>,
    span: RelativeSpan,
    explicit_type_annotation: Option<ExplicitTypeAnnotation>,
}

pub type TypedVariableID = ID<TypedVariable>;

impl TypedVariable {
    #[must_use]
    pub const fn new(
        ty: Interned<Ty>,
        span: RelativeSpan,
        explicit_type_annotation: Option<ExplicitTypeAnnotation>,
    ) -> Self {
        Self { ty, span, explicit_type_annotation }
    }

    #[must_use]
    pub const fn ty(&self) -> &Interned<Ty> { &self.ty }

    #[must_use]
    pub const fn span(&self) -> RelativeSpan { self.span }

    #[must_use]
    pub const fn explicit_type_annotation(&self) -> Option<&ExplicitTypeAnnotation> {
        self.explicit_type_annotation.as_ref()
    }
}

impl MutSubstitutable for TypedVariable {
    async fn apply_mut_subst(&mut self, subst: &Subst, engine: &TrackedEngine) {
        self.ty.apply_in_place(subst, engine).await;
    }
}

impl IsSolved for TypedVariable {
    fn is_solved(&self) -> bool { self.ty.is_solved() }
}

#[derive(Debug, Clone, PartialEq, Eq, StableHash, Encode, Decode, Default)]
pub struct TypedVariableMap {
    variables: Arena<TypedVariable>,
}

impl TypedVariableMap {
    #[must_use]
    pub fn insert_variable(&mut self, variable: TypedVariable) -> ID<TypedVariable> {
        self.variables.insert(variable)
    }

    #[must_use]
    pub fn get_variable(&self, id: TypedVariableID) -> &TypedVariable {
        self.variables.get(id).expect("VariableID should be valid")
    }
}

impl MutSubstitutable for TypedVariableMap {
    async fn apply_mut_subst(&mut self, subst: &Subst, engine: &TrackedEngine) {
        for variable in self.variables.items_mut() {
            variable.apply_mut_subst(subst, engine).await;
        }
    }
}

impl IsSolved for TypedVariableMap {
    fn is_solved(&self) -> bool { self.variables.items().all(IsSolved::is_solved) }
}
