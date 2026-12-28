use bon::Builder;
use qbice::{Decode, Encode, StableHash, storage::intern::Interned};
use rayc_lexical::tree::RelativeSpan;
use rayc_qbice::TrackedEngine;
use rayc_type::{
    subst::{MutSubstitutable, Subst, Substitutable},
    ty::Ty,
};

use crate::{
    is_solved::IsSolved,
    name_binding::NameBindingGroupID,
    typed_expr::{SubExpr, SubExprs, TypedExprID},
    typed_variable::TypedVariableID,
};

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode, Builder,
)]
pub struct Let {
    variable_id: TypedVariableID,
    name_binding_group_id: NameBindingGroupID,
    expression: Option<TypedExprID>,
    span: RelativeSpan,
}

impl Let {
    #[must_use]
    pub const fn variable_id(&self) -> TypedVariableID { self.variable_id }

    #[must_use]
    pub const fn expression(&self) -> Option<TypedExprID> { self.expression }

    #[must_use]
    pub const fn span(&self) -> RelativeSpan { self.span }

    #[must_use]
    pub const fn name_binding_group_id(&self) -> NameBindingGroupID { self.name_binding_group_id }
}

/// Evaluates an expression and drops its unused value.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
pub struct ExpressionStatement {
    expression: TypedExprID,

    /// The `Drop` dictionary selected for the expression's type.
    drop_instance: Interned<Ty>,
}

impl ExpressionStatement {
    #[must_use]
    pub const fn new(expression: TypedExprID, drop_instance: Interned<Ty>) -> Self {
        Self { expression, drop_instance }
    }

    #[must_use]
    pub const fn expression(&self) -> TypedExprID { self.expression }

    #[must_use]
    pub const fn drop_instance(&self) -> &Interned<Ty> { &self.drop_instance }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
pub enum Statement {
    Let(Let),
    Expression(ExpressionStatement),
}

impl MutSubstitutable for Statement {
    async fn apply_mut_subst(&mut self, subst: &Subst, engine: &TrackedEngine) {
        match self {
            Self::Expression(statement) => {
                statement.drop_instance.apply_in_place(subst, engine).await;
            }
            Self::Let(_) => {}
        }
    }
}

impl IsSolved for Statement {
    fn is_solved(&self) -> bool {
        match self {
            Self::Expression(statement) => statement.drop_instance.is_solved(),
            Self::Let(_) => true,
        }
    }
}

impl SubExprs for Statement {
    fn sub_exprs(&self) -> impl Iterator<Item = SubExpr> {
        match self {
            Self::Let(statement) => statement.expression(),
            Self::Expression(statement) => Some(statement.expression()),
        }
        .into_iter()
        .map(SubExpr::unconditional)
    }
}
