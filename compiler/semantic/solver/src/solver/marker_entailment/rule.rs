use rayc_semantic_element::{
    all_marker_implementations::get_all_marker_implementations,
    marker_implementation::get_marker_implementation,
};
use rayc_symbol::{
    GlobalSymbolID,
    core_item::{CoreItem, get_core_item},
    syntax::is_linear_type,
};
use rayc_type::{
    constraint::outlives::OutlivesConstraints,
    subst::Substitutable,
    ty::{InferenceConstraint, Mutability},
    where_clause::{MarkerPredicate, PredicateKind, get_declared_where_clause},
};

use crate::{
    Solver,
    explain::{BuiltInMarkerRule, StructuralComponent},
};

#[derive(Debug)]
pub(super) enum MarkerRule {
    Holds(OutlivesConstraints),

    /// The compiler rejects the goal, whatever the givens say.
    BuiltIn(BuiltInMarkerRule),

    /// An explicit marker implementation applies, and the goal holds when
    /// its premises do.
    Explicit {
        implementation_id: GlobalSymbolID,
        premises: Vec<PredicateKind>,
    },

    /// A negative marker implementation excludes the type.
    Negative(GlobalSymbolID),

    /// No explicit implementation applies, and the goal holds when every
    /// value the type stores satisfies the marker.
    Structural(Vec<(StructuralComponent, MarkerPredicate)>),

    /// No rule applies to the type.
    Opaque,

    /// The rule depends on what an inference variable is bound to.
    Deferred,

    /// The saved locals of the coroutine are hidden, since querying them could
    /// be cyclic.
    CoroutineHidden,
}

impl Solver {
    /// Returns the rule that decides `goal` when no given provides it.
    ///
    /// Marker implementation heads are a type constructor applied to distinct
    /// variables, so only an unknown constructor leaves the rule deferred.
    pub(super) async fn implementation_rule(&mut self, goal: &MarkerPredicate) -> MarkerRule {
        let implementor = goal.implementor();

        if implementor.as_inference().is_some()
            || (implementor.is_projection() && implementor.contains_non_lifetime_inference())
        {
            return MarkerRule::Deferred;
        }

        if let Some(rule) = self.explicit_marker_rule(goal).await {
            return rule;
        }

        // Without an explicit rule, synthesize the auto-trait rule from the
        // values stored by the type. Empty structural types prove immediately.
        self.structural_fields(goal).await
    }

    /// Returns the rule of a `Copy` goal whose answer the compiler fixes, or
    /// `None` to leave it to givens, explicit rules and structural inference.
    pub(super) async fn built_in_copy_rule(&self, goal: &MarkerPredicate) -> Option<MarkerRule> {
        if goal.marker_id() != self.engine().get_core_item(CoreItem::Copy).await {
            return None;
        }

        // Every type a numeric inference can be bound to is `Copy`.
        if let Some(inference) = goal.implementor().as_inference()
            && inference.constraint() == InferenceConstraint::Numeric
        {
            return Some(MarkerRule::Holds(OutlivesConstraints::new()));
        }

        // A linear value must be consumed exactly once, so copying it is never
        // allowed. Types containing it are rejected structurally.
        if let Some(adt_id) = goal.implementor().as_adt_id()
            && self.engine().is_linear_type(adt_id).await
        {
            return Some(MarkerRule::BuiltIn(BuiltInMarkerRule::LinearTypeNotCopy));
        }

        // A coroutine type is never `Copy`, even when a given says so: a copy
        // of a suspended coroutine could be resumed twice, and would still
        // point into the original where a saved local borrows another.
        if goal.implementor().as_coroutine_view().is_some() {
            return Some(MarkerRule::BuiltIn(BuiltInMarkerRule::CoroutineNotCopy));
        }

        // `Copy` for references is built in: a shared reference is always
        // `Copy`, and a unique one never is.
        goal.implementor().as_reference_view().map(|reference| match reference.mutability() {
            Mutability::Immutable => MarkerRule::Holds(OutlivesConstraints::new()),
            Mutability::Mutable => MarkerRule::BuiltIn(BuiltInMarkerRule::UniqueReferenceNotCopy),
        })
    }

    async fn explicit_marker_rule(&mut self, goal: &MarkerPredicate) -> Option<MarkerRule> {
        let engine = self.engine().clone();
        let target_id = self.site().target_id;
        let implementations =
            engine.get_all_marker_implementations(goal.marker_id(), target_id).await;

        for symbol_id in implementations.iter().copied() {
            let implementation = engine.get_marker_implementation(symbol_id).await;

            let Some(subst) = self
                .simple_head_match(implementation.implementor().clone(), goal.implementor().clone())
                .await
            else {
                continue;
            };

            if implementation.is_negative() {
                return Some(MarkerRule::Negative(symbol_id));
            }

            // we use "declared" where-clause to faithfully only uses marker
            // predicates that user really written.
            let clause = engine.get_declared_where_clause(symbol_id).await;
            let mut premises = Vec::new();
            for predicate in clause.predicates() {
                premises.push(predicate.kind().apply_subst_or_clone(&subst, self.engine()).await);
            }

            return Some(MarkerRule::Explicit { implementation_id: symbol_id, premises });
        }

        None
    }
}
