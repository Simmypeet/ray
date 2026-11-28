//! Givens that a solver is handed instead of reading them from its site.

use qbice::storage::intern::Interned;
use rayc_qbice::TrackedEngine;
use rayc_type::{
    rewrite::{Rewrite, SaturatedEqualities},
    where_clause::PredicateKind,
};

pub(crate) async fn normalize_and_saturate_givens(
    givens: &[PredicateKind],
    engine: &TrackedEngine,
) -> Interned<[PredicateKind]> {
    let equalities = SaturatedEqualities::saturate(
        givens.iter().filter_map(PredicateKind::as_equality).cloned(),
        engine,
    )
    .await;

    let mut normalized = Vec::new();

    for given in givens.iter().filter(|x| !x.is_equality()) {
        normalized.push(
            given.normalize_without_outlives(equalities.associated_type_equalities(), engine).await,
        );
    }

    normalized.extend(
        equalities.associated_type_equalities().cloned().map(PredicateKind::AssociatedTypeEquality),
    );

    engine.intern_unsized(normalized)
}
