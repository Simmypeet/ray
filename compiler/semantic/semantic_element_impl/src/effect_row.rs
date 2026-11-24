use derive_more::From;
use qbice::{Decode, Encode, Identifiable, StableHash};
use rayc_diagnostic::{ByteIndex, Rendered, Report};
use rayc_handler::Storage;
use rayc_qbice::TrackedEngine;
use rayc_resolution::resolver::Resolver;
use rayc_symbol::{
    symbol_kind::{SymbolKind, get_symbol_kind},
    syntax::get_effect_row_syntax,
};
use rayc_type::{
    poly_var::get_enclosing_poly_var_maps,
    signature::EffectRowKey,
    ty::{Ty, TyKind},
};

use crate::{
    build::{Build, Output},
    register_build,
};

#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    StableHash,
    Encode,
    Decode,
    Identifiable,
    From,
)]
pub enum Diagnostic {
    Resolution(rayc_resolution::Diagnostic),
}

impl Report for Diagnostic {
    async fn report(&self, engine: &TrackedEngine) -> Rendered<ByteIndex> {
        match self {
            Self::Resolution(diagnostic) => diagnostic.report(engine).await,
        }
    }
}

impl Build for EffectRowKey {
    type Diagnostic = Diagnostic;

    async fn execute(engine: &TrackedEngine, &Self { symbol_id }: &Self) -> Output<Self> {
        // Extern definitions have no effect annotation syntax to resolve.
        if engine.get_symbol_kind(symbol_id).await == SymbolKind::ExternDef {
            return Output::new(Ty::new_row([], None, engine).await, engine);
        }

        let syntax = engine.get_effect_row_syntax(symbol_id).await;
        let poly_vars = engine.get_enclosing_poly_var_maps(symbol_id).await;
        let diagnostics = Storage::new();
        let obligations = Storage::new();

        let mut resolver = Resolver::builder()
            .engine(engine)
            .poly_var_stack(&poly_vars)
            .site(symbol_id)
            .handler(&diagnostics)
            .obligation_handler(&obligations)
            .build();

        let effect_row = match syntax
            .as_ref()
            .and_then(rayc_syntax::effect_row::EffectRowAnnotation::effect_row)
        {
            Some(syntax) => resolver.resolve_effect_row(&syntax).await,
            None if syntax.is_some() => Ty::new_error(TyKind::of_effect_rows(engine).await, engine),
            None => Ty::new_row([], None, engine).await,
        };

        Output::new_with(effect_row, diagnostics.into_vec(), obligations.into_vec(), engine)
    }
}

register_build!(EffectRowKey);
