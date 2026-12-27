//! The values a type stores, which decide its markers when no explicit
//! implementation applies.

use qbice::storage::intern::Interned;
use rayc_ir::get_ir;
use rayc_semantic_element::{
    parameter::get_parameter_map,
    saved_local::{ClosureCoroutineBodyID, CoroutineBody, get_saved_locals},
    struct_body::get_struct_body,
    variant_payload_ty::get_variant_payload_ty,
};
use rayc_symbol::{GlobalSymbolID, member::get_members};
use rayc_type::{
    poly_var::build_subst_from_args,
    subst::Substitutable,
    ty::{Ty, application::View as ApplicationView},
    where_clause::MarkerPredicate,
};

use super::{rule::MarkerRule, state::CoroutineSavedLocalsVisibility};
use crate::{
    Solver,
    explain::{CoroutineSavedLocal, StructuralComponent},
};

impl Solver {
    fn create_structural_from_components(
        marker_id: GlobalSymbolID,
        components: impl IntoIterator<Item = (StructuralComponent, Interned<Ty>)>,
    ) -> MarkerRule {
        let premises = components
            .into_iter()
            .map(|(component, ty)| (component, MarkerPredicate::new(marker_id, ty)))
            .collect();

        MarkerRule::Structural(premises)
    }

    fn hides_coroutine_body_of(&self, def_id: GlobalSymbolID) -> bool {
        self.marker_entailment.visibility == CoroutineSavedLocalsVisibility::Hidden
            && self.site == def_id
    }

    async fn structural_fields_coroutine(
        &self,
        view: &ApplicationView<'_>,
        marker_id: GlobalSymbolID,
    ) -> MarkerRule {
        let (closure_body_id, subst) = match view {
            ApplicationView::ClosureCoroutine(closure) => (
                CoroutineBody::Closure(ClosureCoroutineBodyID::new(
                    closure.closure_view().owner_id(),
                    closure.closure_view().local_closure_id(),
                )),
                closure.closure_view().create_subst(self.engine()).await,
            ),

            ApplicationView::DefCoroutine(def_coro) => {
                (CoroutineBody::Def(def_coro.def_id()), def_coro.create_subst(self.engine()).await)
            }

            _ => unreachable!(),
        };

        if self.hides_coroutine_body_of(closure_body_id.def_id()) {
            return MarkerRule::CoroutineHidden;
        }

        let mut components = Vec::new();

        match closure_body_id {
            CoroutineBody::Def(def_id) => {
                let params = self.engine().get_parameter_map(def_id).await;

                for (_, param) in params.iter() {
                    components.push((
                        StructuralComponent::CoroutineUpvar(param.span()),
                        param.ty().apply_subst_or_clone(&subst, self.engine()).await,
                    ));
                }
            }

            CoroutineBody::Closure(closure_coroutine_body_id) => {
                let ir = self.engine().get_ir(closure_body_id.def_id()).await;
                let function_id =
                    ir.get_function_id_of_closure(closure_coroutine_body_id.local_closure_id());
                let function = ir.get_function(function_id);
                let closure_context = function.context().assert_as_closure_context();

                for (_, param) in closure_context.parameters() {
                    components.push((
                        StructuralComponent::CoroutineUpvar(Some(param.span())),
                        param.ty().apply_subst_or_clone(&subst, self.engine()).await,
                    ));
                }

                let capture_map = ir
                    .captures_for_function(function_id)
                    .expect("should have a capture map for it");

                for (_, capture) in capture_map.ordered_captures() {
                    components.push((
                        StructuralComponent::CoroutineClosureCapture(capture.span()),
                        capture
                            .storage_ty(self.engine())
                            .apply_subst_or_clone(&subst, self.engine())
                            .await,
                    ));
                }
            }
        }

        // The values the body holds across its suspension points.
        let saved_locals = self.engine().get_saved_locals(closure_body_id).await;
        for saved_local in saved_locals.as_ref().into_iter().flat_map(|x| x.iter()) {
            let origin = saved_local.origin();
            components.push((
                StructuralComponent::CoroutineSavedLocal(CoroutineSavedLocal::new(
                    origin.kind(),
                    origin.span(),
                    origin.suspension_span(),
                )),
                Ty::erase_lifetimes(
                    &saved_local.ty().apply_subst_or_clone(&subst, self.engine()).await,
                    self.engine(),
                )
                .await,
            ));
        }

        Self::create_structural_from_components(marker_id, components)
    }

