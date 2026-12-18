//! Drop check: which regions of a value its drop may use.

use qbice::storage::intern::Interned;
use rayc_hash::FxHashSet;
use rayc_ir::{
    address::{Local, Projection},
    cfg::{AddressDrop, Instruction},
    ir_function::IRFunction,
};
use rayc_qbice::TrackedEngine;
use rayc_semantic_element::{
    drop_plan::{DropPlan, GeneratedDropBody, get_drop_plan},
    struct_body::get_struct_body,
    variant_payload_ty::get_variant_payload_ty,
};
use rayc_type::{
    subst::Substitutable,
    ty::{Ty, application::View as ApplicationView, lifetime::RegionID},
};

/// The regions of a function body that some drop of their owner may use.
#[derive(Debug, Clone, Default)]
pub struct DropRegions {
    regions: FxHashSet<RegionID>,
}

impl DropRegions {
    /// Collects the regions that the drops in the reachable blocks of
    /// `function` may use.
    pub async fn collect(engine: &TrackedEngine, function: &IRFunction) -> Self {
        let mut collector = DropRegionCollector {
            engine,
            visited: FxHashSet::default(),
            regions: FxHashSet::default(),
        };

        let reachables = function.reachables();
        for block_id in reachables.blocks() {
            for instruction in function.block_instructions(block_id) {
                collector.record_instruction(function, instruction).await;
            }
        }

        Self { regions: collector.regions }
    }

    /// Returns whether some drop of the owner of `region` may use it.
    #[must_use]
    pub fn contains(&self, region: RegionID) -> bool { self.regions.contains(&region) }
}

/// Walks the drops of a function body for [`DropRegions::collect`].
struct DropRegionCollector<'e> {
    engine: &'e TrackedEngine,

    /// The pairs of a dropped type and its dictionary walked already. Walking
    /// one again would find the same regions.
    visited: FxHashSet<(Interned<Ty>, Interned<Ty>)>,

    regions: FxHashSet<RegionID>,
}

