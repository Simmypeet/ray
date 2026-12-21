use rayc_ir::cfg::Point;
use rayc_lexical::tree::RelativeSpan;
use rayc_symbol::GlobalSymbolID;
use rayc_type::{
    outlives::OutlivesComponent,
    subst::{Subst, Substitutable},
    ty::Ty,
    variance::Variance,
    where_clause::{AgreementPredicate, OutlivesPredicate, PredicateKind, get_ambient_predicates},
};

use super::ConstraintCollector;

impl ConstraintCollector<'_> {
    pub(super) async fn collect_where_clause(
        &mut self,
        point: Point,
        symbol_id: GlobalSymbolID,
        substitution: &Subst,
    ) {
        let predicates = self.solver.engine().get_ambient_predicates(symbol_id).await;

        for predicate in predicates.iter() {
            let predicate =
                predicate.apply_subst_or_clone(substitution, self.solver.engine()).await;
            self.collect_predicate(point, &predicate).await;
        }
    }

    pub(super) async fn collect_predicate(&mut self, point: Point, predicate: &PredicateKind) {
        match predicate {
            PredicateKind::AssociatedTypeEquality(equality) => {
                self.relate(point, equality.left(), equality.right(), Variance::Invariant).await;
            }

            PredicateKind::Outlives(outlives) => self.collect_outlives(point, outlives).await,

            PredicateKind::Agreement(agreement) => self.collect_agreement(point, agreement).await,

            // marker predicates never require outlive constraints, so we skip :-P
            // linearity is lifetime-erased
            PredicateKind::Marker(_) | PredicateKind::LinearEffect(_) => {}
        }
    }

    /// Adds, at `point`, the lifetime relations under which the givens prove
    /// the instantiated `agreement`.
    async fn collect_agreement(&mut self, point: Point, agreement: &AgreementPredicate) {
        // Type checking reports an agreement the givens don't prove.
        let Some(outlives) = self.solver.agreement_outlives(agreement).await else {
            return;
        };

        for constraint in outlives.iter() {
            self.constraints.add(point, constraint);
        }
    }

    pub(super) async fn collect_outlives(&mut self, point: Point, predicate: &OutlivesPredicate) {
        self.collect_outlives_blaming(point, predicate, None).await;
    }

    /// As [`Self::collect_outlives`], blaming the source `blame` when there is
    /// one.
    pub(super) async fn collect_outlives_blaming(
        &mut self,
        point: Point,
        predicate: &OutlivesPredicate,
        blame: Option<RelativeSpan>,
    ) {
        // Normalizing the subject may use a given equality that matches it
        // up to lifetimes, which then requires those lifetimes to be equal.
        let (subject, outlives) = self.solver.normalize_with_outlives(predicate.lesser()).await;
        for constraint in outlives.iter() {
            self.constraints.add_blaming(point, constraint, blame);
        }

        for component in Ty::outlives_components(&subject, self.solver.engine()).await {
            match component {
                OutlivesComponent::Region(region) => {
                    self.constraints.add_blaming(
                        point,
                        &OutlivesPredicate::new(region, predicate.greater().clone()),
                        blame,
                    );
                }

                // Only the outlives environment can tell whether a type
                // parameter or a projection outlives `bound`.
                OutlivesComponent::Opaque(subject) => {
                    self.constraints.add_type_test(
                        point,
                        subject,
                        predicate.greater().clone(),
                        blame,
                    );
                }
            }
        }
    }
}
