//! Saturates given equalities into rewrite rules.

use std::collections::VecDeque;

use qbice::{Decode, Encode, Identifiable, StableHash, storage::intern::Interned};
use rayc_qbice::TrackedEngine;

use super::{Rewrite, RewriteObserver, Rule};
use crate::{
    constraint::outlives::OutlivesConstraints, ty::Ty, where_clause::AssociatedTypeEquality,
};

/// Given equalities saturated into rewrite rules.
#[derive(Debug, Clone, PartialEq, Eq, Default, StableHash, Encode, Decode, Identifiable)]
pub struct SaturatedEqualities {
    rules: Vec<ConditionalRule>,
}

impl SaturatedEqualities {
    pub fn associated_type_equalities(
        &self,
    ) -> impl Iterator<Item = &AssociatedTypeEquality> + Clone {
        self.rules.iter().map(|rule| &rule.equality)
    }
}

/// A rewrite rule, and the lifetime relations it was derived under, which
/// its declaration must state.
#[derive(Debug, Clone, PartialEq, Eq, StableHash, Encode, Decode)]
struct ConditionalRule {
    equality: AssociatedTypeEquality,
    conditional: OutlivesConstraints,
}

impl Rule for ConditionalRule {
    fn left(&self) -> &Interned<Ty> { self.equality.left() }

    fn right(&self) -> &Interned<Ty> { self.equality.right() }
}

/// Collects the lifetime relations that matching [`ConditionalRule`]s needs.
#[derive(Default)]
struct PremiseObserver {
    matched: OutlivesConstraints,
    conditional: OutlivesConstraints,
}

impl RewriteObserver for PremiseObserver {
    type Rule = ConditionalRule;

    fn on_matched(&mut self, rule: &Self::Rule, equal_modulo: OutlivesConstraints) {
        self.matched = std::mem::take(&mut self.matched).union(equal_modulo);
        self.conditional = std::mem::take(&mut self.conditional).union(rule.conditional.clone());
    }
}

impl SaturatedEqualities {
    /// Saturates `equalities`, leaving out those that can never hold.
    pub async fn saturate(
        equalities: impl IntoIterator<Item = AssociatedTypeEquality>,
        engine: &TrackedEngine,
    ) -> Self {
        let mut saturated = Self::default();
        for equality in equalities {
            saturated.add(equality, engine).await;
        }
        saturated
    }

    /// Normalizes `value`, returning the lifetime relations its matches need
    /// and those the matched rules were derived under.
    pub async fn normalize<T: Rewrite + Clone + PartialEq>(
        &self,
        value: &T,
        engine: &TrackedEngine,
    ) -> (T, OutlivesConstraints, OutlivesConstraints) {
        let mut observer = PremiseObserver::default();
        let normalized = value.rewrite_fixpoint(engine, self.rules.iter(), &mut observer).await;

        (normalized, observer.matched, observer.conditional)
    }

    /// Adds a given equality, returning the equalities it implies that can
    /// never hold, and the lifetime relations its declaration must state.
    pub async fn add(
        &mut self,
        equality: AssociatedTypeEquality,
        engine: &TrackedEngine,
    ) -> (Vec<AssociatedTypeEquality>, OutlivesConstraints) {
        let mut conflicts = Vec::new();
        let mut required = OutlivesConstraints::new();
        let mut pending =
            VecDeque::from([ConditionalRule { equality, conditional: OutlivesConstraints::new() }]);

        while let Some(ConditionalRule { equality, conditional }) = pending.pop_front() {
            let mut observer = PremiseObserver::default();
            let left =
                equality.left().rewrite_fixpoint(engine, self.rules.iter(), &mut observer).await;
            let right =
                equality.right().rewrite_fixpoint(engine, self.rules.iter(), &mut observer).await;

            let conditional =
                conditional.union(observer.conditional).union(observer.matched.clone());
            required = required.union(observer.matched);

            // Equalities never imply lifetime relations; the declaration
            // states them.
            if let Some(relation) = Ty::equal_modulo_lifetimes(&left, &right, engine).await {
                required = required.union(relation);
                continue;
            }

            if let Some(parts) = Ty::equal_parts(&left, &right, engine) {
                pending.extend(parts.into_iter().map(|(left, right)| ConditionalRule {
                    equality: AssociatedTypeEquality::new(left, right),
                    conditional: conditional.clone(),
                }));
                continue;
            }

            // Rows may be equal without equal parts, so only other types
            // conflict.
            let Some(equality) = AssociatedTypeEquality::orient(&left, &right, engine).await else {
                if !left.kind_of(engine).await.is_effect_row() {
                    conflicts.push(AssociatedTypeEquality::new(left, right));
                }
                continue;
            };

            self.insert(ConditionalRule { equality, conditional }, &mut pending, engine).await;
        }

        (conflicts, required)
    }

    /// Adds a rule, moving the rules it rewrites back to `pending`.
    async fn insert(
        &mut self,
        rule: ConditionalRule,
        pending: &mut VecDeque<ConditionalRule>,
        engine: &TrackedEngine,
    ) {
        let mut i = 0;
        while i < self.rules.len() {
            let existing = &self.rules[i];

            if Ty::will_be_rewritten(existing.equality.left(), &rule.equality, engine).await
                || Ty::will_be_rewritten(existing.equality.right(), &rule.equality, engine).await
            {
                pending.push_back(self.rules.remove(i));
            } else {
                i += 1;
            }
        }

        self.rules.push(rule);
    }
}

impl Ty {
    async fn will_be_rewritten(
        ty: &Interned<Self>,
        rule: &AssociatedTypeEquality,
        engine: &TrackedEngine,
    ) -> bool {
        for component in Self::interned_recursive_iter(ty) {
            if rule.right() == component {
                continue;
            }

            if Self::equal_modulo_lifetimes(rule.left(), component, engine).await.is_some() {
                return true;
            }
        }

        false
    }
}

impl AssociatedTypeEquality {
    /// Orients normalized sides into a rule from an opaque projection to a
    /// type that doesn't contain it, keeping the written direction if it can.
    async fn orient(
        left: &Interned<Ty>,
        right: &Interned<Ty>,
        engine: &TrackedEngine,
    ) -> Option<Self> {
        for (left, right) in [(left, right), (right, left)] {
            if left.is_opaque_projection() == Some(true)
                && !Ty::occurs_in(left, right, engine).await
            {
                return Some(Self::new(left.clone(), right.clone()));
            }
        }
        None
    }
}
