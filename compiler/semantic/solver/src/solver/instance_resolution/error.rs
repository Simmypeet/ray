//! Why implicit-instance resolution fails, explained while a failed root goal
//! is resolved again.

use qbice::{Decode, Encode, StableHash};
use rayc_symbol::GlobalSymbolID;
use rayc_type::{poly_var::GlobalPolyVarID, trait_ref::TraitRef};

use crate::{
    Solver,
    explain::{CandidateFailure, Goal, Leaf, ProofFailure, Reason, Step},
};

/// A failure of implicit-instance resolution, by what the caller does
/// next.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode)]
pub enum InstanceResolutionError {
    /// The requirement isn't inferred yet, so it's resolved again later.
    NotReady,

    /// The requirement involves the error type, which was already reported.
    ContainsError,

    /// The search stopped at a hard limit, which a second search may not hit.
    Limit { limit: InstanceResolutionLimit, recent_goals: Vec<InstanceResolutionFrame> },

    /// No dictionary can be built; why is kept only while it's explained.
    Failed(Option<Box<Explained>>),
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
    fn starts_at(&self, goal: &TraitRef) -> bool {
        self.path.first().is_some_and(|frame| frame.goal() == goal)
    }
}

/// Why a goal failed, as its parent sees it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode)]
pub struct Explained(ExplainedImpl);

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode)]
enum ExplainedImpl {
    Goal {
        required: TraitRef,
        reason: Reason,
    },

    /// The goal repeats one being proved; the cycle shows the path.
    Cycle(InstanceResolutionCycle),
}

impl Explained {
    fn goal(required: TraitRef, reason: Reason) -> Box<Self> {
        Box::new(Self(ExplainedImpl::Goal { required, reason }))
    }

    pub(super) fn cycle(cycle: InstanceResolutionCycle) -> Box<Self> {
        Box::new(Self(ExplainedImpl::Cycle(cycle)))
    }

    /// Explains this failed sub-goal, entered through `step`, as the reason
    /// its parent failed.
    fn into_reason(self, step: Step) -> Reason {
        match self.0 {
            // the cycle shows each step of the path
            ExplainedImpl::Cycle(cycle) => Reason::Leaf(Leaf::Cycle(cycle)),

            // a goal inside a cycle fails with the cycle; the goal it starts
            // at keeps the step that led to it
            ExplainedImpl::Goal { required, reason }
                if reason.cycle().is_some_and(|cycle| !cycle.starts_at(&required)) =>
            {
                reason
            }

            ExplainedImpl::Goal { required, reason } => {
                let failure = Box::new(ProofFailure::new(Goal::Instance(required), reason));
                Reason::Requires { step, failure }
            }
        }
    }
}

impl InstanceResolutionError {
    const fn is_limit(&self) -> bool {
        match self {
            Self::Limit { .. } => true,
            Self::NotReady | Self::ContainsError | Self::Failed(_) => false,
        }
    }

    /// Fails the compiler-built dictionary `required` with this failure of
    /// its part, entered through `step`.
    pub(super) fn through_part(self, step: Step, required: &TraitRef) -> Self {
        let Self::Failed(Some(failure)) = self else { return self };

        Self::Failed(Some(Explained::goal(required.clone(), failure.into_reason(step))))
    }

    /// Explains this failure of the sub-goal `required`, entered through
    /// `step`, as the reason its parent failed.
    fn into_reason(self, step: Step, required: TraitRef) -> Reason {
        match self {
            Self::NotReady => {
                let failure =
                    ProofFailure::new(Goal::Instance(required), Reason::Leaf(Leaf::NotReady));
                Reason::Requires { step, failure: Box::new(failure) }
            }
            Self::Limit { limit, recent_goals } => {
                Reason::Leaf(Leaf::Limit { limit, recent_goals })
            }
            Self::Failed(Some(failure)) => failure.into_reason(step),

            // the parent fails with the error type before it's explained
            Self::ContainsError | Self::Failed(None) => Reason::Leaf(Leaf::Unexplained),
        }
    }

    /// Explains this failure of a root goal, or `None` when the error type is
    /// involved and was already reported.
    fn into_root_reason(self) -> Option<Reason> {
        Some(match self {
            Self::NotReady => Reason::Leaf(Leaf::NotReady),
            Self::ContainsError => return None,
            Self::Limit { limit, recent_goals } => {
                Reason::Leaf(Leaf::Limit { limit, recent_goals })
            }
            Self::Failed(Some(failure)) => match failure.0 {
                ExplainedImpl::Goal { reason, .. } => reason,
                ExplainedImpl::Cycle(cycle) => Reason::Leaf(Leaf::Cycle(cycle)),
            },
            Self::Failed(None) => Reason::Leaf(Leaf::Unexplained),
        })
    }
}

/// Why one matching global candidate could not construct a dictionary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum InstanceCandidateFailure {
    UndeterminedParameter(GlobalPolyVarID),

    UnsatisfiedGiven(Box<GivenFailure>),
}

