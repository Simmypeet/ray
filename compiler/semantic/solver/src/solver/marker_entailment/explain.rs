//! Why a marker goal doesn't hold, carried in its answer while it's
//! explained: the shortest chain of failing premises.

use std::cmp::Ordering;

use rayc_type::{constraint::outlives::OutlivesConstraints, where_clause::MarkerPredicate};

use super::{MarkerEntailment, Strength};
use crate::{
    Solver,
    explain::{Goal, Leaf, ProofFailure, Reason, Step, StructuralComponent},
};

/// Why a marker goal doesn't follow.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarkerFailure(MarkerFailureImpl);

#[derive(Debug, Clone, PartialEq, Eq)]
enum MarkerFailureImpl {
    /// Why is kept only while it's explained.
    Unsatisfied(Option<Box<Explained>>),

    /// The goal could not be decided within the solver's depth limit.
    Overflow,
}

/// The shortest chain of failing goals, ending at one that fails on its own.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Explained {
    /// The goals in the chain, counted before closure captures collapse.
    length: usize,
    failure: ProofFailure,
}

impl MarkerFailure {
    /// A failure whose reason isn't kept, or a repeated goal's.
    pub(super) const fn unexplained() -> Self { Self(MarkerFailureImpl::Unsatisfied(None)) }

    pub(super) const fn overflow() -> Self { Self(MarkerFailureImpl::Overflow) }

    pub(super) const fn strength(&self) -> Strength {
        match self.0 {
            MarkerFailureImpl::Unsatisfied(_) => Strength::Fails,
            MarkerFailureImpl::Overflow => Strength::Overflow,
        }
    }
}

impl MarkerEntailment {
    /// Returns why the goal doesn't follow, if it's explained.
    fn into_explained(self) -> Option<Box<Explained>> {
        match self {
            Self::Fails(MarkerFailure(MarkerFailureImpl::Unsatisfied(explained))) => explained,
            Self::Fails(MarkerFailure(MarkerFailureImpl::Overflow))
            | Self::CoroutineHidden
            | Self::Deferred
            | Self::Holds(_) => None,
        }
    }

    /// Explains why the root goal `root` has this answer, or `None` when it
    /// holds.
    fn into_root_failure(self, root: MarkerPredicate, max_depth: usize) -> Option<ProofFailure> {
        let leaf = match self {
            Self::Holds(_) => return None,
            Self::CoroutineHidden | Self::Deferred => Leaf::Unexplained,
            Self::Fails(MarkerFailure(MarkerFailureImpl::Overflow)) => {
                Leaf::Overflow { limit: max_depth }
            }
            Self::Fails(MarkerFailure(MarkerFailureImpl::Unsatisfied(Some(explained)))) => {
                return Some(explained.failure);
            }

            // a repeated goal reads `Holds` first, so a failure starts at a
            // goal that fails on its own
            Self::Fails(MarkerFailure(MarkerFailureImpl::Unsatisfied(None))) => {
                unreachable!("a failing marker goal must be explained");
            }
        };
        Some(ProofFailure::new(Goal::Marker(root), Reason::Leaf(leaf)))
    }
}

impl Explained {
    /// Explains the goal that requires this one through `step`.
    fn into_premise_reason(self, step: Step) -> (usize, Reason) {
        let Self { length, failure } = self;
        let (goal, reason) = failure.into_parts();

        // the tuple of a closure's captures isn't written in source, so the
        // closure requires the capture directly
        if step == Step::Structural(StructuralComponent::ClosureCaptures)
            && let Reason::Requires {
                step: Step::Structural(StructuralComponent::TupleElement(capture)),
                failure,
            } = reason
        {
            let step = Step::Structural(StructuralComponent::ClosureCapture(capture));
            return (length + 1, Reason::Requires { step, failure });
        }

        let failure = Box::new(ProofFailure::new(goal, reason));
        (length + 1, Reason::Requires { step, failure })
    }
}

/// The weakest answer among the premises of a goal's rule, with the shortest
/// reason for it while explaining.
#[derive(Debug)]
pub(super) struct RuleAnswer {
    strength: Strength,
    reason: Option<(usize, Reason)>,

    /// What the premises that hold require.
    outlives: OutlivesConstraints,
    explaining: bool,
}

impl RuleAnswer {
    /// Fails the goal for a reason of its own.
    pub(super) fn fail(&mut self, leaf: Leaf) {
        let reason = self.explaining.then_some((1, Reason::Leaf(leaf)));
        self.meet(Strength::Fails, reason);
    }

    pub(super) fn hide_coroutine(&mut self) { self.meet(Strength::CoroutineHidden, None); }

    pub(super) fn defer(&mut self) { self.meet(Strength::Deferred, None); }

    pub(super) fn require_outlives(&mut self, outlives: OutlivesConstraints) {
        self.outlives = std::mem::take(&mut self.outlives).union(outlives);
    }

    /// Requires `premise`, entered through `step`.
    pub(super) fn require(&mut self, step: Step, premise: MarkerEntailment) {
        if let MarkerEntailment::Holds(outlives) = premise {
            self.require_outlives(outlives);
            return;
        }

        let strength = premise.strength();
        let reason = premise.into_explained().map(|explained| explained.into_premise_reason(step));
        self.meet(strength, reason);
    }

    pub(super) fn into_entailment(self, goal: &MarkerPredicate) -> MarkerEntailment {
        match self.strength {
            Strength::Fails => {
                let explained = self.reason.map(|(length, reason)| {
                    let failure = ProofFailure::new(Goal::Marker(goal.clone()), reason);
                    Box::new(Explained { length, failure })
                });
                MarkerEntailment::Fails(MarkerFailure(MarkerFailureImpl::Unsatisfied(explained)))
            }

            // only a goal that fails on its own has a reason
            Strength::Overflow | Strength::Deferred | Strength::CoroutineHidden => {
                self.strength.into_unexplained()
            }
            Strength::Holds => MarkerEntailment::Holds(self.outlives),
        }
    }

    /// Takes the weaker answer, and the shorter reason of equal ones.
    fn meet(&mut self, strength: Strength, reason: Option<(usize, Reason)>) {
        match strength.cmp(&self.strength) {
            Ordering::Less => {
                self.strength = strength;
                self.reason = reason;
            }
            Ordering::Equal => {
                if let Some((length, _)) = &reason
                    && self.reason.as_ref().is_none_or(|(shortest, _)| length < shortest)
                {
                    self.reason = reason;
                }
            }
            Ordering::Greater => {}
        }
    }
}

impl Solver {
    /// Explains why `predicate` does not hold by the shortest failing chain of
    /// premises, or `None` when it holds.
    pub async fn explain_marker(&mut self, predicate: MarkerPredicate) -> Option<ProofFailure> {
        let (root, _) = self.normalize_marker_goal(predicate).await;

        self.marker_entailment.start_explaining();
        let answer = self.evaluate_marker_goal(root.clone(), None).await;
        self.marker_entailment.stop_explaining();

        answer.into_root_failure(root, self.marker_entailment.max_depth())
    }

    /// Starts deciding a goal, which holds until a premise says otherwise.
    pub(super) fn rule_answer(&self) -> RuleAnswer {
        RuleAnswer {
            strength: Strength::Holds,
            reason: None,
            outlives: OutlivesConstraints::new(),
            explaining: self.marker_entailment.explaining(),
        }
    }
}
