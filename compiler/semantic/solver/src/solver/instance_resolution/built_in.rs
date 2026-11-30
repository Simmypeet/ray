//! Dictionaries the compiler builds itself, before lexical and global
//! lookup.

use qbice::storage::intern::Interned;
use rayc_semantic_element::{
    drop_plan::{DropPlan, GeneratedDropPlan, get_drop_plan},
    parameter::get_parameter_map,
};
use rayc_symbol::{
    GlobalSymbolID,
    core_item::{CoreItem, get_core_item},
};
use rayc_type::{
    constraint::outlives::OutlivesConstraints,
    subst::Substitutable,
    trait_ref::TraitRef,
    ty::{Ty, args::Args},
};

use super::{
    InstanceResolutionError, InstanceResolutionObligation, InstanceResolutionResult,
    ResolvedInstance, candidates, resolved::extend_unique_obligations,
};
use crate::{
    Solver,
    explain::{DropComponent, Leaf, Step},
};

impl Solver {
    /// Whether `required` asks the core trait `trait_item`.
    async fn asks_core_trait(&self, required: &TraitRef, trait_item: CoreItem) -> bool {
        required.trait_id() == self.engine().get_core_item(trait_item).await
    }

    /// Returns the type `required` asks the core trait `trait_item` of, or
    /// `None` when it asks something else.
    async fn core_trait_argument<'r>(
        &self,
        required: &'r TraitRef,
        trait_item: CoreItem,
    ) -> Option<&'r Interned<Ty>> {
        let argument = required.single_argument()?;
        self.asks_core_trait(required, trait_item).await.then_some(argument)
    }

    pub(crate) async fn resolve_closure_instance(
        &self,
        required: &TraitRef,
    ) -> Option<ResolvedInstance> {
        // the shape decides before the trait is asked for, as it runs on
        // every requirement
        let closure = required.single_argument()?;
        closure.as_closure_view()?;
        if !self.asks_core_trait(required, CoreItem::DefTrait).await {
            return None;
        }

        Some(ResolvedInstance::new_unconditional(Ty::new_def_instance(
            closure.clone(),
            self.engine(),
        )))
    }

    /// Selects the built-in `Coroutine` dictionary of a coroutine type (or
    /// `&mut` to one), even while its arguments are uninferred.
    pub(crate) async fn resolve_coroutine_instance(
        &self,
        required: &TraitRef,
    ) -> Option<ResolvedInstance> {
        let coroutine = required.single_argument()?;
        coroutine.as_coroutine_behind_reference()?;
        if !self.asks_core_trait(required, CoreItem::CoroutineTrait).await {
            return None;
        }

        Some(ResolvedInstance::new_unconditional(Ty::new_coroutine_instance(
            coroutine.clone(),
            self.engine(),
        )))
    }

    /// Builds the built-in `Def` dictionary of `core.Continuation[r, c]`,
    /// before lexical lookup so a given cannot change how a continuation is
    /// called.
    pub(crate) async fn resolve_continuation_def_instance(
        &mut self,
        required: &TraitRef,
    ) -> Option<InstanceResolutionResult> {
        // Match the core struct by declaration identity before asking for
        // the trait, as most requirements are for neither.
        let continuation = required.single_argument()?;
        let struct_ = continuation.as_struct_view()?;
        if struct_.symbol_id() != self.engine().get_core_item(CoreItem::ContinuationStruct).await
            || !self.asks_core_trait(required, CoreItem::DefTrait).await
        {
            return None;
        }

        // What the call returns and performs is told by the coroutine, so
        // the dictionary is built from the one of the coroutine.
        let [_, coroutine] = struct_.args() else {
            return None;
        };
        let coroutine_trait = self.engine().get_core_item(CoreItem::CoroutineTrait).await;
        let coroutine_requirement =
            TraitRef::new(coroutine_trait, Args::new([coroutine.clone()], self.engine()));

        let step = Step::ContinuationCoroutine;
        let resolution =
            Box::pin(self.resolve_instance_from(coroutine_requirement, Some(step))).await;
        Some(resolution.map(|resolved| {
            let (coroutine_instance, obligations, outlives) = resolved.into_parts();
            let term = Ty::new_continuation_def_instance(
                continuation.clone(),
                coroutine_instance,
                self.engine(),
            );
            ResolvedInstance::new(term, obligations, outlives)
        }))
    }

    pub(crate) async fn resolve_no_op_drop_instance(
        &self,
        required: &TraitRef,
    ) -> Option<ResolvedInstance> {
        let ty = self.core_trait_argument(required, CoreItem::DropTrait).await?;
        let Ty::Application(application) = &**ty else { return None };
        if !matches!(
            application.view(),
            rayc_type::ty::application::View::Primitive(_)
                | rayc_type::ty::application::View::Pointer(_)
                | rayc_type::ty::application::View::Reference(_)
        ) {
            return None;
        }

        Some(ResolvedInstance::new_unconditional(Ty::new_no_op_drop_instance(
            ty.clone(),
            self.engine(),
        )))
    }

    /// Makes `NoDrop` discard its field's dictionary and returns a no-op Drop
    /// dictionary for the wrapper itself.
    pub(crate) async fn resolve_core_no_drop_instance(
        &self,
        required: &TraitRef,
    ) -> Option<ResolvedInstance> {
        // Match the core wrapper by declaration identity before making its
        // intrinsic dictionary.
        let ty = self.core_trait_argument(required, CoreItem::DropTrait).await?;
        let struct_ = ty.as_struct_view()?;
        if struct_.symbol_id() != self.engine().get_core_item(CoreItem::NoDropStruct).await {
            return None;
        }

        Some(ResolvedInstance::new_unconditional(Ty::new_no_op_drop_instance(
            ty.clone(),
            self.engine(),
        )))
    }

    /// Builds the intrinsic `Drop` dictionary for a tuple by resolving one
    /// dictionary for each element.
    pub(crate) async fn resolve_tuple_drop_instance(
        &mut self,
        required: &TraitRef,
    ) -> Option<InstanceResolutionResult> {
        // `required` is not owned by the solver, so its element types can be
        // borrowed while resolving them.
        let tuple = self.core_trait_argument(required, CoreItem::DropTrait).await?;
        let elements = tuple.as_tuple_view()?.args();

        let resolution = self
            .resolve_element_drop_instances(
                elements,
                required.trait_id(),
                DropComponent::TupleElement,
            )
            .await;
        Some(resolution.map(|resolved| {
            let term =
                Ty::new_tuple_drop_instance(tuple.clone(), resolved.instances, self.engine());
            ResolvedInstance::new(term, resolved.obligations, resolved.outlives)
        }))
    }

    /// Builds the intrinsic `Drop` dictionary for a closure by resolving one
    /// dictionary for each capture, exactly like the tuple of its captures.
    pub(crate) async fn resolve_closure_drop_instance(
        &mut self,
        required: &TraitRef,
    ) -> Option<InstanceResolutionResult> {
        let closure = self.core_trait_argument(required, CoreItem::DropTrait).await?;
        let captured_tuple = closure.as_closure_view()?.captured_tuple();

        // Borrowed captures are pointers in the captured tuple, so their
        // dictionaries are no-ops and only by-value captures are dropped.
        let captures = captured_tuple.as_tuple_view()?.args();

        let resolution = self
            .resolve_element_drop_instances(
                captures,
                required.trait_id(),
                DropComponent::ClosureCapture,
            )
            .await;
        Some(resolution.map(|resolved| {
            let term =
                Ty::new_closure_drop_instance(closure.clone(), resolved.instances, self.engine());
            ResolvedInstance::new(term, resolved.obligations, resolved.outlives)
        }))
    }

    /// Builds the intrinsic `Drop` dictionary for a coroutine type from one
    /// dictionary per upvar, which an unresumed coroutine still holds.
    pub(crate) async fn resolve_coroutine_drop_instance(
        &mut self,
        required: &TraitRef,
    ) -> Option<InstanceResolutionResult> {
        let coroutine = self.core_trait_argument(required, CoreItem::DropTrait).await?;
        let view = coroutine.as_coroutine_view()?;

        // The upvars come from the signature of the suspended function,
        // instantiated with the arguments of the coroutine type.
        let engine = self.engine().clone();
        let substitution = view.create_subst(&engine).await;
        let parameters = engine.get_parameter_map(view.signature_id(&engine).await).await;

        let mut upvars = Vec::new();
        for (_, parameter) in parameters.iter() {
            upvars.push(parameter.ty().apply_subst_or_clone(&substitution, &engine).await);
        }

        let resolution = self
            .resolve_element_drop_instances(
                &upvars,
                required.trait_id(),
                DropComponent::CoroutineUpvar,
            )
            .await;

        Some(resolution.map(|resolved| {
            let term =
                Ty::new_coroutine_drop_instance(coroutine.clone(), resolved.instances, &engine);
            ResolvedInstance::new(term, resolved.obligations, resolved.outlives)
        }))
    }

    /// Resolves one `Drop` dictionary per element, naming the failing element
    /// through `component`.
    async fn resolve_element_drop_instances(
        &mut self,
        elements: &[Interned<Ty>],
        drop_trait: GlobalSymbolID,
        component: fn(usize) -> DropComponent,
    ) -> Result<ResolvedElementInstances, InstanceResolutionError> {
        let mut resolved = ResolvedElementInstances::with_capacity(elements.len());

        // Retain the selected element dictionaries, including lexical givens,
        // and propagate every obligation from their proof trees.
        Box::pin(async move {
            for (index, element) in elements.iter().enumerate() {
                let element_requirement =
                    TraitRef::new(drop_trait, Args::new([element.clone()], self.engine()));
                let step = Step::DropComponent(component(index));
                let element = self.resolve_instance_from(element_requirement, Some(step)).await?;
                resolved.push(element);
            }

            Ok(resolved)
        })
        .await
    }

    /// Selects only the dictionary prescribed by a nominal Drop plan.
    pub(crate) async fn resolve_generated_adt_drop_instance(
        &mut self,
        required: &TraitRef,
    ) -> Option<InstanceResolutionResult> {
        let nominal = self.core_trait_argument(required, CoreItem::DropTrait).await?.clone();
        let adt_id = nominal.as_adt_id()?;

        let plan = self.engine().get_drop_plan(adt_id).await;

        match &*plan {
            DropPlan::Explicit(instance_id) => {
                Some(self.resolve_planned_explicit_drop(required, *instance_id).await)
            }
            DropPlan::Linear => {
                self.record_instance(|recorder| recorder.leaf(required, Leaf::LinearType));
                Some(Err(InstanceResolutionError::Failed))
            }
            DropPlan::CannotDerive(error) => {
                self.record_instance(|recorder| {
                    recorder.leaf(required, Leaf::DropPlan(error.clone()));
                });
                Some(Err(InstanceResolutionError::Failed))
            }
            DropPlan::Generated(generated) => {
                let drop_trait = required.trait_id();
                Some(self.resolve_planned_generated_drop(nominal, generated, drop_trait).await)
            }
        }
    }

    async fn resolve_planned_generated_drop(
        &mut self,
        nominal: Interned<Ty>,
        generated: &GeneratedDropPlan,
        drop_trait: GlobalSymbolID,
    ) -> InstanceResolutionResult {
        let adt = nominal.as_adt_view().expect("a nominal type must be a struct or an enum");

        // Substitute the requested nominal arguments into the plan's generic
        // requirements before recursively resolving their Drop dictionaries.
        let substitution = adt.create_subst(self.engine()).await;

        // this is due to the borrow-checker error
        let engine = self.engine().clone();

        Box::pin(async move {
            let mut external =
                ResolvedElementInstances::with_capacity(generated.requirements().len());

            for (index, ty) in generated.requirements().iter().enumerate() {
                let ty = ty.apply_subst_or_clone(&substitution, &engine).await;
                let requirement = TraitRef::new(drop_trait, Args::new([ty], &engine));
                let step = Step::DropComponent(DropComponent::DropPlanRequirement(index));
                external.push(self.resolve_instance_from(requirement, Some(step)).await?);
            }

            let term =
                Ty::new_generated_adt_drop_instance(nominal, external.instances, self.engine());
            Ok(ResolvedInstance::new(term, external.obligations, external.outlives))
        })
        .await
    }

    async fn resolve_planned_explicit_drop(
        &mut self,
        required: &TraitRef,
        instance_id: GlobalSymbolID,
    ) -> InstanceResolutionResult {
        let Some(candidate) = candidates::selected(self, required, instance_id).await else {
            self.record_instance(|recorder| recorder.candidates_failed(required));
            return Err(InstanceResolutionError::Failed);
        };

        // Reuse normal premise and where-clause instantiation, but never
        // collect or rank any other global instance for this nominal type.
        match self.resolve_candidate(candidate).await {
            Ok(resolved) => Ok(resolved),
            Err(failure) => {
                if let Some(err) = failure.as_limit_error() {
                    return Err(err.clone());
                }

                self.record_instance(|recorder| {
                    recorder.candidate_failed(instance_id, &failure);
                    recorder.candidates_failed(required);
                });
                Err(InstanceResolutionError::Failed)
            }
        }
    }

    /// Resolves a compiler-decided dictionary for a fully inferred type, before
    /// lexical lookup so a given cannot override the built-in behavior.
    pub(super) async fn resolve_built_in_instance(
        &mut self,
        required: &TraitRef,
    ) -> Option<InstanceResolutionResult> {
        // The `NoDrop` wrapper's contract discards all Drop implementations,
        // including dictionaries that would otherwise be found lexically.
        if let Some(resolved) = self.resolve_core_no_drop_instance(required).await {
            return Some(Ok(resolved));
        }
        if let Some(resolved) = self.resolve_no_op_drop_instance(required).await {
            return Some(Ok(resolved));
        }

        // The remaining dictionaries are built from those of their parts.
        if let Some(resolution) = self.resolve_tuple_drop_instance(required).await {
            return Some(resolution);
        }
        if let Some(resolution) = self.resolve_generated_adt_drop_instance(required).await {
            return Some(resolution);
        }
        if let Some(resolution) = self.resolve_closure_drop_instance(required).await {
            return Some(resolution);
        }
        if let Some(resolution) = self.resolve_coroutine_drop_instance(required).await {
            return Some(resolution);
        }

        // So does the compiler decide how a continuation is called.
        self.resolve_continuation_def_instance(required).await
    }

    /// Resolves a dictionary that its type alone determines, before the
    /// readiness check so it is available while inference is still running.
    pub(super) async fn resolve_early_built_in_instance(
        &mut self,
        required: &TraitRef,
    ) -> Option<InstanceResolutionResult> {
        if let Some(resolved) = self.resolve_closure_instance(required).await {
            return Some(Ok(resolved));
        }
        self.resolve_coroutine_instance(required).await.map(Ok)
    }
}

/// The dictionaries selected for the requirements of one intrinsic `Drop`
/// dictionary, with their proof trees' obligations and constraints.
struct ResolvedElementInstances {
    instances: Vec<Interned<Ty>>,
    obligations: Vec<InstanceResolutionObligation>,
    outlives: OutlivesConstraints,
}

impl ResolvedElementInstances {
    fn with_capacity(capacity: usize) -> Self {
        Self {
            instances: Vec::with_capacity(capacity),
            obligations: Vec::new(),
            outlives: OutlivesConstraints::new(),
        }
    }

    /// Appends the dictionary selected for the next requirement.
    fn push(&mut self, resolved: ResolvedInstance) {
        let (instance, obligations, outlives) = resolved.into_parts();
        self.instances.push(instance);
        extend_unique_obligations(&mut self.obligations, obligations);
        self.outlives = std::mem::take(&mut self.outlives).union(outlives);
    }
}
