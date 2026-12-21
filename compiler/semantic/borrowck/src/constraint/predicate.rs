use rayc_ir::cfg::Point;
use rayc_lexical::tree::RelativeSpan;
use rayc_symbol::GlobalSymbolID;
use rayc_type::{
    constraint::outlives::OutlivesConstraints,
    outlives::OutlivesComponent,
    subst::{Subst, Substitutable},
    ty::Ty,
    variance::Variance,
    where_clause::{OutlivesPredicate, PredicateKind, get_ambient_predicates},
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

            PredicateKind::Agreement(agreement) => {
                let outlives = self.solver.agreement_outlives(agreement).await;
                self.collect_entailment(point, outlives);
            }

            PredicateKind::Marker(marker) => {
                let entailment = self.solver.entails_marker_predicate(marker.clone()).await;
                self.collect_entailment(point, entailment.into_outlives());
            }

            PredicateKind::LinearEffect(linear) => {
                let entailment = self.solver.entails_linear_effect(linear).await;
                self.collect_entailment(point, entailment.into_outlives());
            }
        }
    }

    /// Adds, at `point`, the lifetime relations under which a predicate holds.
    fn collect_entailment(&mut self, point: Point, outlives: Option<OutlivesConstraints>) {
        // Type checking reports a predicate that doesn't hold.
        let Some(outlives) = outlives else { return };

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
