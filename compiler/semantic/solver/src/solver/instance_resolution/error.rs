//! Why implicit-instance resolution fails.

use qbice::{Decode, Encode, StableHash};
use rayc_symbol::GlobalSymbolID;
use rayc_type::{poly_var::GlobalPolyVarID, trait_ref::TraitRef};

use crate::explain::Step;

/// Why one matching global candidate could not construct a dictionary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum InstanceCandidateFailure {
    UndeterminedParameter(GlobalPolyVarID),

    /// The given resolved last failed with this error.
    UnsatisfiedGiven(InstanceResolutionError),
}

impl InstanceCandidateFailure {
    #[must_use]
    pub(super) const fn as_limit_error(&self) -> Option<&InstanceResolutionError> {
        match self {
            Self::UndeterminedParameter(_) => None,
            Self::UnsatisfiedGiven(error) => match error {
                InstanceResolutionError::Limit { .. } => Some(error),
                InstanceResolutionError::NotReady
                | InstanceResolutionError::ContainsError
                | InstanceResolutionError::Failed => None,
            },
        }
    }
}

/// The hard limit that stopped a search.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode)]
pub enum InstanceResolutionLimit {
    Depth { limit: usize },
    CandidateVisits { limit: usize, candidate: GlobalSymbolID },
}

/// One canonical goal in a diagnostic search trace.
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, qbice::StableHash, qbice::Encode, qbice::Decode,
)]
pub struct InstanceResolutionFrame {
    goal: TraitRef,
    introduced_by: Option<Step>,
}

impl InstanceResolutionFrame {
    #[must_use]
    pub const fn new(goal: TraitRef, introduced_by: Option<Step>) -> Self {
        Self { goal, introduced_by }
    }

    #[must_use]
    pub const fn goal(&self) -> &TraitRef { &self.goal }

    /// Returns why the goal was entered, or `None` for the root goal.
    #[must_use]
    pub const fn introduced_by(&self) -> Option<Step> { self.introduced_by }
}

/// An exact cycle, including the repeated goal as the final frame.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode)]
pub struct InstanceResolutionCycle {
    path: Vec<InstanceResolutionFrame>,
}

impl InstanceResolutionCycle {
    #[must_use]
    pub const fn new(path: Vec<InstanceResolutionFrame>) -> Self { Self { path } }

    #[must_use]
    pub fn path(&self) -> &[InstanceResolutionFrame] { &self.path }

    /// Returns whether `goal` is the goal the cycle starts and ends at.
    #[must_use]
    pub(super) fn starts_at(&self, goal: &TraitRef) -> bool {
        self.path.first().is_some_and(|frame| frame.goal() == goal)
    }
}

/// A failure of implicit-instance resolution, by what the caller does
/// next. Why it failed is recorded only when it's explained.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode)]
pub enum InstanceResolutionError {
    /// The requirement isn't inferred yet, so it's resolved again later.
    NotReady,

    /// The requirement involves the error type, which was already reported.
    ContainsError,

    /// The search stopped at a hard limit, which a second search may not hit.
    Limit { limit: InstanceResolutionLimit, recent_goals: Vec<InstanceResolutionFrame> },

    /// No dictionary can be built.
    Failed,
}
