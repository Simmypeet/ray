use rayc_hash::FxHashSet;
use rayc_semantic_element::coroutine_marker::CoroutineMarker;
use rayc_solver::{
    explain::{ExplainedGoal, LinearityRequiredBy, RequiredBy},
    solver::InstanceResolutionError,
};
use rayc_type::{
    subst::Subst,
    ty::{
        Ty, TyKind,
        effect_row::{EffectRow, Guard, LabelOrType},
        inference::Inference,
    },
};

use super::{CauseID, ConstraintSolver, provenance::RootCauseOrigin, solve::ConstraintError};
use crate::diagnostic::{
    ConflictingInstance, Diagnostic, NonLinearOperationHandler, UndecidedEffect, UnsatisfiedGoal,
    UnsatisfiedWhereClauseObligation,
};

/// A failed constraint, or a flow with the flows that carried what it can't
/// allow.
struct Failure {
    cause_id: CauseID,
    carried_by: Vec<CauseID>,
}

/// What solving the constraints of a body found.
#[derive(Debug)]
pub struct SolvedConstraints {
    pub diagnostics: Vec<Diagnostic>,
    pub waiting_flows: Vec<WaitingFlowDiagnostic>,
    pub coroutine_markers: Vec<CoroutineMarker>,
    pub subst: Subst,
}

/// A flow left undecided, with the types it doesn't know.
#[derive(Debug)]
pub struct WaitingFlowDiagnostic {
    pub diagnostic: UndecidedEffect,
    pub undetermined: FxHashSet<Inference>,
}

impl ConstraintSolver {
    /// Reports each root cause of `failures` once, effect rows first.
    async fn failure_diagnostics(&mut self, failures: Vec<Failure>) -> Vec<Diagnostic> {
        let mut reported = FxHashSet::default();
        let mut effects = Vec::new();
        let mut others = Vec::new();

        for failure in failures {
            let primary_root_id = self.primary_root_cause_id(failure.cause_id);
            if !reported.insert(primary_root_id) {
                continue;
            }

            let Some(diagnostic) =
                self.root_cause_diagnostic(primary_root_id, failure.carried_by).await
            else {
                continue;
            };

            if matches!(diagnostic, Diagnostic::IncompatibleEffectRows(_)) {
                effects.push(diagnostic);
            } else {
                others.push(diagnostic);
            }
        }

        effects.extend(others);
        effects
    }

    async fn root_cause_diagnostic(
        &mut self,
        primary_root_id: CauseID,
        carried_by: Vec<CauseID>,
    ) -> Option<Diagnostic> {
        match self.latest_root_origin(primary_root_id).await {
            RootCauseOrigin::TraitRefCheck(check) => {
                Some(Diagnostic::from(rayc_resolution::Diagnostic::TraitRefCheck(check)))
            }
            RootCauseOrigin::PredicateObligation(predicate) => {
                // The final substitution is applied, so a marker goal is
                // explained by the chain of premises that makes it fail.
                let (predicate, symbol_id, span) = predicate.into_parts();
                let unsatisfied =
                    self.explain_unsatisfied_predicate(predicate, symbol_id, span).await;
                Some(Diagnostic::UnsatisfiedWhereClauseObligation(
                    UnsatisfiedWhereClauseObligation::new(unsatisfied),
                ))
            }
            RootCauseOrigin::InstanceResolve { trait_ref, span } => {
                // A goal left over when inference ends still has
                // inference variables, so it is not ready.
                let error = self
                    .error_for_root_cause(primary_root_id)
                    .cloned()
                    .unwrap_or(ConstraintError::InstanceResolve(InstanceResolutionError::NotReady));

                match error {
                    ConstraintError::InstanceResolve(error) => {
                        let failure = self.explain_instance(trait_ref, &error).await?;

                        Some(Diagnostic::UnsatisfiedGoal(UnsatisfiedGoal::new(ExplainedGoal::new(
                            span,
                            RequiredBy::ImplicitInstance,
                            failure,
                        ))))
                    }

                    ConstraintError::TyRelate(error) => Some(
                        ConflictingInstance::builder()
                            .span(span)
                            .trait_ref(trait_ref)
                            .error(error)
                            .build()
                            .into(),
                    ),

                    ConstraintError::Unsatisfied => {
                        unreachable!("a predicate is never derived from instance resolution")
                    }
                }
            }

            RootCauseOrigin::Subtype(origin) => {
                Some(Diagnostic::ResidualSubtype(origin.into_residual_subtype()))
            }

            RootCauseOrigin::EffectFlow(origin) => {
                let related_sites = self.effect_sites(primary_root_id, carried_by).await;

                Some(Diagnostic::IncompatibleEffectRows(
                    origin.into_incompatible_effect_rows(related_sites),
                ))
            }

            RootCauseOrigin::AgreementCheck(check) => {
                (!check.predicate().contains_non_lifetime_inference())
                    .then_some(Diagnostic::EffectRowsMayNotAgree(check))
            }

            // a row left undecided has unknown types, which are reported
            RootCauseOrigin::HandlerLinearity(origin) => {
                let (predicate, operation, span) = origin.into_parts();
                let required_by = LinearityRequiredBy::OperationHandler { operation };
                self.explain_linear_effect(predicate, required_by, span).await.map(|unsatisfied| {
                    Diagnostic::NonLinearOperationHandler(NonLinearOperationHandler::new(
                        unsatisfied,
                    ))
                })
            }
        }
    }

