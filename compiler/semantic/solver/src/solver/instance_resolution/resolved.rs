//! What a successful resolution selects.

use qbice::{Decode, Encode, StableHash, storage::intern::Interned};
use rayc_symbol::GlobalSymbolID;
use rayc_type::{constraint::outlives::OutlivesConstraints, ty::Ty, where_clause::PredicateKind};

use super::InstanceResolutionError;

/// One instantiated where-clause predicate required by a selected global
/// instance.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode)]
pub struct InstanceResolutionObligation {
    instance_id: GlobalSymbolID,
    predicate: PredicateKind,
}

impl InstanceResolutionObligation {
    #[must_use]
    pub(super) const fn new(instance_id: GlobalSymbolID, predicate: PredicateKind) -> Self {
        Self { instance_id, predicate }
    }

    #[must_use]
    pub fn into_parts(self) -> (GlobalSymbolID, PredicateKind) {
        (self.instance_id, self.predicate)
    }
}

/// A selected dictionary term, every predicate required by its resolution
/// tree, and the outlives constraints that selecting it requires.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode)]
pub struct ResolvedInstance {
    term: Interned<Ty>,
    obligations: Vec<InstanceResolutionObligation>,

    /// Constraints from relating the lifetimes of selected dictionaries to
    /// their goals, since lifetimes never decide selection.
    outlives: OutlivesConstraints,
}

impl ResolvedInstance {
    #[must_use]
    pub(super) const fn new(
        term: Interned<Ty>,
        obligations: Vec<InstanceResolutionObligation>,
        outlives: OutlivesConstraints,
    ) -> Self {
        Self { term, obligations, outlives }
    }

    /// Adds outlives constraints that the resolution also requires.
    #[must_use]
    pub(crate) fn with_outlives(mut self, outlives: OutlivesConstraints) -> Self {
        self.outlives = self.outlives.union(outlives);
        self
    }

    /// Creates a resolution that requires nothing.
    #[must_use]
    pub(super) fn new_unconditional(term: Interned<Ty>) -> Self {
        Self::new(term, Vec::new(), OutlivesConstraints::new())
    }

    /// Returns the dictionary term, the instantiated predicates of its proof
    /// tree, and the outlives constraints selecting it requires.
    #[must_use]
    pub fn into_parts(
        self,
    ) -> (Interned<Ty>, Vec<InstanceResolutionObligation>, OutlivesConstraints) {
        (self.term, self.obligations, self.outlives)
    }
}

/// A complete instance-resolution result eligible for memoization.
pub type InstanceResolutionResult = Result<ResolvedInstance, InstanceResolutionError>;

pub(super) fn extend_unique_obligations(
    obligations: &mut Vec<InstanceResolutionObligation>,
    additional: impl IntoIterator<Item = InstanceResolutionObligation>,
) {
    for obligation in additional {
        if !obligations.contains(&obligation) {
            obligations.push(obligation);
        }
    }
}
