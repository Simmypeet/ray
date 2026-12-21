use rayc_resolution::{environment::Environment, path::PathResolution, resolver::Resolver};
use rayc_source_file::SourceElement as _;
use rayc_syntax::where_clause::{
    AgreementPredicate as AgreementPredicateSyntax, AttributeItemList,
    MarkerPredicate as MarkerPredicateSyntax, OutlivesPredicate, TypeEquality,
};
use rayc_type::where_clause::{
    AgreementPredicate, AssociatedTypeEquality, MarkerPredicate, Predicate, PredicateKind,
    PredicateOrigin,
};

use crate::where_clause::{
    Diagnostic, InvalidEqualityLeft, InvalidMarkerImplementationPredicate,
    InvalidMarkerImplementationPredicateKind, UnknownAttributePredicate, resolve,
};

pub(super) async fn resolve_attribute_predicates(
    env: &Environment<'_>,
    resolver: &mut Resolver<'_>,
    diagnostics: &mut Vec<Diagnostic>,
    attribute_predicate: &rayc_syntax::where_clause::AttributePredicate,
    is_marker_implementation: bool,
    predicates: &mut Vec<Predicate>,
) {
    let Some(ident) = attribute_predicate.attribute().and_then(|x| x.name()) else {
        return;
    };

    // currently, we only support the `linear` attribute predicate
    if &*ident.kind.0 != "linear" {
        let diag = UnknownAttributePredicate { span: ident.span(), found: ident.kind.0 };
        diagnostics.push(diag.into());
        return;
    }

    let path = attribute_predicate.items();
    for path in path.iter().flat_map(AttributeItemList::paths) {
        // this one is a failed resolution
        let Ok(resolution) = resolver.resolve_path(env, &path).await else {
            continue;
        };

        match resolution {
            PathResolution::PolyVar(member_id) => {}
            PathResolution::ResolvedInstanceMember(inst_mem) => {}

            PathResolution::Def(def) => {
                todo!()
            }
            PathResolution::ExternDef(extern_def) => todo!(),
            PathResolution::Module(module) => todo!(),
            PathResolution::Effect(effect) => todo!(),
            PathResolution::Trait(trait_ref) => todo!(),
            PathResolution::Marker(global) => todo!(),
            PathResolution::Struct(_) => todo!(),
            PathResolution::Enum(_) => todo!(),
            PathResolution::Variant(variant) => todo!(),
            PathResolution::Instance(instance) => todo!(),
            PathResolution::SelfInstance(self_instance) => todo!(),
            PathResolution::TraitMember(trait_member) => todo!(),
            PathResolution::UnresolvedInstanceMember(unresolved_instance_member) => todo!(),
            PathResolution::EffectOperation(effect_operation) => todo!(),
            PathResolution::ImplMember(impl_member) => todo!(),
        }
    }
}

pub(super) async fn resolve_type_equality(
    env: &Environment<'_>,
    resolver: &mut Resolver<'_>,
    diagnostics: &mut Vec<Diagnostic>,
    equality: &TypeEquality,
    is_marker_implementation: bool,
) -> Option<Predicate> {
    let _ = equality;

    // Marker implementations only accept marker predicates.
    if is_marker_implementation {
        diagnostics.push(Diagnostic::InvalidMarkerImplementationPredicate(
            InvalidMarkerImplementationPredicate {
                span: equality.equals().map_or_else(|| equality.span(), |equals| equals.span()),
                kind: InvalidMarkerImplementationPredicateKind::NonMarkerPredicate,
            },
        ));
        return None;
    }

    // Incomplete constraints already have parser diagnostics.
    let (Some(left), Some(right)) = (equality.left(), equality.right()) else {
        return None;
    };
    let left_span = left.span();

    // Infer the left operand's kind, then check the right against it.
    let left = resolver.infer_type_term(env, &left).await;
    let right = resolver.resolve_type_term(env, &right, left.kind_of(env.engine()).await).await;

    match left.is_opaque_projection() {
        Some(true) => {}
        Some(false) => {
            diagnostics
                .push(Diagnostic::InvalidEqualityLeft(InvalidEqualityLeft { span: left_span }));
            return None;
        }
        None => return None,
    }

    Some(Predicate::new(
        PredicateKind::AssociatedTypeEquality(AssociatedTypeEquality::new(left, right)),
        equality.span(),
        PredicateOrigin::Declared,
    ))
}

