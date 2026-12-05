use derive_more::From;
use qbice::{Decode, Encode, Identifiable, StableHash, storage::intern::Interned};
use rayc_diagnostic::{ByteIndex, Codable, Explain, Explanation, Highlight, Report};
use rayc_lexical::tree::RelativeSpan;
use rayc_qbice::TrackedEngine;
use rayc_resolution::{
    discovery::{GivenTraits, discover_parameter_poly_vars},
    environment::Environment,
    lifetime::LifetimeElision,
    resolver::Resolver,
};
use rayc_semantic_element::{
    callable_parameter::get_callable_parameters,
    implementation::get_implementation,
    parameter::{Key, Parameter, ParameterMap},
};
use rayc_source_file::SourceElement;
use rayc_symbol::{
    GlobalSymbolID,
    parent::get_parent_global,
    source_map::to_absolute_span,
    span::get_span,
    symbol_kind::{SymbolKind, get_symbol_kind},
    syntax::get_parameter_list_syntax,
};
use rayc_syntax::def::{ParameterEntry, ParameterList, ParameterType};
use rayc_type::{
    poly_var::{GlobalPolyVarID, PolyVarOrigin, get_enclosing_poly_var_maps, get_poly_var_map},
    ty::Ty,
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
    InvalidSelfParameter(InvalidSelfParameter),
    InvalidExtensionReceiver(InvalidExtensionReceiver),
}

/// A `self` parameter of a method whose type is not the implementation's
/// type, or a reference to it.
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
    Codable,
)]
pub struct InvalidSelfParameter {
    span: RelativeSpan,
    self_ty: Interned<Ty>,
}

impl Explain for InvalidSelfParameter {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        let self_ty = self.self_ty.display(engine).await;
        Explanation::builder()
            .message("invalid `self` parameter")
            .primary_highlight(Highlight::new(
                engine.to_absolute_span(&self.span).await,
                Some(format!("`self` must be `{self_ty}`, `&{self_ty}` or `&mut {self_ty}`")),
            ))
            .build()
    }
}

/// The `self` parameter of an extension method whose type is a reference to
/// a reference.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    StableHash,
    Encode,
    Decode,
    Identifiable,
    Codable,
)]
pub struct InvalidExtensionReceiver {
    span: RelativeSpan,
}

impl Explain for InvalidExtensionReceiver {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        Explanation::builder()
            .message("invalid `self` parameter")
            .primary_highlight(Highlight::new(
                engine.to_absolute_span(&self.span).await,
                Some(
                    "`self` must be `t`, `&t` or `&mut t`, where `t` is not a reference".to_owned(),
                ),
            ))
            .build()
    }
}

/// Checks the `self` parameter of a method or an extension method, whose
/// type is `ty` and whose syntax spans `span`.
async fn check_self_parameter(
    engine: &TrackedEngine,
    symbol_id: GlobalSymbolID,
    symbol_kind: SymbolKind,
    ty: &Interned<Ty>,
    span: RelativeSpan,
) -> Option<Diagnostic> {
    if ty.contains_error() {
        return None;
    }
    let pointee = ty.as_reference_view().map(|reference| reference.pointee());

    if symbol_kind == SymbolKind::ImplDef {
        let impl_id = engine.get_parent_global(symbol_id).await?;
        let implementation = engine.get_implementation(impl_id).await;
        let self_ty = implementation.self_ty();
        let valid = pointee.unwrap_or(ty) == self_ty || self_ty.contains_error();

        return (!valid).then(|| {
            Diagnostic::InvalidSelfParameter(InvalidSelfParameter {
                span,
                self_ty: self_ty.clone(),
            })
        });
    }

    let nested_borrow = pointee.is_some_and(|pointee| pointee.as_reference_view().is_some());
    (symbol_kind == SymbolKind::Def && nested_borrow)
        .then_some(Diagnostic::InvalidExtensionReceiver(InvalidExtensionReceiver { span }))
}

