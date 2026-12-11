//! Implicit-instance resolution, with search state shared across every root
//! resolved by one [`Solver`].

use rayc_symbol::GlobalSymbolID;
use rayc_type::{
    poly_var::{GlobalPolyVarID, get_poly_var_map},
    subst::{Subst, Substitutable},
    trait_ref::TraitRef,
    ty::{Ty, args::Args},
    where_clause::get_where_clause_with_implied_bounds,
};

mod built_in;
mod candidates;
mod error;
mod lexical;
mod ranking;
mod resolved;

use candidates::InstanceCandidate;
use error::InstanceCandidateFailure;
pub use error::{
    Explained, InstanceResolutionCycle, InstanceResolutionError, InstanceResolutionFrame,
    InstanceResolutionLimit,
};
use lexical::LexicalResolution;
use ranking::ViableInstance;
use resolved::extend_unique_obligations;
pub use resolved::{InstanceResolutionObligation, InstanceResolutionResult, ResolvedInstance};

use crate::{
    Solver,
    explain::Step,
    solver::goal_stack::{ActiveGoal, DEFAULT_MAX_DEPTH, Entered, GoalStack},
};

/// The initial maximum number of global candidates tried in one root search.
pub const DEFAULT_MAX_CANDIDATE_VISITS: usize = 4096;

/// Limits that guarantee termination of instance resolution.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InstanceResolutionLimits {
    max_depth: usize,
    max_candidate_visits: usize,
}

impl InstanceResolutionLimits {
    #[must_use]
    pub const fn new(max_depth: usize, max_candidate_visits: usize) -> Self {
        Self { max_depth, max_candidate_visits }
    }
}

impl Default for InstanceResolutionLimits {
    fn default() -> Self { Self::new(DEFAULT_MAX_DEPTH, DEFAULT_MAX_CANDIDATE_VISITS) }
}

/// The result of attempting to enter a canonical goal.
#[derive(Debug, PartialEq, Eq)]
enum EnteredInstanceGoal {
    Memoized(InstanceResolutionResult),
    Active(ActiveGoal<TraitRef>),
}

/// State shared by the complete recursive proof attempt for one body.
#[derive(Debug)]
pub(crate) struct InstanceResolutionState {
    max_candidate_visits: usize,
    remaining_candidate_visits: usize,
    goals: GoalStack<TraitRef, InstanceResolutionResult>,

    /// Whether failures carry why they failed.
    explaining: bool,
}

impl InstanceResolutionState {
    #[must_use]
    pub fn new(limits: InstanceResolutionLimits) -> Self {
        Self {
            max_candidate_visits: limits.max_candidate_visits,
            remaining_candidate_visits: limits.max_candidate_visits,
            goals: GoalStack::new(limits.max_depth),
            explaining: false,
        }
    }

    const fn explaining(&self) -> bool { self.explaining }

    /// Explains the failures from now on, resolving the memoized ones again.
    fn start_explaining(&mut self) {
        assert!(self.goals.is_empty(), "a goal is explained between root goals");
        self.goals.forget(Result::is_ok);
        self.explaining = true;
    }

    /// Stops explaining, forgetting the explained failures.
    fn stop_explaining(&mut self) {
        self.goals.forget(Result::is_ok);
        self.explaining = false;
    }

    /// Returns a cached completion, diagnoses an exact cycle, or pushes the
    /// canonical goal onto the active stack.
    fn enter_goal(
        &mut self,
        goal: TraitRef,
        introduced_by: Option<Step>,
    ) -> Result<EnteredInstanceGoal, InstanceResolutionError> {
        let active = match self.goals.enter(goal.clone(), introduced_by) {
            Entered::Memoized(resolution) => return Ok(EnteredInstanceGoal::Memoized(resolution)),
            Entered::Repeated(start) => {
                let cycle = self.explaining.then(|| {
                    let path = self.goals.frames_from(start);
                    Explained::cycle(InstanceResolutionCycle::new(Self::with_entered(
                        path,
                        goal,
                        introduced_by,
                    )))
                });
                return Err(InstanceResolutionError::Failed(cycle));
            }
            Entered::TooDeep => {
                let recent_goals = Self::with_entered(self.goals.frames(), goal, introduced_by);
                let limit = InstanceResolutionLimit::Depth { limit: self.goals.max_depth() };
                return Err(InstanceResolutionError::Limit { limit, recent_goals });
            }
            Entered::Active(active) => active,
        };

        // each root search gets a fresh budget of candidate visits
        if active.is_root() {
            self.remaining_candidate_visits = self.max_candidate_visits;
        }

        Ok(EnteredInstanceGoal::Active(active))
    }

