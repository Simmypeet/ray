use qbice::storage::intern::Interned;
use rayc_lexical::tree::RelativeSpan;
use rayc_qbice::TrackedEngine;
use rayc_semantic_element::variant_payload_ty::get_variant_payload_ty;
use rayc_source_file::SourceElement;
use rayc_symbol::{GlobalSymbolID, member::get_member_by_name};
use rayc_syntax::{
    Identifier,
    pattern::{Name as NameSyn, Pattern as PatternSyn},
};
use rayc_type::{
    subst::{Subst, Substitutable},
    ty::{Mutability, Ty, application::View as AppView, lifetime::Lifetime},
};
use rayc_typed_ast::{
    name_binding::{
        BindingMode, NameBinding, NameBindingGroupID, PatternBinding, PatternProjection, Source,
    },
    typed_expr::r#match::Check,
    typed_function::TypedFunctionID,
};

use crate::{
    diagnostic::{
        IncompatiblePatternTest, IncompatibleTuplePatternLength,
        MismatchedVariantBidingExpectation, PatternTest, TypeMustBeKnownAtThisPoint,
        UnexpectedRefutablePattern, UnknownVariantNameInPatternMatching,
    },
    tast_builder::TAstBuilder,
};

#[derive(Debug, Clone)]
struct PatternState {
    projection: Vec<PatternProjection>,
    // When encountering the name binding, what we'll do with it.
    binding_mode: BindingMode,
    current_ty: Interned<Ty>,
}

impl PatternState {
    const fn new(current_ty: Interned<Ty>) -> Self {
        Self { projection: Vec::new(), binding_mode: BindingMode::Value, current_ty }
    }
}

enum PatternTestSyn {
    Tuple,
    Variant(Identifier),
}

impl PatternTestSyn {
    fn into_pattern_test(self) -> PatternTest {
        match self {
            Self::Tuple => PatternTest::Tuple,
            Self::Variant(_) => PatternTest::Variant,
        }
    }
}

enum TestResolveResult {
    Success,
    Variant(GlobalSymbolID, Subst),
}

impl PatternState {
    fn materialize_name_binding(
        self,
        name: &NameSyn,
        scrutinee: ScrutineeView,
        engine: &TrackedEngine,
        current_function_id: TypedFunctionID,
    ) -> Option<NameBinding> {
        let ident = name.identifier()?;

        if &*ident.kind.0 == "_" {
            return None;
        }

        let mutability = Mutability::from_is_mutable_bool(name.mut_keyword().is_some());

        let pattern_binding = PatternBinding::builder()
            .scrutinee(scrutinee.scrutinee)
            .binding_mode(self.binding_mode)
            .projections(self.projection)
            .build();

        let ty = match self.binding_mode {
            BindingMode::Value => self.current_ty,
            BindingMode::Reference(mutability) => Ty::new_reference(
                Ty::new_lifetime(Lifetime::Erased, engine),
                self.current_ty,
                mutability,
                engine,
            ),
        };

        Some(
            NameBinding::builder()
                .name(ident.kind.0.clone())
                .span(ident.span)
                .ty(ty)
                .pattern_binding(pattern_binding)
                .mutability(mutability)
                .declared_in(current_function_id)
                .build(),
        )
    }

    async fn try_peel_once(&mut self, typed_ast_builder: &mut TAstBuilder) -> bool {
        // the head can be reduced further
        if self.current_ty.is_inference_variable() || self.current_ty.is_projection() {
            self.current_ty = typed_ast_builder.force_latest_head(&self.current_ty).await;
        }

        let Some(view) = self.current_ty.as_reference_view() else {
            return false;
        };

        self.projection.push(PatternProjection::Deref);
        self.binding_mode =
            self.binding_mode.lower_bound(BindingMode::Reference(view.mutability()));
        self.current_ty = view.pointee().clone();
        true
    }

