//! Proves the marker predicates deferred while building the IR.

use linkme::distributed_slice;
use qbice::{
    Decode, Encode, Query, StableHash, executor, program::Registration, storage::intern::Interned,
};
use rayc_qbice::{Config, RAY_PROGRAM, TrackedEngine};
use rayc_solver::Solver;
use rayc_type::where_clause::PredicateKind;

use crate::{
    diagnostic::{Diagnostic, UnsatisfiedDeferredMarker},
    query::BuildIR,
};

/// Proves the marker predicates deferred while building the IR of a
/// definition, now that the saved locals of its coroutines can be computed.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Encode, Decode, StableHash, Query,
)]
#[value(Interned<[Diagnostic]>)]
pub(crate) struct EntailDeferredMarkers {
    pub(crate) def_id: rayc_symbol::GlobalSymbolID,
}

#[executor(config = Config)]
async fn entail_deferred_markers_executor(
    &EntailDeferredMarkers { def_id }: &EntailDeferredMarkers,
    engine: &TrackedEngine,
) -> Interned<[Diagnostic]> {
    let (function, _) = engine.query(&BuildIR { def_id }).await;

    // The saved locals of IR with errors may be incomplete, so a marker
    // proved over them could fail spuriously.
    if !function.no_error() || function.deferred_markers().is_empty() {
        return engine.intern_unsized([]);
    }

    let mut solver = Solver::new(engine.clone(), def_id).await;
    let mut diagnostics = Vec::new();

    for marker in function.deferred_markers() {
        let predicate = marker.marker_predicate().clone();
        if solver.entails_marker_predicate(predicate.clone()).await.holds() {
            continue;
        }

        let unsatisfied = solver
            .explain_unsatisfied_predicate(
                PredicateKind::Marker(predicate),
                marker.from_symbol_id(),
                marker.span(),
            )
            .await;
        diagnostics.push(Diagnostic::UnsatisfiedDeferredMarker(UnsatisfiedDeferredMarker::new(
            unsatisfied,
        )));
    }

    engine.intern_unsized(diagnostics)
}

#[distributed_slice(RAY_PROGRAM)]
static ENTAIL_DEFERRED_MARKERS_EXECUTOR: Registration<Config> =
    Registration::new::<EntailDeferredMarkers, EntailDeferredMarkersExecutor>();