    /// The diagnostic frames of `frames`, followed by the goal being entered.
    fn with_entered<'s>(
        frames: impl Iterator<Item = (&'s TraitRef, Option<Step>)>,
        goal: TraitRef,
        introduced_by: Option<Step>,
    ) -> Vec<InstanceResolutionFrame> {
        frames
            .map(|(goal, introduced_by)| InstanceResolutionFrame::new(goal.clone(), introduced_by))
            .chain(std::iter::once(InstanceResolutionFrame::new(goal, introduced_by)))
            .collect()
    }

    /// Consumes one unit of shared candidate fuel before a global head is
    /// tried.
    fn visit_candidate(
        &mut self,
        candidate: GlobalSymbolID,
    ) -> Result<(), InstanceResolutionError> {
        assert!(!self.goals.is_empty(), "candidate visits require an active goal");
        if self.remaining_candidate_visits == 0 {
            self.goals.stop_memoizing();
            let limit = InstanceResolutionLimit::CandidateVisits {
                limit: self.max_candidate_visits,
                candidate,
            };
            let recent_goals = self
                .goals
                .frames()
                .map(|(goal, introduced_by)| {
                    InstanceResolutionFrame::new(goal.clone(), introduced_by)
                })
                .collect::<Vec<_>>();
            return Err(InstanceResolutionError::Limit { limit, recent_goals });
        }

        self.remaining_candidate_visits -= 1;
        Ok(())
    }
}

impl Solver {
    /// Resolves a ground trait requirement to a dictionary term and the
    /// instantiated predicates required by its proof tree.
    pub async fn resolve_instance(&mut self, required: TraitRef) -> InstanceResolutionResult {
        self.resolve_instance_from(&required, None).await
    }

    pub(crate) async fn resolve_instance_from(
        &mut self,
        required: &TraitRef,
        introduced_by: Option<Step>,
    ) -> InstanceResolutionResult {
        let (required, normalization_outlives) = self.normalize_with_outlives(required).await;
        self.resolve_normalized_instance(required, introduced_by)
            .await
            .map(|resolved| resolved.with_outlives(normalization_outlives))
    }

    async fn resolve_normalized_instance(
        &mut self,
        required: TraitRef,
        introduced_by: Option<Step>,
    ) -> InstanceResolutionResult {
        if let Some(resolution) = self.resolve_early_built_in_instance(&required).await {
            return resolution;
        }

        if required.contains_non_lifetime_inference() {
            return Err(InstanceResolutionError::NotReady);
        }
        if required.contains_error() {
            return Err(InstanceResolutionError::ContainsError);
        }

        let active = match self.instance_resolution.enter_goal(required.clone(), introduced_by)? {
            EnteredInstanceGoal::Memoized(result) => return result,
            EnteredInstanceGoal::Active(active) => active,
        };

        let result = self.search_active_goal(&required).await;
        self.instance_resolution.goals.complete(active, result.clone());
        result
    }

    pub(crate) fn visit_instance_candidate(
        &mut self,
        candidate: GlobalSymbolID,
    ) -> Result<(), InstanceResolutionError> {
        self.instance_resolution.visit_candidate(candidate)
    }

