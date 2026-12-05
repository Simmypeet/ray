use std::collections::BTreeSet;

use derive_more::From;
use qbice::{Decode, Encode, Identifiable, StableHash, storage::intern::Interned};
use rayc_diagnostic::Report;
use rayc_qbice::TrackedEngine;
use rayc_resolution::{environment::Environment, lifetime::LifetimeElision, resolver::Resolver};
use rayc_semantic_element::parameter::get_parameter_map;
use rayc_source_file::SourceElement;
use rayc_symbol::{
    GlobalSymbolID,
    symbol_kind::{SymbolKind, get_symbol_kind},
    syntax::get_return_type_syntax,
};
use rayc_type::{
    poly_var::get_enclosing_poly_var_maps,
    signature::ReturnTypeKey,
    ty::{Ty, TyKind},
};

use crate::{
    build::{Build, Output},
    extern_signature::{InvalidExternSignature, InvalidExternSignatureKind},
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
    Report,
)]
pub enum Diagnostic {
    Resolution(rayc_resolution::Diagnostic),
    InvalidExternSignature(InvalidExternSignature),
}

/// Returns the one lifetime the parameter types of `symbol_id` mention, or
/// `None` when they mention none or more than one. Elided lifetimes in the
/// return type stand for it, as in Rust.
async fn sole_parameter_lifetime(
    engine: &TrackedEngine,
    symbol_id: GlobalSymbolID,
) -> Option<Interned<Ty>> {
    let parameters = engine.get_parameter_map(symbol_id).await;
    let mut lifetimes = BTreeSet::new();
    for (_, parameter) in parameters.iter() {
        for ty in Ty::interned_recursive_iter(parameter.ty()) {
            // Errors of kind lifetime count too, so that an unresolved lifetime
            // does not also make elision fail.
            let is_lifetime = ty.kind_of(engine).await == TyKind::Lifetime;
            if is_lifetime {
                lifetimes.insert(ty.clone());
            }
        }
    }

    let mut lifetimes = lifetimes.into_iter();
    let lifetime = lifetimes.next()?;
    lifetimes.next().is_none().then_some(lifetime)
}

/// Returns how the return type of `symbol_id` treats elided lifetimes. Only a
/// plain `def` allows elision; see `parameter_lifetime_elision`.
async fn return_lifetime_elision(
    engine: &TrackedEngine,
    symbol_id: GlobalSymbolID,
    symbol_kind: SymbolKind,
) -> LifetimeElision {
    match symbol_kind {
        SymbolKind::Def | SymbolKind::ImplDef => {
            LifetimeElision::Output(sole_parameter_lifetime(engine, symbol_id).await)
        }
        SymbolKind::Impl
        | SymbolKind::InstanceDef
        | SymbolKind::TraitDef
        | SymbolKind::ExternDef
        | SymbolKind::EffectOperation
        | SymbolKind::Effect
        | SymbolKind::Enum
        | SymbolKind::Instance
        | SymbolKind::MarkerImplementation
        | SymbolKind::Struct
        | SymbolKind::Trait
        | SymbolKind::TraitType
        | SymbolKind::InstanceType
        | SymbolKind::Marker
        | SymbolKind::Module
        | SymbolKind::Variant => LifetimeElision::Forbidden,
    }
}

impl Build for ReturnTypeKey {
    type Diagnostic = Diagnostic;

    async fn execute(engine: &TrackedEngine, &Self { symbol_id }: &Self) -> Output<Self> {
        let syntax = engine.get_return_type_syntax(symbol_id).await;
        let symbol_kind = engine.get_symbol_kind(symbol_id).await;
        let poly_vars = engine.get_enclosing_poly_var_maps(symbol_id).await;

        let mut diagnostics = Vec::<Diagnostic>::new();
        let mut obligations = Vec::new();
        let env = Environment::builder()
            .engine(engine)
            .poly_var_stack(&poly_vars)
            .site(symbol_id)
            .build();
        let mut resolver = Resolver::builder()
            .handler(&mut diagnostics)
            .obligation_handler(&mut obligations)
            .lifetime_elision(return_lifetime_elision(engine, symbol_id, symbol_kind).await)
            .build();

        let return_type = if let Some(syntax) = syntax.as_ref() {
            if let Some(syntax) = syntax.r#type() {
                resolver.resolve_type(&env, &syntax).await
            } else {
                Ty::new_star_error(engine)
            }
        } else {
            Ty::new_unit(engine)
        };

        if symbol_kind == SymbolKind::ExternDef
            && !return_type.is_unit_type()
            && !return_type.is_c_abi_value_type()
            && let Some(syntax) = syntax.as_ref()
        {
            diagnostics.push(Diagnostic::InvalidExternSignature(InvalidExternSignature::new(
                InvalidExternSignatureKind::UnsupportedReturn,
                syntax.r#type().map_or_else(|| syntax.span(), |ty| ty.span()),
            )));
        }

        Output::new_with(return_type, diagnostics, obligations, engine)
    }
}

register_build!(ReturnTypeKey);
