//! Givens that a solver is handed instead of reading them from its site.

use qbice::storage::intern::Interned;
use rayc_qbice::TrackedEngine;
use rayc_type::{
    rewrite::{Rewrite, SaturatedEqualities},
    where_clause::{Givens, PredicateKind},
};

// we manually enforce `Send` here so that it doesn't overflow the callers'
// `Send` checks
#[expect(clippy::manual_async_fn)]
pub(crate) fn normalize_and_saturate_givens<'a>(
    givens: &'a [PredicateKind],
    engine: &'a TrackedEngine,
) -> impl Future<Output = Interned<Givens>> + Send + 'a {
    async move {
        let equalities = SaturatedEqualities::saturate(
            givens.iter().filter_map(PredicateKind::as_equality).cloned(),
            engine,
        )
        .await;

        let mut normalized = Givens::default();

        for given in givens.iter().filter(|x| !x.is_equality()) {
            let given = given
                .normalize_without_outlives(equalities.associated_type_equalities(), engine)
                .await;
            normalized.push(given, engine).await;
        }

        for equality in equalities.associated_type_equalities() {
            let equality = PredicateKind::AssociatedTypeEquality(equality.clone());
            normalized.push(equality, engine).await;
        }

        engine.intern(normalized)
    }
}
