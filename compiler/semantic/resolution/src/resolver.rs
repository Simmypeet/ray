//! The mutable state of resolution and where its reports go.

use std::fmt;

use bon::Builder;
use qbice::storage::intern::Interned;
use rayc_handler::Handler2;
use rayc_lexical::tree::RelativeSpan;
use rayc_qbice::TrackedEngine;
use rayc_semantic_element::import::get_imports;
use rayc_source_file::SourceElement;
use rayc_symbol::{
    GlobalSymbolID, get_target_root_module_id,
    member::get_member_by_name,
    parent::{get_closest_module_id, get_parent_global},
    symbol_kind::SymbolKind,
};
use rayc_syntax::path::{Path, PathRoot};
use rayc_target::TargetID;
use rayc_type::{
    trait_ref::TraitRef,
    ty::{InferenceConstraint, Ty, TyKind, lifetime::Lifetime},
    where_clause::AgreementPredicate,
};

use crate::{
    Diagnostic, DuplicateGivenArgument, ElidedTypeIsNotAllowed, ExpectedEffect, ExpectedInstance,
    ExpectedMarker, ExpectedTrait, ExplicitTypeArgumentsNotAllowed, GenInferWithSpan,
    GivenArgumentNotFound, MissingGivenArgument, PathSegmentNotFound,
    PositionalGivenArgumentAfterNamed, TypeArgumentArityMismatch,
    TypeInferenceNotAllowedInArguments, TypeKindMismatch, environment::Environment,
    lifetime::LifetimeElision,
};

/// The mutable state of resolving syntax in an [`Environment`], and where
/// its diagnostics and obligations go.
#[derive(Builder)]
pub struct Resolver<'a> {
    handler: &'a mut (dyn Handler2<Diagnostic> + Send + Sync),
    obligation_handler: &'a mut (dyn Handler2<crate::Obligation> + Send + Sync),
    infer_gen: Option<&'a mut dyn GenInferWithSpan>,

    #[builder(default)]
    lifetime_elision: LifetimeElision,
}

impl fmt::Debug for Resolver<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Resolver")
            .field("has_infer_gen", &self.infer_gen.is_some())
            .field("lifetime_elision", &self.lifetime_elision)
            .finish_non_exhaustive()
    }
}