    async fn peel_references(
        &mut self,
        view: ScrutineeView<'_>,
        test: PatternTestSyn,
        pattern_test_span: RelativeSpan,
        typed_ast_builder: &mut TAstBuilder,
    ) -> Option<TestResolveResult> {
        loop {
            // peel the reference until we see a non-reference type
            if self.try_peel_once(typed_ast_builder).await {
                continue;
            }

            let application = match &*self.current_ty {
                Ty::Application(application) => application.view(),

                Ty::PolyVar(_) => {
                    typed_ast_builder.push_diagnostic(
                        IncompatiblePatternTest::builder()
                            .pattern_test(test.into_pattern_test())
                            .pattern_span(pattern_test_span)
                            .found_ty(self.current_ty.clone())
                            .build(),
                    );

                    return None;
                }

                Ty::Inference(_) => {
                    typed_ast_builder.push_diagnostic(
                        TypeMustBeKnownAtThisPoint::builder().span(view.scrutinee_span).build(),
                    );

                    return None;
                }

                Ty::SelfInstance(_) | Ty::EffectRow(_) | Ty::Lifetime(_) => {
                    panic!("non start-kinded type")
                }
            };

            #[allow(clippy::single_match_else)]
            return match (&test, application) {
                // voila, found a match
                (PatternTestSyn::Tuple, AppView::Tuple(_)) => Some(TestResolveResult::Success),
                (PatternTestSyn::Variant(ident), AppView::Enum(ty)) => {
                    let member = typed_ast_builder
                        .engine
                        .get_member_by_name(ty.symbol_id(), &ident.kind)
                        .await;

                    match member {
                        Some(member_id) => {
                            let subst = ty.create_subst(typed_ast_builder.engine()).await;
                            Some(TestResolveResult::Variant(member_id, subst))
                        }
                        None => {
                            typed_ast_builder.push_diagnostic(
                                UnknownVariantNameInPatternMatching::builder()
                                    .variant_name(ident.kind.0.clone())
                                    .pattern_span(pattern_test_span)
                                    .enum_id(ty.symbol_id())
                                    .build(),
                            );

                            None
                        }
                    }
                }

                _ => {
                    typed_ast_builder.push_diagnostic(
                        IncompatiblePatternTest::builder()
                            .pattern_test(test.into_pattern_test())
                            .pattern_span(pattern_test_span)
                            .found_ty(self.current_ty.clone())
                            .build(),
                    );
                    None
                }
            };
        }
    }

    async fn insert_name_binding_from_tuple_pattern(
        mut self,
        scrutinee_view: ScrutineeView<'_>,
        tuple: &rayc_syntax::pattern::Tuple,
        check: &mut Vec<Check>,
        typed_ast_builder: &mut TAstBuilder,
    ) {
        // peel references until we see a tuple type
        if self
            .peel_references(scrutinee_view, PatternTestSyn::Tuple, tuple.span(), typed_ast_builder)
            .await
            .is_none()
        {
            return;
        }

        // it's confirmed earlier that the type is a tuple, so we
        // can safely unwrap here
        let tuple_view = self.current_ty.as_tuple_view().unwrap();

        let tuple_pat_count = tuple.patterns().count();
        if tuple_view.args().len() != tuple.patterns().count() {
            typed_ast_builder.push_diagnostic(
                IncompatibleTuplePatternLength::builder()
                    .pattern_span(tuple.span())
                    .found_len(tuple_view.args().len())
                    .pattern_len(tuple_pat_count)
                    .ty(self.current_ty)
                    .build(),
            );

            return;
        }

        for ((i, elem_ty), elem_pat) in tuple_view.args().iter().enumerate().zip(tuple.patterns()) {
            let mut sub_state = self.clone();

            sub_state.current_ty = elem_ty.clone();
            sub_state.projection.push(PatternProjection::Tuple(i));

            sub_state
                .insert_name_binding_from_pattern(
                    scrutinee_view,
                    &elem_pat,
                    check,
                    typed_ast_builder,
                )
                .await;
        }
    }