impl DropRegionCollector<'_> {
    /// Records the regions that the drop performed by `instruction`, if any,
    /// may use.
    async fn record_instruction(&mut self, function: &IRFunction, instruction: &Instruction) {
        match instruction {
            Instruction::AddressDrop(drop) => self.record_place_drop(function, drop).await,
            Instruction::EnumDrop(drop) => {
                for drop in drop.address_drops() {
                    self.record_place_drop(function, drop).await;
                }
            }
            Instruction::ExprDiscard(discard) => {
                let ty = function.get_expression(discard.expression()).ty().clone();
                self.record_drop(&ty, discard.drop_instance()).await;
            }

            // None of them drops a value.
            Instruction::Expression(_)
            | Instruction::Store(_)
            | Instruction::ScopePush(_)
            | Instruction::ScopePop(_) => {}
        }
    }

    /// Records the regions that dropping the place of `drop` may use.
    async fn record_place_drop(&mut self, function: &IRFunction, drop: &AddressDrop) {
        // Only a variable owns the regions of its type: those of parameters and
        // captures are universal or external, and live everywhere anyway.
        let Some(Local::Variable(variable_id)) = drop.address().local() else {
            return;
        };

        let variable_ty = function.get_variable(variable_id).ty().clone();
        match self.dropped_place_type(&variable_ty, drop.address().projections()).await {
            Some(place_ty) => self.record_drop(&place_ty, drop.drop_instance()).await,

            None => self.record_all(&variable_ty),
        }
    }

    /// Returns the type of the component of `ty` that `projections` select,
    /// or `None` when they dereference a pointer.
    async fn dropped_place_type(
        &self,
        ty: &Interned<Ty>,
        projections: &[Projection],
    ) -> Option<Interned<Ty>> {
        // TODO: The type is not normalized: a component whose shape does not
        // match its dictionary is treated conservatively.
        let mut ty = ty.clone();

        for projection in projections {
            ty = match projection {
                Projection::Tuple(index) => ty.as_tuple_view()?.args().get(*index)?.clone(),

                // Substituting the variable's own type arguments keeps the
                // regions of its type.
                Projection::Field(field_id) => {
                    let struct_ = ty.as_struct_view()?;
                    let substitution = struct_.create_subst(self.engine).await;
                    let body = self.engine.get_struct_body(struct_.symbol_id()).await;
                    body[*field_id].ty().apply_subst_or_clone(&substitution, self.engine).await
                }

                Projection::VariantPayload(variant_id) => {
                    let enum_ = ty.as_enum_view()?;
                    let substitution = enum_.create_subst(self.engine).await;
                    self.engine
                        .get_variant_payload_ty(*variant_id)
                        .await?
                        .apply_subst_or_clone(&substitution, self.engine)
                        .await
                }

                Projection::Deref | Projection::RawDeref => return None,
            };
        }

        Some(ty)
    }

    /// Records the regions of `ty` that dropping a value of `ty` with
    /// `dictionary` may use.
    #[allow(clippy::match_same_arms)]
    async fn record_drop(&mut self, ty: &Interned<Ty>, dictionary: &Interned<Ty>) {
        // TODO: We walk the type without normalizing it, so the type and
        // dictionary shape may not match. In those case, we simply collect all
        // regions of the type, which is sound but imprecise. Whether this is
        // a problem in practice is to be seen.

        if !self.visited.insert((ty.clone(), dictionary.clone())) {
            return;
        }

        Box::pin(async move {
            let Ty::Application(application) = &**dictionary else {
                // A dictionary given to the current function may do anything
                // with the value.
                self.record_all(ty);
                return;
            };

            match application.view() {
                // Nothing runs.
                ApplicationView::NoOpDropInstance(_) => {}

                // Each element is dropped with its own dictionary.
                ApplicationView::TupleDropInstance(view) => {
                    let Some(tuple) = ty.as_tuple_view() else {
                        self.record_all(ty);
                        return;
                    };

                    for (element, dictionary) in tuple.args().iter().zip(view.element_instances()) {
                        self.record_drop(element, dictionary).await;
                    }
                }

                // Only the captures are dropped, each with its own dictionary;
                // the rest of the closure type is never touched.
                ApplicationView::ClosureDropInstance(view) => {
                    let Some(captured) = ty
                        .as_closure_view()
                        .and_then(|closure| closure.captured_tuple().as_tuple_view())
                    else {
                        self.record_all(ty);
                        return;
                    };

                    for (capture, dictionary) in
                        captured.args().iter().zip(view.capture_instances())
                    {
                        self.record_drop(capture, dictionary).await;
                    }
                }

                // A generated `Drop` drops the fields as its plan says, which
                // is exactly what the generated body does.
                ApplicationView::GeneratedAdtDropInstance(view) => {
                    self.record_generated_drop(ty, view.external_instances()).await;
                }

                // A declared instance may use anything the value reaches, and
                // a suspended coroutine holds locals its type does not show.
                ApplicationView::Instance(_) | ApplicationView::CoroutineDropInstance(_) => {
                    self.record_all(ty);
                }

                ApplicationView::Primitive(_)
                | ApplicationView::Never
                | ApplicationView::Tuple(_)
                | ApplicationView::Pointer(_)
                | ApplicationView::Reference(_)
                | ApplicationView::Struct(_)
                | ApplicationView::Enum(_)
                | ApplicationView::InstanceAssociated(_)
                | ApplicationView::Closure(_)
                | ApplicationView::DefInstance(_)
                | ApplicationView::DefCoroutine(_)
                | ApplicationView::TraitDefCoroutine(_)
                | ApplicationView::ClosureCoroutine(_)
                | ApplicationView::ContinuationDefInstance(_)
                | ApplicationView::CoroutineInstance(_)
                | ApplicationView::Error => {
                    panic!("a non-`Drop` dictionary should not be used to drop a value!")
                }
            }
        })
        .await;
    }

    /// Records the regions of the struct or enum `ty` that its generated
    /// `Drop`, with `external_instances` for the plan's requirements, may use.
    async fn record_generated_drop(
        &mut self,
        ty: &Interned<Ty>,
        external_instances: &[Interned<Ty>],
    ) {
        let Some(adt) = ty.as_adt_view() else {
            self.record_all(ty);
            return;
        };
        let plan = self.engine.get_drop_plan(adt.symbol_id()).await;
        let DropPlan::Generated(plan) = &*plan else {
            self.record_all(ty);
            return;
        };

        // Substituting the dropped type's own arguments into the field and
        // payload types keeps its regions, so their regions are the ones
        // collected.
        let substitution = adt.create_subst(self.engine).await;

        match plan.body() {
            GeneratedDropBody::Struct(fields) => {
                let body = self.engine.get_struct_body(adt.symbol_id()).await;

                for field in fields {
                    let field_ty = body[field.field_id()]
                        .ty()
                        .apply_subst_or_clone(&substitution, self.engine)
                        .await;
                    self.record_drop(
                        &field_ty,
                        &field
                            .dictionary()
                            .instantiate(&substitution, external_instances, self.engine)
                            .await,
                    )
                    .await;
                }
            }

            // Any variant may be the one dropped, so every payload counts.
            GeneratedDropBody::Enum(variants) => {
                for variant in variants {
                    let Some(dictionary) = variant.payload() else { continue };
                    let payload = self
                        .engine
                        .get_variant_payload_ty(variant.variant_id())
                        .await
                        .expect("a variant with a payload dictionary has a payload type")
                        .apply_subst_or_clone(&substitution, self.engine)
                        .await;
                    self.record_drop(
                        &payload,
                        &dictionary
                            .instantiate(&substitution, external_instances, self.engine)
                            .await,
                    )
                    .await;
                }
            }
        }
    }

    /// Records every region of `ty`.
    fn record_all(&mut self, ty: &Ty) {
        self.regions.extend(ty.recursive_iter().filter_map(Ty::as_region));
    }
}