impl Resolver<'_> {
    pub(crate) fn report_invalid_this_path(&mut self, span: RelativeSpan) {
        self.handler.receive(Diagnostic::InvalidThisPath(crate::InvalidThisPath::new(span)));
    }

    pub(crate) fn report_super_path_in_root_module(&mut self, span: RelativeSpan) {
        self.handler
            .receive(Diagnostic::SuperPathInRootModule(crate::SuperPathInRootModule::new(span)));
    }

    pub(crate) fn report_named_trait_type_projection(&mut self, span: RelativeSpan) {
        self.handler.receive(Diagnostic::NamedTraitTypeProjection(
            crate::NamedTraitTypeProjection::new(span),
        ));
    }

    pub(crate) fn report_missing_trait_type_declaration(&mut self, span: RelativeSpan) {
        self.handler.receive(Diagnostic::MissingTraitTypeDeclaration(
            crate::MissingTraitTypeDeclaration::new(span),
        ));
    }

    pub(crate) fn report_expected_value_type(&mut self, span: RelativeSpan) {
        self.handler.receive(Diagnostic::ExpectedValueType(crate::ExpectedValueType::new(span)));
    }

    pub fn report_requires_new_effect_system(&mut self, span: RelativeSpan) {
        self.handler
            .receive(Diagnostic::RequiresNewEffectSystem(crate::RequiresNewEffectSystem { span }));
    }

    pub(crate) fn report_opaque_effect_row_not_last(&mut self, span: RelativeSpan) {
        self.handler
            .receive(Diagnostic::OpaqueEffectRowNotLast(crate::OpaqueEffectRowNotLast { span }));
    }

    pub fn report_unsupported_callable_type(&mut self, span: RelativeSpan) {
        self.handler
            .receive(Diagnostic::UnsupportedCallableType(crate::UnsupportedCallableType { span }));
    }

    pub(crate) fn report_too_many_given_arguments(&mut self, span: RelativeSpan, expected: usize) {
        self.handler.receive(Diagnostic::TooManyGivenArguments(crate::TooManyGivenArguments {
            span,
            expected,
        }));
    }

    pub(crate) const fn lifetime_elision(&self) -> &LifetimeElision { &self.lifetime_elision }

    /// Replaces how this resolver treats elided lifetimes, returning the
    /// previous treatment so that it can be restored.
    pub const fn replace_lifetime_elision(&mut self, elision: LifetimeElision) -> LifetimeElision {
        std::mem::replace(&mut self.lifetime_elision, elision)
    }

    /// Returns whether this resolver may create inference variables, which is
    /// only the case inside a function body.
    pub(crate) const fn infers(&self) -> bool { self.infer_gen.is_some() }

    pub(crate) fn report(&mut self, diagnostic: Diagnostic) { self.handler.receive(diagnostic); }

    pub(crate) fn require_instance_trait_ref(
        &mut self,
        instance: Interned<Ty>,
        expected: TraitRef,
        span: RelativeSpan,
    ) {
        self.obligation_handler.receive(crate::Obligation::TraitRefCheck(
            crate::TraitRefCheck::new(
                rayc_type::constraint::instance_trait_ref::InstanceTraitRef::new(
                    instance, expected,
                ),
                span,
            ),
        ));
    }

    pub(crate) fn require_wf_check(&mut self, check: crate::WfCheck) {
        self.obligation_handler.receive(crate::Obligation::WfCheck(check));
    }

    /// Requires `pointee: lifetime` for a written reference type.
    ///
    /// Erased lifetimes, as in function bodies, are checked on the IR instead.
    pub(crate) fn require_reference_wf(
        &mut self,
        pointee: Interned<Ty>,
        lifetime: Interned<Ty>,
        span: RelativeSpan,
    ) {
        if *lifetime == Ty::Lifetime(Lifetime::Erased) {
            return;
        }

        self.obligation_handler.receive(crate::Obligation::ReferenceWf(crate::ReferenceWf::new(
            pointee, lifetime, span,
        )));
    }

    /// Requires that the entries a written `+` joins agree.
    pub(crate) fn require_agreement(&mut self, predicate: AgreementPredicate, span: RelativeSpan) {
        self.obligation_handler
            .receive(crate::Obligation::Agreement(crate::AgreementCheck::new(predicate, span)));
    }

    pub(crate) fn new_inference_type(
        &mut self,
        kind: TyKind,
        span: RelativeSpan,
    ) -> Option<Interned<Ty>> {
        let infer_gen = self.infer_gen.as_deref_mut()?;
        Some(infer_gen.gen_infer(kind, InferenceConstraint::Any, span))
    }

    pub(crate) fn new_instance_inference_type(
        &mut self,
        env: &Environment<'_>,
        expected_trait_ref: &TraitRef,
        span: RelativeSpan,
    ) -> Option<Interned<Ty>> {
        let infer_gen = self.infer_gen.as_deref_mut()?;
        Some(
            env.engine()
                .intern(Ty::Inference(infer_gen.gen_instance_infer(expected_trait_ref, span))),
        )
    }

    pub(crate) fn require_impl_self_type(
        &mut self,
        ty: Interned<Ty>,
        impl_self_ty: Interned<Ty>,
        span: RelativeSpan,
    ) {
        if let Some(infer_gen) = self.infer_gen.as_deref_mut() {
            infer_gen.require_impl_self_type(ty, impl_self_ty, span);
        }
    }

    pub(crate) fn report_expected_effect(&mut self, span: RelativeSpan, actual: SymbolKind) {
        self.handler.receive(Diagnostic::ExpectedEffect(ExpectedEffect::new(span, actual)));
    }

    pub(crate) fn report_expected_trait(&mut self, span: RelativeSpan, actual: SymbolKind) {
        self.handler.receive(Diagnostic::ExpectedTrait(ExpectedTrait::new(span, actual)));
    }

    pub(crate) fn report_expected_marker(&mut self, span: RelativeSpan, actual: SymbolKind) {
        self.handler.receive(Diagnostic::ExpectedMarker(ExpectedMarker::new(span, actual)));
    }

    pub(crate) fn report_expected_instance(&mut self, span: RelativeSpan, actual: SymbolKind) {
        self.handler.receive(Diagnostic::ExpectedInstance(ExpectedInstance::new(span, actual)));
    }

    pub(crate) fn report_positional_given_argument_after_named(&mut self, span: RelativeSpan) {
        self.handler.receive(Diagnostic::PositionalGivenArgumentAfterNamed(
            PositionalGivenArgumentAfterNamed { span },
        ));
    }

    pub(crate) fn report_given_argument_not_found(
        &mut self,
        name: Interned<str>,
        span: RelativeSpan,
    ) {
        self.handler
            .receive(Diagnostic::GivenArgumentNotFound(GivenArgumentNotFound { name, span }));
    }

    pub(crate) fn report_missing_given_argument(
        &mut self,
        name: Interned<str>,
        span: RelativeSpan,
    ) {
        self.handler.receive(Diagnostic::MissingGivenArgument(MissingGivenArgument { name, span }));
    }

    pub(crate) fn report_duplicate_given_argument(
        &mut self,
        name: Interned<str>,
        original_span: RelativeSpan,
        duplicate_span: RelativeSpan,
    ) {
        self.handler.receive(Diagnostic::DuplicateGivenArgument(DuplicateGivenArgument {
            name,
            original_span,
            duplicate_span,
        }));
    }

    pub(crate) fn report_inaccessible_symbol(
        &mut self,
        symbol_id: GlobalSymbolID,
        span: RelativeSpan,
    ) {
        self.handler.receive(Diagnostic::InaccessibleSymbol(crate::InaccessibleSymbol::new(
            symbol_id, span,
        )));
    }

    pub(crate) fn report_path_segment_not_found(&mut self, identifier: rayc_syntax::Identifier) {
        self.handler.receive(Diagnostic::PathSegmentNotFound(PathSegmentNotFound::new(
            identifier.kind.0,
            identifier.span,
        )));
    }

    pub(crate) fn report_elided_type_is_not_allowed(&mut self, span: RelativeSpan) {
        self.handler.receive(Diagnostic::ElidedTypeIsNotAllowed(ElidedTypeIsNotAllowed::new(span)));
    }

    pub(crate) fn report_type_inference_not_allowed(
        &mut self,
        identifier: &rayc_syntax::Identifier,
        expected: usize,
    ) {
        self.handler.receive(Diagnostic::TypeInferenceNotAllowedInArguments(
            TypeInferenceNotAllowedInArguments::new(
                identifier.kind.0.clone(),
                identifier.span(),
                expected,
            ),
        ));
    }

    pub(crate) fn report_explicit_type_arguments_not_allowed(&mut self, span: RelativeSpan) {
        self.handler.receive(Diagnostic::ExplicitTypeArgumentsNotAllowed(
            ExplicitTypeArgumentsNotAllowed::new(span),
        ));
    }

    pub(crate) fn report_type_argument_arity_mismatch(
        &mut self,
        span: RelativeSpan,
        expected: usize,
        actual: usize,
    ) {
        self.handler.receive(Diagnostic::TypeArgumentArityMismatch(
            TypeArgumentArityMismatch::new(span, expected, actual),
        ));
    }

    pub(crate) fn report_type_kind_mismatch(
        &mut self,
        span: RelativeSpan,
        expected: TyKind,
        actual: TyKind,
    ) {
        self.handler
            .receive(Diagnostic::TypeKindMismatch(TypeKindMismatch::new(span, expected, actual)));
    }
}

