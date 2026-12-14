use qbice::storage::intern::Interned;
use rayc_lexical::tree::RelativeSpan;
use rayc_qbice::TrackedEngine;
use rayc_source_file::SourceElement;
use rayc_syntax::pattern::{Name as NameSyn, Pattern as PatternSyn};
use rayc_type::ty::{Mutability, Ty, application::View as AppView, lifetime::Lifetime};
use rayc_typed_ast::{
    name_binding::{
        BindingMode, NameBinding, NameBindingGroupID, PatternBinding, PatternProjection, Source,
    },
    typed_function::TypedFunctionID,
};

use crate::{
    diagnostic::{
        IncompatiblePatternTest, IncompatibleTuplePatternLength, PatternTest,
        TypeMustBeKnownAtThisPoint,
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
            self.current_ty = typed_ast_builder.force_latest(&self.current_ty).await;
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
        test: PatternTest,
        pattern_test_span: RelativeSpan,
        typed_ast_builder: &mut TAstBuilder,
    ) -> bool {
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
                            .pattern_test(test)
                            .pattern_span(pattern_test_span)
                            .found_ty(self.current_ty.clone())
                            .build(),
                    );

                    return false;
                }

                Ty::Inference(_) => {
                    typed_ast_builder.push_diagnostic(
                        TypeMustBeKnownAtThisPoint::builder().span(view.scrutinee_span).build(),
                    );

                    return false;
                }

                Ty::SelfInstance(_) | Ty::EffectRow(_) | Ty::Lifetime(_) => {
                    panic!("non start-kinded type")
                }
            };

            #[allow(clippy::single_match_else)]
            match (test, application) {
                // voila, found a match
                (PatternTest::Tuple, AppView::Tuple(_)) => return true,

                _ => {
                    typed_ast_builder.push_diagnostic(
                        IncompatiblePatternTest::builder()
                            .pattern_test(test)
                            .pattern_span(pattern_test_span)
                            .found_ty(self.current_ty.clone())
                            .build(),
                    );

                    return false;
                }
            }
        }
    }

    async fn insert_name_binding_from_pattern(
        mut self,
        scrutinee_view: ScrutineeView<'_>,
        pat: &PatternSyn,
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
                    // peel references until we see a tuple type
                    if !self
                        .peel_references(
                            scrutinee_view,
                            PatternTest::Tuple,
                            tuple.span(),
                            typed_ast_builder,
                        )
                        .await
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

                    for ((i, elem_ty), elem_pat) in
                        tuple_view.args().iter().enumerate().zip(tuple.patterns())
                    {
                        let mut sub_state = self.clone();

                        sub_state.current_ty = elem_ty.clone();
                        sub_state.projection.push(PatternProjection::Tuple(i));

                        sub_state
                            .insert_name_binding_from_pattern(
                                scrutinee_view,
                                &elem_pat,
                                typed_ast_builder,
                            )
                            .await;
                    }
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
    pub(crate) async fn insert_name_binding_to_group_from_pattern(
        &mut self,
        group_id: NameBindingGroupID,
        pat: &PatternSyn,
        ty: &Interned<Ty>,
        source: Source,
        scrutinee_span: RelativeSpan,
    ) {
        let scrutinee_view = ScrutineeView::new(source, scrutinee_span, ty, group_id);
        let pattern_state = PatternState::new(scrutinee_view.ty.clone());
        pattern_state.insert_name_binding_from_pattern(scrutinee_view, pat, self).await;
    }
}
