use qbice::storage::intern::Interned;
use rayc_qbice::TrackedEngine;

use crate::{
    constraint::outlives::OutlivesConstraints,
    fold::{TyFoldable, TyFolder},
    ty::Ty,
};

/// Rewrites the types in a value by given rewrite rules.
pub trait Rewrite: TyFoldable + Sync {
    /// Reduces until no rule matches.
    #[allow(async_fn_in_trait)]
    async fn rewrite_fixpoint<'x, T: RewriteObserver>(
        &self,
        engine: &TrackedEngine,
        rules: impl Iterator<Item = &'x T::Rule> + Clone,
        observer: &mut T,
    ) -> Self
    where
        Self: Clone + PartialEq,
        T::Rule: 'x,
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
}

impl<T: TyFoldable + Sync> Rewrite for T {}

/// A rewrite rule, which rewrites `left` to `right`.
pub trait Rule {
    fn left(&self) -> &Interned<Ty>;
    fn right(&self) -> &Interned<Ty>;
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