/// Finds the symbol that `path` names, looking up each segment and ignoring
/// its arguments. A path rooted at `this`, or with a `.` that no segment
/// follows, names no symbol.
pub(crate) async fn find_path_target(
    engine: &TrackedEngine,
    site: GlobalSymbolID,
    path: &Path,
) -> Option<GlobalSymbolID> {
    let root = path.root()?;
    let mut target = match &root {
        PathRoot::Segment(segment) => {
            find_path_symbol(engine, site, None, &segment.identifier()?.kind.0).await?
        }
        PathRoot::Target(_) | PathRoot::Super(_) => {
            find_module_path_root(engine, site, &root).await?
        }
        PathRoot::This(_) => return None,
    };

    for part in path.rest() {
        let name = part.segment()?.identifier()?.kind.0;
        target = find_path_symbol(engine, site, Some(target), &name).await?;
    }
    Some(target)
}

/// Finds the module that a `target` or `super` path root names from `site`.
///
/// `target` names the root module of the site's target, and `super` names the
/// parent of the module enclosing the site. Returns `None` for `super` in the
/// root module, which has no parent, and for the other path roots, which do
/// not name a module.
pub(crate) async fn find_module_path_root(
    engine: &TrackedEngine,
    site: GlobalSymbolID,
    root: &PathRoot,
) -> Option<GlobalSymbolID> {
    match root {
        PathRoot::Target(_) => Some(find_target_root(engine, site).await),
        PathRoot::Super(_) => find_super_module(engine, site).await,
        PathRoot::This(_) | PathRoot::Segment(_) => None,
    }
}