    pub async fn search_active_goal(&mut self, required: &TraitRef) -> InstanceResolutionResult {
        // The compiler decides the dictionary of some types with a known
        // constructor, before lexical lookup.
        if let Some(resolution) = self.resolve_built_in_instance(required).await {
            return resolution;
        }

        // Lexical evidence is the nearest dictionary for ordinary requirements.
        match lexical::resolve(self, required).await {
            Ok(LexicalResolution::NotFound) => {}
            Ok(LexicalResolution::Resolved { term, outlives }) => {
                return Ok(ResolvedInstance::new(term, Vec::new(), outlives));
            }
            Err(error) => return Err(error),
        }

        let candidates = match candidates::collect(self, required).await {
            Ok(candidates) => candidates,
            Err(error) => return Err(error),
        };
        let mut viable = Vec::new();
        let mut failures = self.candidate_failures();

        for candidate in candidates {
            let instance_id = candidate.instance_id();
            match self.resolve_candidate(candidate).await {
                Ok(resolved) => viable.push(ViableInstance::new(instance_id, resolved)),
                Err(failure) => match failure.try_into_limit_error() {
                    Ok(limit) => return Err(limit),
                    Err(failure) => failures.push(instance_id, failure),
                },
            }
        }

        // has no viable candidates at all; a candidate that failed due to a
        // cycle is reported among the others
        if viable.is_empty() {
            return Err(failures.into_error(required));
        }

        ranking::select(self, required, viable).await
    }

    async fn resolve_candidate(
        &mut self,
        candidate: InstanceCandidate,
    ) -> Result<ResolvedInstance, InstanceCandidateFailure> {
        let (mut subst, mut outlives, instance_id, pending_given_parameters) =
            candidate.into_parts();

        let parameters = self.engine().get_poly_var_map(instance_id).await;
        let mut obligations = Vec::new();

        Box::pin(async {
            for parameter_id in pending_given_parameters {
                let global_parameter_id = GlobalPolyVarID::new(instance_id, parameter_id);
                let required = parameters
                    .trait_ref_of(parameter_id)
                    .expect("a pending given parameter must have an instance requirement")
                    .apply_subst_or_clone(&subst, self.engine())
                    .await;

                let step =
                    Step::NestedInstanceGiven { instance_id, parameter: global_parameter_id };

                let resolved =
                    self.resolve_instance_from(&required, Some(step)).await.map_err(|error| {
                        InstanceCandidateFailure::unsatisfied_given(step, required, error)
                    })?;
                let (argument, nested_obligations, nested_outlives) = resolved.into_parts();

                subst
                    .compose(&Subst::new_singleton(global_parameter_id, argument), self.engine())
                    .await;
                extend_unique_obligations(&mut obligations, nested_obligations);
                outlives = std::mem::take(&mut outlives).union(nested_outlives);
            }

            Ok(())
        })
        .await?;

        let mut arguments = Vec::with_capacity(parameters.len());
        for (parameter_id, _) in parameters.iter() {
            let global_parameter_id = GlobalPolyVarID::new(instance_id, parameter_id);
            let Some(argument) = subst.get(&global_parameter_id).cloned() else {
                return Err(InstanceCandidateFailure::UndeterminedParameter(global_parameter_id));
            };
            arguments.push(argument);
        }

        // Instantiate this candidate's predicates only after every ordinary and
        // given parameter has a selected argument.
        let where_clause = self.engine().get_where_clause_with_implied_bounds(instance_id).await;
        let mut instantiated = Vec::new();
        for predicate in where_clause.predicates() {
            instantiated.push(InstanceResolutionObligation::new(
                instance_id,
                predicate.kind().apply_subst_or_clone(&subst, self.engine()).await,
            ));
        }
        extend_unique_obligations(&mut obligations, instantiated);

        let term =
            Ty::new_instance(instance_id, Args::new(arguments, self.engine()), self.engine());
        Ok(ResolvedInstance::new(term, obligations, outlives))
    }
}

impl Default for InstanceResolutionState {
    fn default() -> Self { Self::new(InstanceResolutionLimits::default()) }
}

#[cfg(test)]
mod test;
