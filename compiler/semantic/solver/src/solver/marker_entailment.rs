use rayc_type::{
    constraint::outlives::OutlivesConstraints,
    where_clause::{MarkerPredicate, PredicateKind},
};

use crate::{
    Solver,
    explain::{Leaf, Step},
};

mod explain;
mod given;
mod rule;
mod state;
mod structural;

pub use explain::MarkerFailure;
use explain::RuleAnswer;
use rule::MarkerRule;
pub use state::CoroutineSavedLocalsVisibility;
pub(crate) use state::MarkerEntailmentState;

/// The answer to a marker goal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MarkerEntailment {
    Holds(OutlivesConstraints),

    /// The goal depends on what a coroutine holds, which is not visible to
    /// this solver. It is proved later, by a solver that can see it.
    CoroutineHidden,

    /// The answer depends on an inference variable that is not bound yet.
    Deferred,

    /// The goal does not follow, or exceeds the depth limit, whatever its
    /// inference variables are bound to.
    Fails(MarkerFailure),
}

impl MarkerEntailment {
    /// Returns whether the goal follows.
    #[must_use]
    pub const fn holds(&self) -> bool { matches!(self, Self::Holds(_)) }

    #[must_use]
    pub fn into_outlives(self) -> Option<OutlivesConstraints> {
        match self {
            Self::Holds(outlives) => Some(outlives),
            Self::CoroutineHidden | Self::Deferred | Self::Fails(_) => None,
        }
    }

    /// Weakens a failure that a later binding may still turn into a proof.
    fn or_deferred(self) -> Self {
        match self {
            Self::Fails(_) => Self::Deferred,
            Self::Holds(_) | Self::CoroutineHidden | Self::Deferred => self,
        }
    }

    /// Adds the lifetime relations that normalizing the goal required.
    fn requiring(self, normalization: OutlivesConstraints) -> Self {
        match self {
            Self::Holds(outlives) => Self::Holds(outlives.union(normalization)),
            Self::CoroutineHidden | Self::Deferred | Self::Fails(_) => self,
        }
    }

    const fn strength(&self) -> Strength {
        match self {
            Self::Holds(_) => Strength::Holds,
            Self::CoroutineHidden => Strength::CoroutineHidden,
            Self::Deferred => Strength::Deferred,
            Self::Fails(failure) => failure.strength(),
        }
    }
}

/// How strong a marker answer is, ordered weakest to strongest so a goal
/// takes the weakest answer among its premises.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Strength {
    Fails,

    /// The goal could not be decided within the solver's depth limit.
    Overflow,
    Deferred,
    CoroutineHidden,
    Holds,
}

impl Strength {
    fn into_unexplained(self) -> MarkerEntailment {
        match self {
            Self::Fails => MarkerEntailment::Fails(MarkerFailure::unexplained()),
            Self::Overflow => MarkerEntailment::Fails(MarkerFailure::overflow()),
            Self::Deferred => MarkerEntailment::Deferred,
            Self::CoroutineHidden => MarkerEntailment::CoroutineHidden,
            Self::Holds => MarkerEntailment::Holds(OutlivesConstraints::new()),
        }
    }
}

impl Solver {
    pub async fn entails_marker_predicate(
        &mut self,
        predicate: MarkerPredicate,
    ) -> MarkerEntailment {
        let (goal, normalization) = self.normalize_marker_goal(predicate).await;
        self.evaluate_marker_goal(goal, None).await.requiring(normalization)
    }

    async fn normalize_marker_goal(
        &self,
        goal: MarkerPredicate,
    ) -> (MarkerPredicate, OutlivesConstraints) {
        let (implementor, outlives) = self.normalize_with_outlives(goal.implementor()).await;
        (MarkerPredicate::new(goal.marker_id(), implementor), outlives)
    }

    /// Normalizes and evaluates a premise, entered through `step`.
    async fn evaluate_marker_premise(
        &mut self,
        step: Step,
        premise: MarkerPredicate,
        answer: &mut RuleAnswer,
    ) {
        let (premise, normalization) = self.normalize_marker_goal(premise).await;
        let premise = self.evaluate_marker_goal(premise, Some(step)).await;
        answer.require(step, premise.requiring(normalization));
    }

    async fn prove_active_marker_goal(&mut self, goal: &MarkerPredicate) -> MarkerEntailment {
        if let Some(rule) = self.built_in_copy_rule(goal).await {
            return self.apply_marker_rule(goal, rule).await;
        }

        match self.match_marker_givens(goal).await {
            Ok(outlives) => self.apply_marker_rule(goal, MarkerRule::Holds(outlives)).await,
            Err(given_failure) => {
                let rule = self.implementation_rule(goal).await;
                let result = self.apply_marker_rule(goal, rule).await;
                match given_failure {
                    given::Failed::Deferred => result.or_deferred(),
                    given::Failed::Concluded => result,
                }
            }
        }
    }

    async fn apply_marker_rule(
        &mut self,
        goal: &MarkerPredicate,
        rule: MarkerRule,
    ) -> MarkerEntailment {
        let mut answer = self.rule_answer();

        // The goal takes the weakest answer among the premises of its rule.
        // Every premise is evaluated, even after one fails.
        match rule {
            MarkerRule::Holds(outlives) => answer.require_outlives(outlives),
            MarkerRule::CoroutineHidden => answer.hide_coroutine(),
            MarkerRule::Deferred => answer.defer(),
            MarkerRule::BuiltIn(rule) => answer.fail(Leaf::BuiltIn(rule)),
            MarkerRule::Negative(implementation_id) => {
                answer.fail(Leaf::NegativeImplementation(implementation_id));
            }
            MarkerRule::Opaque => answer.fail(Leaf::Opaque),
            MarkerRule::Explicit { implementation_id, premises } => {
                let step = Step::MarkerImplementationPremise { implementation_id };

                for premise in premises {
                    self.evaluate_explicit_premise(step, premise, &mut answer).await;
                }
            }
            MarkerRule::Structural(premises) => {
                for (component, premise) in premises {
                    let step = Step::Structural(component);
                    self.evaluate_marker_premise(step, premise, &mut answer).await;
                }
            }
        }

        answer.into_entailment(goal)
    }

    async fn evaluate_explicit_premise(
        &mut self,
        step: Step,
        premise: PredicateKind,
        answer: &mut RuleAnswer,
    ) {
        match premise {
            PredicateKind::Marker(predicate) => {
                self.evaluate_marker_premise(step, predicate, answer).await;
            }

            PredicateKind::AssociatedTypeEquality(_)
            | PredicateKind::Outlives(_)
            | PredicateKind::Agreement(_)
            | PredicateKind::LinearEffect(_) => {}
        }
    }
}

#[cfg(test)]
mod test;
