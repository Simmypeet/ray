use rayc_hash::FxHashSet;
use rayc_lexical::tree::RelativeSpan;
use rayc_qbice::TrackedEngine;
use rayc_resolution::{Obligation, WfCheck};
use rayc_target::TargetID;
use rayc_type::where_clause::PredicateKind;

use super::fixed_point::InferredSets;

/// Gathers the predicates that header obligations imply.
pub(super) struct ImpliedCollector<'x> {
    engine: &'x TrackedEngine,

    /// The fixed point being computed, whose sets stand in for the query.
    in_progress: Option<(TargetID, &'x InferredSets)>,

    parts: Vec<(PredicateKind, RelativeSpan)>,
    seen: FxHashSet<PredicateKind>,
}

impl<'x> ImpliedCollector<'x> {
    pub(super) fn new(engine: &'x TrackedEngine) -> Self {
        Self { engine, in_progress: None, parts: Vec::new(), seen: FxHashSet::default() }
    }

    pub(super) fn in_fixed_point(
        engine: &'x TrackedEngine,
        target_id: TargetID,
        sets: &'x InferredSets,
    ) -> Self {
        Self { in_progress: Some((target_id, sets)), ..Self::new(engine) }
    }

    pub(super) async fn collect(&mut self, obligation: &Obligation) {
        match obligation {
            Obligation::ReferenceWf(check) => {
                self.push(PredicateKind::Outlives(check.predicate()), check.span());
            }
            Obligation::Agreement(check) => {
                self.push(PredicateKind::Agreement(check.predicate().clone()), check.span());
            }
            Obligation::WfCheck(check) => self.collect_wf_check(check).await,
            Obligation::TraitRefCheck(_) => {}
        }
    }

    async fn collect_wf_check(&mut self, check: &WfCheck) {
        let target = check.symbol_id();
        let Some((target_id, sets)) = self.in_progress else {
            for kind in check.implied_predicates(self.engine).await {
                self.push(kind, check.span());
            }
            return;
        };

        if let Some(set) = sets.get(&target) {
            for kind in set.keys() {
                let kind = check.instantiate(kind, self.engine).await;
                self.push(kind, check.span());
            }
        } else if target.target_id != target_id {
            for kind in check.implied_predicates(self.engine).await {
                self.push(kind, check.span());
            }
        }
    }

    fn push(&mut self, kind: PredicateKind, span: RelativeSpan) {
        if self.seen.insert(kind.clone()) {
            self.parts.push((kind, span));
        }
    }

    pub(super) fn into_parts(self) -> Vec<(PredicateKind, RelativeSpan)> { self.parts }
}
