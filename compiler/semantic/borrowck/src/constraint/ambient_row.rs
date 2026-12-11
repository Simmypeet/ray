
use rayc_ir::{cfg::Point, ir_function::IRFunctionID};
use rayc_lexical::tree::RelativeSpan;
use rayc_type::{
    subst::{Subst, Substitutable},
    where_clause::AgreementPredicate,
};

use super::{ConstraintCollector, effect_flow::erase_regions};
use crate::diagnostic::{Diagnostic, EffectsMayNotAgree};

impl ConstraintCollector<'_> {
    pub(super) async fn collect_nested_row_wf(
        &mut self,
        point: Point,
        function_id: IRFunctionID,
        instantiation: &Subst,
    ) {
        if !self.use_effect_row_2().await {
            return;
        }

        let engine = self.solver.engine().clone();
        let span = self.ir.get_function(function_id).span();
        let effect = self.ir.effect_of(function_id, &engine).await;
        let effect = effect.apply_subst_or_clone(instantiation, &engine).await;

        let (row, outlives) = self.solver.normalize_with_outlives(&effect).await;
        for constraint in outlives.iter() {
            self.constraints.add_blaming(point, constraint, Some(span));
        }

        for agreement in AgreementPredicate::well_formedness_of(&row, &engine).await {
            let Some(outlives) = self.solver.agreement_outlives(&agreement).await else {
                self.report_effects_may_not_agree(span, &agreement).await;
                continue;
            };

            for constraint in outlives.iter() {
                self.constraints.add_blaming(point, constraint, Some(span));
            }
        }
    }

    async fn report_effects_may_not_agree(
        &mut self,
        span: RelativeSpan,
        agreement: &AgreementPredicate,
    ) {
        let engine = self.solver.engine();
        let left = erase_regions(agreement.left(), engine).await;
        let right = erase_regions(agreement.right(), engine).await;

        self.diagnostics
            .push(Diagnostic::EffectsMayNotAgree(EffectsMayNotAgree::new(span, left, right)));
    }
}
