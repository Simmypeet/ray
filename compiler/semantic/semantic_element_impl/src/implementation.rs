//! Resolves inherent implementations and checks their members.

use std::collections::hash_map::Entry;

use derive_more::From;
use linkme::distributed_slice;
use qbice::{
    Decode, Encode, Identifiable, Query, StableHash, executor, program::Registration,
    storage::intern::Interned,
};
use rayc_diagnostic::{ByteIndex, Codable, Explain, Explanation, Highlight, Report};
use rayc_hash::FxHashMap;
use rayc_lexical::tree::RelativeSpan;
use rayc_qbice::{Config, RAY_PROGRAM, TrackedEngine};
use rayc_resolution::{environment::Environment, resolver::Resolver};
use rayc_semantic_element::implementation::{
    Implementation, InherentImplsKey, Key, get_implementation, get_inherent_impls,
};
use rayc_source_file::{GlobalSourceID, SourceElement};
use rayc_symbol::{
    GlobalSymbolID,
    member::{get_member_by_name, get_members},
    name::get_name,
    source_map::to_absolute_span,
    span::get_span,
    symbol_kind::get_all_impl_ids,
    syntax::get_impl_type_syntax,
};
use rayc_type::{
    poly_var::{GlobalPolyVarID, get_enclosing_poly_var_maps, get_poly_var_map},
    ty::Ty,
};

use crate::{
    build::{Build, Output},
    register_build,
};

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
pub struct InvalidImplType {
    span: RelativeSpan,
    foreign: bool,
}

impl Explain for InvalidImplType {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        let label = if self.foreign {
            "this type is declared in another target; declare an extension method instead"
        } else {
            "only a struct or an enum can have an `impl`"
        };

        Explanation::builder()
            .message("invalid inherent implementation type")
            .primary_highlight(Highlight::new(
                engine.to_absolute_span(&self.span).await,
                Some(label.to_owned()),
            ))
            .build()
    }
}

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
pub struct DuplicateImplMember {
    name: Interned<str>,
    span: RelativeSpan,
    previous_span: Option<RelativeSpan>,
}

impl Explain for DuplicateImplMember {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        let mut related = Vec::new();
        if let Some(previous_span) = self.previous_span {
            related.push(Highlight::new(
                engine.to_absolute_span(&previous_span).await,
                Some("the existing member is here".to_owned()),
            ));
        }

        Explanation::builder()
            .message(format!("the type already has a member named `{}`", &*self.name))
            .primary_highlight(Highlight::new(engine.to_absolute_span(&self.span).await, None))
            .related(related)
            .build()
    }
}

/// An implementation type that mentions an associated type.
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
pub struct AssociatedTypeInImplType {
    span: RelativeSpan,
}

impl Explain for AssociatedTypeInImplType {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        Explanation::builder()
            .message("an `impl` type cannot mention an associated type")
            .primary_highlight(Highlight::new(
                engine.to_absolute_span(&self.span).await,
                Some("name the type it stands for instead".to_owned()),
            ))
            .build()
    }
}

/// A parameter of an implementation that its self type does not mention, so
/// no use of a member can determine it.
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
pub struct UnconstrainedImplParameter {
    name: Interned<str>,
    span: RelativeSpan,
}

impl Explain for UnconstrainedImplParameter {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        Explanation::builder()
            .message(format!("`{}` is not used in the implementation's type", &*self.name))
            .primary_highlight(Highlight::new(
                engine.to_absolute_span(&self.span).await,
                Some("every parameter of an `impl` must occur in its self type".to_owned()),
            ))
            .build()
    }
}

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
    InvalidImplType(InvalidImplType),
    AssociatedTypeInImplType(AssociatedTypeInImplType),
    UnconstrainedImplParameter(UnconstrainedImplParameter),
}

impl Build for Key {
    type Diagnostic = Diagnostic;

    async fn execute(engine: &TrackedEngine, &Self { symbol_id }: &Self) -> Output<Self> {
        let mut diagnostics = Vec::<Diagnostic>::new();
        let mut obligations = Vec::new();
        let poly_vars = engine.get_enclosing_poly_var_maps(symbol_id).await;
        let env = Environment::builder()
            .engine(engine)
            .poly_var_stack(&poly_vars)
            .site(symbol_id)
            .build();
        let mut resolver = Resolver::builder()
            .handler(&mut diagnostics)
            .obligation_handler(&mut obligations)
            .build();

        let syntax = engine.get_impl_type_syntax(symbol_id).await;
        let self_ty = match syntax.as_ref() {
            Some(syntax) => resolver.resolve_type(&env, syntax).await,
            None => Ty::new_star_error(engine),
        };

        // Like Rust, only the target declaring an ADT may add to it.
        let adt_id = self_ty.as_adt_id();
        let local = adt_id.filter(|adt_id| adt_id.target_id == symbol_id.target_id);
        let projection = self_ty.recursive_iter().any(Ty::is_projection);

        if let Some(syntax) = syntax.as_ref()
            && !self_ty.contains_error()
        {
            if local.is_none() {
                diagnostics.push(Diagnostic::InvalidImplType(InvalidImplType {
                    span: syntax.span(),
                    foreign: adt_id.is_some(),
                }));
            }
            if projection {
                diagnostics.push(Diagnostic::AssociatedTypeInImplType(AssociatedTypeInImplType {
                    span: syntax.span(),
                }));
            } else {
                for unconstrained in unconstrained_parameters(engine, symbol_id, &self_ty).await {
                    diagnostics.push(Diagnostic::UnconstrainedImplParameter(unconstrained));
                }
            }
        }

        let valid = local.filter(|_| !projection);

        // the self type's obligations are implied bounds of the
        // implementation, never checked
        Output::new_with(
            engine.intern(Implementation::new(self_ty, valid)),
            diagnostics,
            obligations,
            engine,
        )
    }
}