    /// Returns the values whose marker properties determine the enclosing type,
    /// or `None` for an opaque or ill-kinded type.
    pub(super) async fn structural_fields(&self, goal: &MarkerPredicate) -> MarkerRule {
        match &**goal.implementor() {
            Ty::Application(application) => {
                let view = application.view();
                match &view {
                    ApplicationView::Never | ApplicationView::Primitive(_) => {
                        Self::create_structural_from_components(goal.marker_id(), [])
                    }

                    ApplicationView::Tuple(tuple) => Self::create_structural_from_components(
                        goal.marker_id(),
                        tuple.args().iter().enumerate().map(|(index, ty)| {
                            (StructuralComponent::TupleElement(index), ty.clone())
                        }),
                    ),

                    ApplicationView::Closure(closure) => Self::create_structural_from_components(
                        goal.marker_id(),
                        std::iter::once((
                            StructuralComponent::ClosureCaptures,
                            closure.captured_tuple().clone(),
                        )),
                    ),

                    ApplicationView::Struct(struct_) => {
                        let body = self.engine().get_struct_body(struct_.symbol_id()).await;
                        let subst = self
                            .engine()
                            .build_subst_from_args(struct_.symbol_id(), struct_.args())
                            .await;

                        let mut fields = Vec::new();
                        for (field_id, field) in body.iter() {
                            fields.push((
                                StructuralComponent::StructField(field_id),
                                field.ty().apply_subst_or_clone(&subst, self.engine()).await,
                            ));
                        }

                        Self::create_structural_from_components(goal.marker_id(), fields)
                    }

                    // An enum holds the payload of whichever variant it is, so
                    // each payload type is a field.
                    ApplicationView::Enum(enum_) => {
                        let subst = enum_.create_subst(self.engine()).await;
                        let mut fields = Vec::new();

                        for variant_id in
                            self.engine().get_members(enum_.symbol_id()).await.all_ids()
                        {
                            let variant_id = enum_.symbol_id().target_id.make_global(variant_id);
                            if let Some(payload) =
                                self.engine().get_variant_payload_ty(variant_id).await
                            {
                                fields.push((
                                    StructuralComponent::VariantPayload(variant_id),
                                    payload.apply_subst_or_clone(&subst, self.engine()).await,
                                ));
                            }
                        }

                        Self::create_structural_from_components(goal.marker_id(), fields)
                    }

                    ApplicationView::ClosureCoroutine(_) | ApplicationView::DefCoroutine(_) => {
                        self.structural_fields_coroutine(&view, goal.marker_id()).await
                    }

                    ApplicationView::Pointer(_)
                    | ApplicationView::Reference(_)
                    | ApplicationView::NoOpDropInstance(_)
                    | ApplicationView::TupleDropInstance(_)
                    | ApplicationView::ClosureDropInstance(_)
                    | ApplicationView::TraitDefCoroutine(_)
                    | ApplicationView::ContinuationDefInstance(_)
                    | ApplicationView::CoroutineInstance(_)
                    | ApplicationView::CoroutineDropInstance(_)
                    | ApplicationView::GeneratedAdtDropInstance(_)
                    | ApplicationView::Instance(_)
                    | ApplicationView::InstanceAssociated(_)
                    | ApplicationView::DefInstance(_)
                    | ApplicationView::Error => MarkerRule::Opaque,
                }
            }
            Ty::Inference(_)
            | Ty::PolyVar(_)
            | Ty::SelfInstance(_)
            | Ty::EffectRow(_)
            | Ty::Lifetime(_) => MarkerRule::Opaque,
        }
    }
}