    async fn insert_name_binding_from_variant_pattern(
        mut self,
        scrutinee_view: ScrutineeView<'_>,
        variant: &rayc_syntax::pattern::Variant,
        check: &mut Vec<Check>,
        typed_ast_builder: &mut TAstBuilder,
    ) {
        let Some(identifier) = variant.name() else {
            return;
        };
        let Some(TestResolveResult::Variant(variant_id, subst)) = self
            .peel_references(
                scrutinee_view,
                PatternTestSyn::Variant(identifier),
                variant.span(),
                typed_ast_builder,
            )
            .await
        else {
            return;
        };

        let nested_pattern = variant.payload().and_then(|x| x.pattern());
        let variant_payload_ty = typed_ast_builder.engine.get_variant_payload_ty(variant_id).await;

        match (nested_pattern, variant_payload_ty) {
            (Some(nested), Some(mut ty)) => {
                ty.apply_in_place(&subst, &typed_ast_builder.engine).await;

                check.push(Check::new_variant_check(
                    variant_id,
                    self.projection.clone(),
                    variant.span(),
                ));

                self.current_ty = ty;
                self.projection.push(PatternProjection::VariantPayload(variant_id));

                self.insert_name_binding_from_pattern(
                    scrutinee_view,
                    &nested,
                    check,
                    typed_ast_builder,
                )
                .await;
            }

            (None, None) => {}

            (nested_pattern, variant_payload_ty) => {
                typed_ast_builder.push_diagnostic(
                    MismatchedVariantBidingExpectation::builder()
                        .pattern_span(variant.span())
                        .variant_id(variant_id)
                        .provided_payload(nested_pattern.is_some())
                        .variant_expects_payload(variant_payload_ty.is_none())
                        .build(),
                );
            }
        }
    }

    async fn insert_name_binding_from_pattern(
        self,
        scrutinee_view: ScrutineeView<'_>,
        pat: &PatternSyn,
        check: &mut Vec<Check>,
        typed_ast_builder: &mut TAstBuilder,
    ) {
        Box::pin(async move {
            match pat {
                PatternSyn::Name(name) => {
                    let Some(name_binding) = self.materialize_name_binding(
                        name,
                        scrutinee_view,
                        typed_ast_builder.engine(),
                        typed_ast_builder.current_typed_function_id(),
                    ) else {
                        return;
                    };

                    typed_ast_builder.insert_name_binding_to_group(
                        scrutinee_view.name_binding_group_id,
                        name_binding,
                    );
                }

                PatternSyn::Tuple(tuple) => {
                    self.insert_name_binding_from_tuple_pattern(
                        scrutinee_view,
                        tuple,
                        check,
                        typed_ast_builder,
                    )
                    .await;
                }

                PatternSyn::Variant(variant) => {
                    self.insert_name_binding_from_variant_pattern(
                        scrutinee_view,
                        variant,
                        check,
                        typed_ast_builder,
                    )
                    .await;
                }
            }
        })
        .await;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) struct ScrutineeView<'x> {
    scrutinee: Source,
    scrutinee_span: RelativeSpan,
    ty: &'x Interned<Ty>,
    name_binding_group_id: NameBindingGroupID,
}

impl<'x> ScrutineeView<'x> {
    pub const fn new(
        scrutinee: Source,
        scrutinee_span: RelativeSpan,
        ty: &'x Interned<Ty>,
        name_binding_group_id: NameBindingGroupID,
    ) -> Self {
        Self { scrutinee, scrutinee_span, ty, name_binding_group_id }
    }
}

impl TAstBuilder {
    #[expect(clippy::manual_async_fn)] // required for breaking Send depth
    pub(crate) fn insert_name_binding_to_group_from_pattern<'s>(
        &'s mut self,
        group_id: NameBindingGroupID,
        pat: &'s PatternSyn,
        ty: &'s Interned<Ty>,
        source: Source,
        scrutinee_span: RelativeSpan,
    ) -> impl Future<Output = Vec<Check>> + Send + 's {
        async move {
            let scrutinee_view = ScrutineeView::new(source, scrutinee_span, ty, group_id);
            let pattern_state = PatternState::new(scrutinee_view.ty.clone());
            let mut check = Vec::new();
            pattern_state
                .insert_name_binding_from_pattern(scrutinee_view, pat, &mut check, self)
                .await;
            check
        }
    }

    pub(crate) async fn insert_name_binding_to_group_from_irrefutable_pattern(
        &mut self,
        group_id: NameBindingGroupID,
        pat: &PatternSyn,
        ty: &Interned<Ty>,
        source: Source,
        scrutinee_span: RelativeSpan,
    ) {
        let checks = self
            .insert_name_binding_to_group_from_pattern(group_id, pat, ty, source, scrutinee_span)
            .await;

        // no irrefutable check needed at all, great
        if checks.is_empty() {
            return;
        }

        self.push_diagnostic(
            UnexpectedRefutablePattern::builder()
                .pattern_span(pat.span())
                .refutable_patterns(checks.into_iter().map(|x| x.pattern_span()).collect())
                .build(),
        );
    }
}