/// A given `required`, entered through `step`, that failed with `error`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct GivenFailure {
    step: Step,
    required: TraitRef,
    error: InstanceResolutionError,
}

impl InstanceCandidateFailure {
    pub(super) fn unsatisfied_given(
        step: Step,
        required: TraitRef,
        error: InstanceResolutionError,
    ) -> Self {
        Self::UnsatisfiedGiven(Box::new(GivenFailure { step, required, error }))
    }

    /// Returns the limit error a given stopped at, or the failure itself
    /// otherwise.
    pub(super) fn try_into_limit_error(self) -> Result<InstanceResolutionError, Self> {
        match self {
            Self::UnsatisfiedGiven(given) if given.error.is_limit() => Ok(given.error),
            Self::UndeterminedParameter(_) | Self::UnsatisfiedGiven(_) => Err(self),
        }
    }

    /// Whether a given involves the error type, which was already reported.
    fn contains_error(&self) -> bool {
        match self {
            Self::UndeterminedParameter(_) => false,
            Self::UnsatisfiedGiven(given) => match given.error {
                InstanceResolutionError::ContainsError => true,
                InstanceResolutionError::NotReady
                | InstanceResolutionError::Limit { .. }
                | InstanceResolutionError::Failed(_) => false,
            },
        }
    }

    fn into_reason(self) -> Reason {
        match self {
            Self::UndeterminedParameter(parameter) => {
                Reason::Leaf(Leaf::UndeterminedParameter(parameter))
            }
            Self::UnsatisfiedGiven(given) => {
                let GivenFailure { step, required, error } = *given;
                error.into_reason(step, required)
            }
        }
    }
}

/// Why the matching instance heads failed, kept only while explaining.
#[derive(Debug)]
pub(super) struct CandidateFailures {
    contains_error: bool,
    failed: Option<Vec<(GlobalSymbolID, InstanceCandidateFailure)>>,
}

impl CandidateFailures {
    pub(super) fn push(&mut self, instance_id: GlobalSymbolID, failure: InstanceCandidateFailure) {
        self.contains_error |= failure.contains_error();
        if let Some(failed) = &mut self.failed {
            failed.push((instance_id, failure));
        }
    }

    /// Fails `required` because every matching instance head failed.
    pub(super) fn into_error(self, required: &TraitRef) -> InstanceResolutionError {
        // the error type was already reported
        if self.contains_error {
            return InstanceResolutionError::ContainsError;
        }

        let explained =
            self.failed.map(|failed| Explained::goal(required.clone(), candidates_reason(failed)));
        InstanceResolutionError::Failed(explained)
    }
}

/// Explains why every matching instance head failed.
fn candidates_reason(failed: Vec<(GlobalSymbolID, InstanceCandidateFailure)>) -> Reason {
    match <[_; 1]>::try_from(failed) {
        // with one candidate, its failure is the failure of the goal
        Ok([(_, failure)]) => failure.into_reason(),

        Err(failed) if failed.is_empty() => Reason::Leaf(Leaf::NoMatchingInstance),

        Err(failed) => Reason::CandidatesFailed(
            failed
                .into_iter()
                .map(|(instance_id, failure)| {
                    CandidateFailure::new(instance_id, failure.into_reason())
                })
                .collect(),
        ),
    }
}

impl Solver {
    /// Explains why resolving `required` failed with `error`, or `None` when
    /// the error type is involved and was already reported.
    pub async fn explain_instance(
        &mut self,
        required: TraitRef,
        error: &InstanceResolutionError,
    ) -> Option<ProofFailure> {
        let error = match error {
            InstanceResolutionError::Failed(_) => {
                self.instance_resolution.start_explaining();
                let result = self.resolve_instance(required.clone()).await;
                self.instance_resolution.stop_explaining();
                result.err()
            }
            InstanceResolutionError::NotReady
            | InstanceResolutionError::ContainsError
            | InstanceResolutionError::Limit { .. } => Some(error.clone()),
        };

        let reason = match error {
            Some(error) => error.into_root_reason()?,
            None => Reason::Leaf(Leaf::Unexplained),
        };
        Some(ProofFailure::new(Goal::Instance(required), reason))
    }

    /// Fails `required` for a reason of its own, building `leaf` only while
    /// it's explained.
    pub(super) fn leaf_failure(
        &self,
        required: &TraitRef,
        leaf: impl FnOnce() -> Leaf,
    ) -> InstanceResolutionError {
        let explained = self
            .instance_resolution
            .explaining()
            .then(|| Explained::goal(required.clone(), Reason::Leaf(leaf())));
        InstanceResolutionError::Failed(explained)
    }

    /// Starts collecting why the matching instance heads fail.
    pub(super) fn candidate_failures(&self) -> CandidateFailures {
        CandidateFailures {
            contains_error: false,
            failed: self.instance_resolution.explaining().then(Vec::new),
        }
    }
}
