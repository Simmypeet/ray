use qbice::storage::intern::Interned;
use rayc_qbice::TrackedEngine;

use crate::{
    constraint::outlives::OutlivesConstraints,
    fold::{TyFoldable, TyFolder},
    ty::Ty,
    where_clause::AssociatedTypeEquality,
};

mod saturation;

pub use saturation::SaturatedEqualities;

/// Rewrites the types in a value by given rewrite rules.
pub trait Rewrite: TyFoldable + Sync {
    /// Reduces until no rule matches.
    #[allow(async_fn_in_trait)]
    async fn rewrite_fixpoint<'s, T: RewriteObserver>(
        &self,
        engine: &TrackedEngine,
        rules: impl Iterator<Item = &'s T::Rule> + Clone,
        observer: &mut T,
    ) -> Self
    where
        T::Rule: 's,
        Self: Clone + PartialEq;

    #[allow(async_fn_in_trait)]
    async fn try_rewrite_fixpoint<'s, T: RewriteObserver>(
        &self,
        engine: &TrackedEngine,
        rules: impl Iterator<Item = &'s T::Rule> + Clone,
        observer: &mut T,
    ) -> Option<Self>
    where
        T::Rule: 's,
        Self: Clone + PartialEq;

    /// Reduces the term by using the given [`AssociatedTypeEquality`] rules,
    /// ignoring any outlives constraints they emit.
    #[allow(async_fn_in_trait)]
    async fn normalize_without_outlives(
        &self,
        rules: impl Iterator<Item = &AssociatedTypeEquality> + Clone,
        engine: &TrackedEngine,
    ) -> Self
    where
        Self: Clone + PartialEq;

    /// Reduces the term by using the given [`AssociatedTypeEquality`] rules.
    #[expect(async_fn_in_trait)]
    async fn normalize<'x>(
        &self,
        rules: impl Iterator<Item = &'x AssociatedTypeEquality> + Clone,
        engine: &TrackedEngine,
    ) -> (Self, OutlivesConstraints)
    where
        Self: Clone + PartialEq;
}

impl<T: TyFoldable + Sync> Rewrite for T {
    async fn rewrite_fixpoint<'s, U: RewriteObserver>(
        &self,
        engine: &TrackedEngine,
        rules: impl Iterator<Item = &'s U::Rule> + Clone,
        observer: &mut U,
    ) -> Self
    where
        Self: Clone + PartialEq,
        U::Rule: 's,
    {
        // Folds directly, since one more nested future overflows callers'
        // `Send` checks.
        let mut folder = RewriteFolder { rules, observer };
        let mut normalized = self.clone();

        while let Some(reduced) = normalized.fold_with(&mut folder, engine).await {
            assert!(reduced != normalized, "reduction must make progress");
            normalized = reduced;
        }

        normalized
    }

    async fn try_rewrite_fixpoint<'s, U: RewriteObserver>(
        &self,
        engine: &TrackedEngine,
        rules: impl Iterator<Item = &'s U::Rule> + Clone,
        observer: &mut U,
    ) -> Option<Self>
    where
        Self: Clone + PartialEq,
        U::Rule: 's,
    {
        // Folds directly, since one more nested future overflows callers'
        // `Send` checks.
        let mut folder = RewriteFolder { rules, observer };
        let mut rewritten = false;

        let mut normalized = self.clone();
        while let Some(reduced) = normalized.fold_with(&mut folder, engine).await {
            assert!(reduced != normalized, "reduction must make progress");
            normalized = reduced;
            rewritten = true;
        }

        if rewritten { Some(normalized) } else { None }
    }

    async fn normalize_without_outlives(
        &self,
        rules: impl Iterator<Item = &AssociatedTypeEquality> + Clone,
        engine: &TrackedEngine,
    ) -> Self
    where
        Self: Clone + PartialEq,
    {
        struct Obs;

        impl RewriteObserver for Obs {
            type Rule = AssociatedTypeEquality;

            fn on_matched(&mut self, _rule: &Self::Rule, _equal_modulo: OutlivesConstraints) {}
        }

        self.rewrite_fixpoint(engine, rules, &mut Obs).await
    }

    async fn normalize<'x>(
        &self,
        rules: impl Iterator<Item = &'x AssociatedTypeEquality> + Clone,
        engine: &TrackedEngine,
    ) -> (Self, OutlivesConstraints)
    where
        Self: Clone + PartialEq,
    {
        struct Obs {
            outlives: OutlivesConstraints,
        }

        impl RewriteObserver for Obs {
            type Rule = AssociatedTypeEquality;

            fn on_matched(&mut self, _rule: &Self::Rule, equal_modulo: OutlivesConstraints) {
                self.outlives = std::mem::take(&mut self.outlives).union(equal_modulo);
            }
        }

        let mut obs = Obs { outlives: OutlivesConstraints::new() };
        let normalized = self.rewrite_fixpoint(engine, rules, &mut obs).await;

        (normalized, obs.outlives)
    }
}

/// A rewrite rule, which rewrites `left` to `right`.
pub trait Rule {
    fn left(&self) -> &Interned<Ty>;
    fn right(&self) -> &Interned<Ty>;
}

impl Rule for AssociatedTypeEquality {
    fn left(&self) -> &Interned<Ty> { Self::left(self) }

    fn right(&self) -> &Interned<Ty> { Self::right(self) }
}

/// An observer of rewrite rule applications, used by
/// [`Rewrite::rewrite_fixpoint`]
pub trait RewriteObserver {
    type Rule: Rule;

    /// Called when a rule matched, with the rule and the outlives constraints
    /// emitted by the match.
    fn on_matched(&mut self, rule: &Self::Rule, equal_modulo: OutlivesConstraints);
}

struct RewriteFolder<'b, T, I> {
    rules: I,
    observer: &'b mut T,
}

impl<'x, T: RewriteObserver, I: Iterator<Item = &'x T::Rule> + Clone> TyFolder
    for RewriteFolder<'_, T, I>
where
    T::Rule: 'x,
{
    async fn fold_ty(&mut self, ty: &Interned<Ty>, engine: &TrackedEngine) -> Option<Interned<Ty>> {
        let folded = Ty::super_fold_with(ty, self, engine).await;
        let current = folded.as_ref().unwrap_or(ty);

        for rule in self.rules.clone() {
            if rule.right() == current {
                continue;
            }

            if let Some(outlives) = Ty::equal_modulo_lifetimes(rule.left(), current, engine).await {
                self.observer.on_matched(rule, outlives);
                return Some(rule.right().clone());
            }
        }

        folded
    }
}