    /// Reports the flows inference ended without deciding, each with the
    /// types it doesn't know.
    async fn waiting_flow_diagnostics(&mut self) -> Vec<WaitingFlowDiagnostic> {
        let mut reported = FxHashSet::default();
        let mut diagnostics = Vec::new();

        for flow in self.flow_solver.take_waiting() {
            if !reported.insert(self.primary_root_cause_id(flow.cause_id)) {
                continue;
            }

            // shown as they were when the flow stopped, before rows closed
            let handlers = EffectRow::new_effect_row(
                flow.handlers
                    .iter()
                    .map(|label| (LabelOrType::Label((**label).clone()), Guard::new())),
                self.engine(),
            )
            .await;
            let rows = [&flow.lesser, &handlers, &flow.greater];

            // the erroneous type was reported where it was written
            if rows.iter().any(|row| row.contains_error()) {
                continue;
            }

            let mut undetermined = FxHashSet::default();
            for row in rows {
                undetermined.extend(
                    Ty::interned_recursive_iter(row)
                        .filter_map(|ty| ty.as_inference().copied())
                        .filter(|inference| inference.kind() == TyKind::Star),
                );
            }

            // otherwise only the rows it could go to are unknown
            let unknown_types = rows
                .into_iter()
                .flat_map(Ty::interned_recursive_iter)
                .filter_map(|ty| ty.as_inference())
                .any(|inference| inference.kind() != TyKind::EffectRow);

            let diagnostic = UndecidedEffect::builder()
                .lesser(flow.lesser)
                .handlers(handlers)
                .greater(flow.greater)
                .unknown_types(unknown_types)
                .span(self.root_span(flow.cause_id))
                .build();
            diagnostics.push(WaitingFlowDiagnostic { diagnostic, undetermined });
        }

        diagnostics
    }

    #[must_use]
    pub async fn finish_constraint_solver(mut self) -> SolvedConstraints {
        let failed = self
            .constraint_set
            .failed_causes()
            .chain(self.implicit_instances.causes())
            .map(|cause_id| Failure { cause_id, carried_by: Vec::new() });
        let not_allowed = self.flow_solver.not_allowed().map(|flow| Failure {
            cause_id: flow.cause_id(),
            carried_by: flow.carried_by().collect(),
        });

        let failures = failed.chain(not_allowed).collect::<Vec<_>>();

        let diags = self.failure_diagnostics(failures).await;
        let waiting_flows = self.waiting_flow_diagnostics().await;

        SolvedConstraints {
            diagnostics: diags,
            waiting_flows,
            coroutine_markers: self.constraint_set.into_coroutine_markers(),
            subst: self.infer_ctx.into_subst(),
        }
    }
}
