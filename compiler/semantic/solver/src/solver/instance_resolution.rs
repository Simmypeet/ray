//! Implicit-instance resolution, with search state shared across every root
//! resolved by one [`Solver`].

use rayc_symbol::GlobalSymbolID;
use rayc_type::{
    poly_var::{GlobalPolyVarID, get_poly_var_map},
    subst::{Subst, Substitutable},
    trait_ref::TraitRef,
    ty::{Ty, args::Args},
    where_clause::get_where_clause,
};

mod built_in;
mod candidates;
mod error;
mod explain;
mod lexical;
mod ranking;
mod resolved;

use candidates::InstanceCandidate;
use error::InstanceCandidateFailure;
pub use error::{
    InstanceResolutionCycle, InstanceResolutionError, InstanceResolutionFrame,
    InstanceResolutionLimit,
};
use explain::InstanceRecorder;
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
    recorder: Option<InstanceRecorder>,
}

impl InstanceResolutionState {
    #[must_use]
    pub fn new(limits: InstanceResolutionLimits) -> Self {
        Self {
            max_candidate_visits: limits.max_candidate_visits,
            remaining_candidate_visits: limits.max_candidate_visits,
            goals: GoalStack::new(limits.max_depth),
            recorder: None,
        }
    }

    const fn recorder(&mut self) -> Option<&mut InstanceRecorder> { self.recorder.as_mut() }

    fn start_recording(&mut self) {
        assert!(self.goals.is_empty(), "a goal is recorded between root goals");
        self.goals.forget(Result::is_ok);
        self.recorder = Some(InstanceRecorder::default());
    }

    const fn stop_recording(&mut self) -> InstanceRecorder {
        self.recorder.take().expect("recording must have started")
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
                if let Some(recorder) = &mut self.recorder {
                    let path = self.goals.frames_from(start);
                    let path = Self::with_entered(path, goal, introduced_by);
                    recorder.cycle(InstanceResolutionCycle::new(path));
                }
                return Err(InstanceResolutionError::Failed);
            }
            Entered::TooDeep => {
                let recent_goals = Self::with_entered(self.goals.frames(), goal, introduced_by);
                let limit = InstanceResolutionLimit::Depth { limit: self.goals.max_depth() };
                if let Some(recorder) = &mut self.recorder {
                    recorder.limit(limit, &recent_goals);
                }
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
            if let Some(recorder) = &mut self.recorder {
                recorder.limit(limit, &recent_goals);
            }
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
        self.resolve_instance_from(required, None).await
    }

    pub(crate) async fn resolve_instance_from(
        &mut self,
        required: TraitRef,
        introduced_by: Option<Step>,
    ) -> InstanceResolutionResult {
        if let Some(recorder) = self.instance_resolution.recorder() {
            recorder.open();
        }

        // Normalizing the requirement through a given equality that matches
        // it modulo lifetimes relates those lifetimes. The resolution relies
        // on that normalization, so it requires the constraints too.
        let (required, normalization_outlives) = self.normalize_with_outlives(&required).await;
        let result = self
            .resolve_normalized_instance(required, introduced_by)
            .await
            .map(|resolved| resolved.with_outlives(normalization_outlives));

        if let Some(recorder) = self.instance_resolution.recorder() {
            recorder.close(introduced_by, &result);
        }

        result
    }

    async fn resolve_normalized_instance(
        &mut self,
        required: TraitRef,
        introduced_by: Option<Step>,
    ) -> InstanceResolutionResult {
        // A dictionary that its type alone determines is resolved without
        // waiting for the rest of the requirement to be inferred.
        if let Some(resolution) = self.resolve_early_built_in_instance(&required).await {
            return resolution;
        }

        // Lifetimes never decide which instance is selected.
        if required.contains_non_lifetime_inference() {
            self.record_instance(|recorder| recorder.not_ready(&required));
            return Err(InstanceResolutionError::NotReady);
        }
        if required.contains_error() {
            self.record_instance(|recorder| recorder.contains_error(&required));
            return Err(InstanceResolutionError::ContainsError);
        }

        let active = match self.instance_resolution.enter_goal(required.clone(), introduced_by)? {
            EnteredInstanceGoal::Memoized(result) => {
                if result.is_err() {
                    self.record_instance(|recorder| recorder.memoized(&required));
                }

                return result;
            }

            EnteredInstanceGoal::Active(active) => active,
        };
        self.record_instance(|recorder| recorder.searched(&required));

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

        for candidate in candidates {
            let instance_id = candidate.instance_id();
            match self.resolve_candidate(candidate).await {
                Ok(resolved) => viable.push(ViableInstance::new(instance_id, resolved)),
                Err(failure) => {
                    if let Some(err) = failure.as_limit_error() {
                        return Err(err.clone());
                    }

                    self.record_instance(|recorder| {
                        recorder.candidate_failed(instance_id, &failure);
                    });
                }
            }
        }

        // has no viable candidates at all; a candidate that failed due to a
        // cycle is reported among the others
        if viable.is_empty() {
            self.record_instance(|recorder| recorder.candidates_failed(required));
            return Err(InstanceResolutionError::Failed);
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

                let resolved = self
                    .resolve_instance_from(required, Some(step))
                    .await
                    .map_err(InstanceCandidateFailure::UnsatisfiedGiven)?;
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
        let where_clause = self.engine().get_where_clause(instance_id).await;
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