/// Returns how the parameter types of a symbol of kind `symbol_kind` treat
/// elided lifetimes. Only a plain `def` owns lifetimes introduced for elision;
/// see `discover_parameter_poly_vars`.
const fn parameter_lifetime_elision(symbol_kind: SymbolKind) -> LifetimeElision {
    match symbol_kind {
        SymbolKind::Def | SymbolKind::ImplDef => LifetimeElision::FreshParameter,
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

/// Resolves the type of the parameter `entry` of `symbol_id`.
async fn entry_type(
    engine: &TrackedEngine,
    symbol_id: GlobalSymbolID,
    symbol_kind: SymbolKind,
    env: &Environment<'_>,
    resolver: &mut Resolver<'_>,
    entry: &ParameterEntry,
) -> Interned<Ty> {
    match entry {
        ParameterEntry::Parameter(parameter) => match parameter.r#type() {
            Some(ParameterType::Type(ty)) => resolver.resolve_type(env, &ty).await,
            Some(ParameterType::CallableSugar(callable)) => {
                // Only ordinary definitions can own callable binders.
                resolver.report_unsupported_callable_type(callable.span());
                Ty::new_star_error(engine)
            }
            None => Ty::new_star_error(engine),
        },

        // registration reports a shorthand outside an `impl`
        ParameterEntry::SelfParameter(parameter) if symbol_kind == SymbolKind::ImplDef => {
            let impl_id = engine
                .get_parent_global(symbol_id)
                .await
                .expect("an impl def should have its implementation as parent");
            let self_ty = engine.get_implementation(impl_id).await.self_ty().clone();
            resolver.resolve_self_parameter_type(env, parameter, self_ty).await
        }
        ParameterEntry::SelfParameter(_) | ParameterEntry::Ellipsis(_) => {
            Ty::new_star_error(engine)
        }
    }
}

impl Build for Key {
    type Diagnostic = Diagnostic;

    async fn execute(engine: &TrackedEngine, &Self { symbol_id }: &Self) -> Output<Self> {
        let syntax = engine.get_parameter_list_syntax(symbol_id).await;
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
            .lifetime_elision(parameter_lifetime_elision(symbol_kind))
            .build();
        let mut parameters = ParameterMap::new();

        let callables = engine.get_callable_parameters(symbol_id).await;
        if let Some(syntax) = syntax.as_ref() {
            for (index, entry) in syntax.value_parameters().enumerate() {
                let ty = if let Some(callable) =
                    callables.iter().find(|callable| callable.occurrence() == index)
                {
                    let map = engine.get_poly_var_map(symbol_id).await;
                    let id = map
                        .find_generated(&PolyVarOrigin::CallableType(callable.occurrence()))
                        .unwrap();
                    Ty::new_poly_var(GlobalPolyVarID::new(symbol_id, id), engine)
                } else {
                    entry_type(engine, symbol_id, symbol_kind, &env, &mut resolver, &entry).await
                };
                parameters.push(Parameter::builder().span(entry.span()).ty(ty).build());
            }
        }

        if syntax.as_ref().is_some_and(ParameterList::takes_self)
            && let Some((_, receiver)) = parameters.iter().next()
            && let Some(span) = receiver.span()
            && let Some(diagnostic) =
                check_self_parameter(engine, symbol_id, symbol_kind, receiver.ty(), span).await
        {
            diagnostics.push(diagnostic);
        }

        if symbol_kind == SymbolKind::ExternDef {
            if !discover_parameter_poly_vars(
                engine,
                symbol_id,
                syntax.as_ref(),
                &GivenTraits::default(),
                Some(&poly_vars),
                false,
            )
            .await
            .is_empty()
                && let Some(span) = engine.get_span(symbol_id).await
            {
                diagnostics.push(Diagnostic::InvalidExternSignature(InvalidExternSignature::new(
                    InvalidExternSignatureKind::Polymorphic,
                    span,
                )));
            }

            if let Some(syntax) = syntax.as_ref() {
                for ((_, parameter), entry) in parameters.iter().zip(syntax.value_parameters()) {
                    if parameter.ty().contains_error() {
                        continue;
                    }

                    let kind = if parameter.ty().is_unit_type() {
                        Some(InvalidExternSignatureKind::UnitParameter)
                    } else if !parameter.ty().is_c_abi_value_type() {
                        Some(InvalidExternSignatureKind::UnsupportedParameter)
                    } else {
                        None
                    };

                    if let Some(kind) = kind {
                        diagnostics.push(Diagnostic::InvalidExternSignature(
                            InvalidExternSignature::new(kind, entry.type_span()),
                        ));
                    }
                }
            }
        }

        Output::new_with(engine.intern(parameters), diagnostics, obligations, engine)
    }
}

register_build!(Key);
