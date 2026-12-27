//! The state marker goals share, and entering a goal through it.

use rayc_type::where_clause::MarkerPredicate;

use super::{MarkerEntailment, Strength};
use crate::{
    Solver,
    explain::Step,
    solver::goal_stack::{ActiveGoal, DEFAULT_MAX_DEPTH, Entered, GoalStack},
};

#[derive(Debug)]
pub(super) enum EnteredMarkerGoal {
    Answered(MarkerEntailment),
    Active(ActiveGoal<MarkerPredicate>),
}

/// Whether the solver may query the saved locals of its site's coroutines, or
/// leaves goals that need them to a later solver.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum CoroutineSavedLocalsVisibility {
    /// The solver is allowed to query for the saved locals of the coroutine.
    #[default]
    Visible,

    /// The solver shouldn't query for the saved locals of the coroutine.
    Hidden,
}

/// State shared by marker goals solved with the same givens.
#[derive(Debug)]
pub(crate) struct MarkerEntailmentState {
    goals: GoalStack<MarkerPredicate, MarkerEntailment, Strength>,
    pub(super) visibility: CoroutineSavedLocalsVisibility,

    /// Whether answers carry why they don't hold.
    explaining: bool,
}

impl MarkerEntailmentState {
    #[must_use]
    pub fn new(visibility: CoroutineSavedLocalsVisibility) -> Self {
        Self { goals: GoalStack::new(DEFAULT_MAX_DEPTH), visibility, explaining: false }
    }

    pub(super) fn enter_goal(
        &mut self,
        goal: MarkerPredicate,
        introduced_by: Option<Step>,
    ) -> EnteredMarkerGoal {
        match self.goals.enter(goal, introduced_by) {
            Entered::Memoized(answer) => EnteredMarkerGoal::Answered(answer),

            // a repeated goal reads the provisional answer of the goal it
            // repeats: `Holds` for a coinductive proof, only lowered after;
            // the repeated goal collects the lifetime relations itself
            Entered::Repeated(start) => {
                let provisional = self.goals.provisional(start, Strength::Holds);
                EnteredMarkerGoal::Answered(provisional.into_unexplained())
            }

            Entered::TooDeep => EnteredMarkerGoal::Answered(Strength::Overflow.into_unexplained()),
            Entered::Active(active) => EnteredMarkerGoal::Active(active),
        }
    }

    #[must_use]
    pub(super) const fn explaining(&self) -> bool { self.explaining }

    /// Explains the answers from now on, solving the memoized ones that don't
    /// hold again.
    pub(super) fn start_explaining(&mut self) {
        assert!(self.goals.is_empty(), "a marker goal is explained between root goals");
        self.goals.forget(MarkerEntailment::holds);
        self.explaining = true;
    }

    /// Stops explaining, forgetting the explained answers.
    pub(super) fn stop_explaining(&mut self) {
        self.goals.forget(MarkerEntailment::holds);
        self.explaining = false;
    }

    #[must_use]
    pub(super) const fn max_depth(&self) -> usize { self.goals.max_depth() }
}

impl Solver {
    /// Evaluates a normalized goal, entered through `introduced_by`.
    pub(super) async fn evaluate_marker_goal(
        &mut self,
        goal: MarkerPredicate,
        introduced_by: Option<Step>,
    ) -> MarkerEntailment {
        let active = match self.marker_entailment.enter_goal(goal.clone(), introduced_by) {
            EnteredMarkerGoal::Answered(answer) => return answer,
            EnteredMarkerGoal::Active(active) => active,
        };

        // Keep the cyclic root on the stack while revising its provisional
        // result. It is complete only when one evaluation reproduces that
        // value.
        loop {
            let answer = Box::pin(self.prove_active_marker_goal(&goal)).await;
            if self.marker_entailment.goals.revise(&active, &answer.strength()) {
                continue;
            }

            self.marker_entailment.goals.complete(active, answer.clone());
            return answer;
        }
    }
}
