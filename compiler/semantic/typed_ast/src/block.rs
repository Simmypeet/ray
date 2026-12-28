use qbice::{Decode, Encode, StableHash, storage::intern::Interned};
use rayc_qbice::TrackedEngine;
use rayc_type::{
    subst::{MutSubstitutable, Subst, Substitutable},
    ty::Ty,
};

use crate::{is_solved::IsSolved, statement::Statement};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
pub struct Block {
    statements: Vec<Statement>,
    effect: Interned<Ty>,
}

impl Block {
    #[must_use]
    pub(super) const fn new(effect: Interned<Ty>) -> Self {
        Self { statements: Vec::new(), effect }
    }

    pub fn statements(&self) -> impl Iterator<Item = &Statement> { self.statements.iter() }

    #[must_use]
    pub const fn effect(&self) -> &Interned<Ty> { &self.effect }

    pub fn extend_statements(&mut self, statements: impl IntoIterator<Item = Statement>) {
        self.statements.extend(statements);
    }
}

impl MutSubstitutable for Block {
    async fn apply_mut_subst(&mut self, subst: &Subst, engine: &TrackedEngine) {
        self.effect.apply_in_place(subst, engine).await;
        for statement in &mut self.statements {
            statement.apply_mut_subst(subst, engine).await;
        }
    }
}

impl IsSolved for Block {
    fn is_solved(&self) -> bool {
        self.effect.is_solved() && self.statements.iter().all(IsSolved::is_solved)
    }
}