register_build!(Key);

/// Returns the parameters of `impl_id` that `self_ty` does not mention, which
/// no use of a member could determine.
async fn unconstrained_parameters(
    engine: &TrackedEngine,
    impl_id: GlobalSymbolID,
    self_ty: &Ty,
) -> Vec<UnconstrainedImplParameter> {
    let parameters = engine.get_poly_var_map(impl_id).await;
    parameters
        .iter()
        .filter(|(id, _)| !self_ty.has_poly_variable(&GlobalPolyVarID::new(impl_id, *id)))
        .map(|(_, parameter)| UnconstrainedImplParameter {
            name: parameter.name().clone(),
            span: parameter.span(),
        })
        .collect()
}

#[executor(config = Config)]
async fn inherent_impls_executor(
    &InherentImplsKey { adt_id }: &InherentImplsKey,
    engine: &TrackedEngine,
) -> Interned<[GlobalSymbolID]> {
    let target_id = adt_id.target_id;
    let mut impls = Vec::new();
    for id in engine.get_all_impl_ids(target_id).await.iter().copied() {
        let impl_id = target_id.make_global(id);
        if engine.get_implementation(impl_id).await.adt_id() == Some(adt_id) {
            impls.push(impl_id);
        }
    }

    engine.intern_unsized(impls)
}

#[distributed_slice(RAY_PROGRAM)]
static INHERENT_IMPLS_EXECUTOR: Registration<Config> =
    Registration::new::<InherentImplsKey, InherentImplsExecutor>();

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode, Query,
)]
#[value(Interned<[DuplicateImplMember]>)]
pub(crate) struct DuplicateMembersKey {
    pub(crate) adt_id: GlobalSymbolID,
}

/// A member of an implementation of an ADT.
struct Member {
    source_id: GlobalSourceID,
    span_start: ByteIndex,

    impl_id: GlobalSymbolID,
    name: Interned<str>,
    span: RelativeSpan,
}

#[executor(config = Config, style = qbice::ExecutionStyle::Firewall)]
async fn duplicate_members_executor(
    &DuplicateMembersKey { adt_id }: &DuplicateMembersKey,
    engine: &TrackedEngine,
) -> Interned<[DuplicateImplMember]> {
    let mut first_of_name = FxHashMap::<Interned<str>, Member>::default();
    let mut duplicates = Vec::new();

    for member in members_in_source_order(engine, adt_id).await {
        let previous_span =
            if let Some(variant_id) = engine.get_member_by_name(adt_id, &member.name).await {
                engine.get_span(variant_id).await
            } else {
                match first_of_name.entry(member.name.clone()) {
                    Entry::Occupied(first) if first.get().impl_id != member.impl_id => {
                        Some(first.get().span)
                    }

                    // the symbol table reports a repeat within one implementation
                    Entry::Occupied(_) => continue,
                    Entry::Vacant(entry) => {
                        entry.insert(member);
                        continue;
                    }
                }
            };

        duplicates.push(DuplicateImplMember {
            name: member.name,
            span: member.span,
            previous_span,
        });
    }

    engine.intern_unsized(duplicates)
}

#[distributed_slice(RAY_PROGRAM)]
static DUPLICATE_MEMBERS_EXECUTOR: Registration<Config> =
    Registration::new::<DuplicateMembersKey, DuplicateMembersExecutor>();

/// Returns the members of every implementation of `adt_id`, in source order.
async fn members_in_source_order(engine: &TrackedEngine, adt_id: GlobalSymbolID) -> Vec<Member> {
    let mut members = Vec::new();
    for impl_id in engine.get_inherent_impls(adt_id).await.iter().copied() {
        for member_id in engine.get_members(impl_id).await.namable_members() {
            let member_id = impl_id.target_id.make_global(member_id);
            let Some(span) = engine.get_span(member_id).await else { continue };
            let absolute = engine.to_absolute_span(&span).await;
            let name = engine.get_name(member_id).await;

            members.push(Member {
                source_id: absolute.source_id,
                span_start: absolute.start,
                impl_id,
                name,
                span,
            });
        }
    }

    members.sort_unstable_by_key(|x| (x.source_id, x.span_start));
    members
}