/// Finds the root module of the target of `site`, which `target` names.
pub(crate) async fn find_target_root(
    engine: &TrackedEngine,
    site: GlobalSymbolID,
) -> GlobalSymbolID {
    site.target_id.make_global(engine.get_target_root_module_id(site.target_id).await)
}

/// Finds the parent of the module enclosing `site`, which `super` names, or
/// `None` in the root module.
pub(crate) async fn find_super_module(
    engine: &TrackedEngine,
    site: GlobalSymbolID,
) -> Option<GlobalSymbolID> {
    let closest_module_id = engine.get_closest_module_id(site).await;
    engine.get_parent_global(site.target_id.make_global(closest_module_id)).await
}

/// Finds the symbol named `name` inside `previous`, or, for the first segment
/// of a path, among the names visible from `site`.
///
/// This is shared by the resolver and by polymorphic-variable discovery, which
/// runs before a resolver can be built for the signature being discovered.
pub async fn find_path_symbol(
    engine: &TrackedEngine,
    site: GlobalSymbolID,
    previous: Option<GlobalSymbolID>,
    name: &str,
) -> Option<GlobalSymbolID> {
    // A later segment names a member of the symbol before it.
    if let Some(previous) = previous {
        return engine.get_member_by_name(previous, name).await;
    }

    // The first segment names a member of the closest enclosing module...
    let closest_module_id = engine.get_closest_module_id(site).await;
    let closest_module_id = site.target_id.make_global(closest_module_id);
    if let Some(local) = engine.get_member_by_name(closest_module_id, name).await {
        return Some(local);
    }

    // ...or a name that the module imports, which can't collide with a
    // member...
    if let Some(imported) = engine.get_imports(closest_module_id).await.get(name) {
        return Some(imported);
    }

    // ...or, after the names of the module, the root of an explicitly linked
    // target.
    find_target_root_by_name(engine, site.target_id, name).await
}

/// Finds the root module of the target named `name`, if `target_id` links
/// to it.
pub(crate) async fn find_target_root_by_name(
    engine: &TrackedEngine,
    target_id: TargetID,
    name: &str,
) -> Option<GlobalSymbolID> {
    let targets = engine.query(&rayc_target::MapKey).await;
    let linked_target_id = *targets.get(name)?;
    let linked = engine.query(&rayc_target::LinkKey { target_id }).await;
    if !linked.contains(&linked_target_id) {
        return None;
    }
    Some(linked_target_id.make_global(engine.get_target_root_module_id(linked_target_id).await))
}