pub(super) async fn resolve_marker_predicate(
    env: &Environment<'_>,
    resolver: &mut Resolver<'_>,
    diagnostics: &mut Vec<Diagnostic>,
    predicate: &MarkerPredicateSyntax,
    is_marker_implementation: bool,
) -> Option<Predicate> {
    // Incomplete predicates already have parser diagnostics.
    let (Some(implementor_syntax), Some(marker_syntax)) =
        (predicate.implementor(), predicate.marker())
    else {
        return None;
    };

    let implementor = resolver.resolve_type(env, &implementor_syntax).await;
    let marker_id = resolver.resolve_marker_path(env, &marker_syntax).await.ok();
    if implementor.contains_error() {
        return None;
    }

    if is_marker_implementation && implementor.as_poly_var().is_none() {
        diagnostics.push(Diagnostic::InvalidMarkerImplementationPredicate(
            InvalidMarkerImplementationPredicate {
                span: implementor_syntax.span(),
                kind: InvalidMarkerImplementationPredicateKind::NonVariableImplementor,
            },
        ));
        return None;
    }

    Some(Predicate::new(
        PredicateKind::Marker(MarkerPredicate::new(marker_id?, implementor)),
        predicate.span(),
        PredicateOrigin::Declared,
    ))
}

pub(super) async fn resolve_agreement(
    env: &Environment<'_>,
    resolver: &mut Resolver<'_>,
    diagnostics: &mut Vec<Diagnostic>,
    syntax: &AgreementPredicateSyntax,
    is_marker_implementation: bool,
) -> Option<Predicate> {
    let (Some(left), Some(right)) = (syntax.left(), syntax.right()) else {
        return None;
    };

    let left = resolver.resolve_effect_row(env, &left).await;
    let right = resolver.resolve_effect_row(env, &right).await;
    if left.contains_error() || right.contains_error() {
        return None;
    }

    // Marker implementations only accept marker predicates.
    if is_marker_implementation {
        diagnostics.push(Diagnostic::InvalidMarkerImplementationPredicate(
            InvalidMarkerImplementationPredicate {
                span: syntax.span(),
                kind: InvalidMarkerImplementationPredicateKind::NonMarkerPredicate,
            },
        ));
        return None;
    }

    Some(Predicate::new(
        PredicateKind::Agreement(AgreementPredicate::new(left, right)),
        syntax.span(),
        PredicateOrigin::Declared,
    ))
}

pub(super) async fn resolve_outlives_predicate(
    env: &Environment<'_>,
    resolver: &mut Resolver<'_>,
    diagnostics: &mut Vec<Diagnostic>,
    syntax: &OutlivesPredicate,
    is_marker_implementation: bool,
) -> Option<rayc_type::where_clause::OutlivesPredicate> {
    let (Some(bounded_syntax), Some(bound_syntax)) = (syntax.bounded(), syntax.bound()) else {
        return None;
    };

    let bounded = resolver.infer_type_term(env, &bounded_syntax).await;
    let bound = resolver.resolve_lifetime(env, &bound_syntax).await;
    if bounded.contains_error() || bound.contains_error() {
        return None;
    }

    // Marker implementations only accept marker predicates.
    if is_marker_implementation {
        diagnostics.push(Diagnostic::InvalidMarkerImplementationPredicate(
            InvalidMarkerImplementationPredicate {
                span: syntax.span(),
                kind: InvalidMarkerImplementationPredicateKind::NonMarkerPredicate,
            },
        ));
        return None;
    }

    Some(rayc_type::where_clause::OutlivesPredicate::new(bounded, bound))
}
