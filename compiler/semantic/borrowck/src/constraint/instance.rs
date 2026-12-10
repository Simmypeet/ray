//! The constraints of using a dictionary: the trait reference it must
//! implement, what it was built from, and the drops it performs.

use qbice::storage::intern::Interned;
use rayc_ir::cfg::Point;
use rayc_semantic_element::{
    drop_plan::{DropPlan, get_drop_plan},
    parameter::get_parameter_map,
};
use rayc_symbol::{
    GlobalSymbolID,
    core_item::{CoreItem, get_core_item},
};
use rayc_type::{
    poly_var::{build_subst_from_args, get_enclosing_poly_var_maps},
    subst::{Subst, Substitutable},
    trait_ref::TraitRef,
    ty::{
        Ty,
        application::{CoroutineDropInstanceView, View as ApplicationView},
        args::Args,
    },
    variance::Variance,
};

use super::ConstraintCollector;

impl ConstraintCollector<'_> {
    /// Collects the constraints of dropping a value of type `value_ty` with the
    /// `Drop` dictionary `drop_instance`: `value_ty <: implementor`.
    pub(super) async fn collect_drop(
        &mut self,
        point: Point,
        value_ty: &Interned<Ty>,
        drop_instance: &Interned<Ty>,
    ) {
        // A no-op dictionary reads nothing of the value.
        if drop_instance.is_no_op_drop_instance() {
            return;
        }

        // A missing trait reference is recovery from an error reported already.
        let Ok(trait_ref) = drop_instance.instance_trait_ref(self.solver.engine()).await else {
            return;
        };
        let Some(implementor) = trait_ref.args().interned_iter().next() else {
            return;
        };

        // Only a subtype is required: `collect_drop_dictionary` would require
        // `Drop[value_ty]` exactly, making the regions of the dictionary flow
        // back into those of the place.
        self.relate(point, value_ty, implementor, Variance::Covariant).await;

        self.collect_dictionary_requirements(point, drop_instance).await;
    }

    /// Requires each dictionary that `substitution` passes to an instance
    /// parameter of `symbol_id` to implement the trait reference it declares.
    pub(super) async fn collect_instance_arguments(
        &mut self,
        point: Point,
        symbol_id: GlobalSymbolID,
        substitution: &Subst,
    ) {
        let poly_vars = self.solver.engine().get_enclosing_poly_var_maps(symbol_id).await;

        for (parameter_id, trait_ref) in poly_vars.instances() {
            // The substitution leaves out the parameters of an enclosing
            // declaration that the current function shares.
            let Some(instance) = substitution.get(&parameter_id) else {
                continue;
            };

            let expected = trait_ref.apply_subst_or_clone(substitution, self.solver.engine()).await;
            self.collect_instance(point, instance, &expected).await;
        }
    }

    /// Requires the dictionary `instance` to implement `expected`, which ties
    /// its regions to those of the type arguments it was chosen for, and what
    /// it was built from to hold.
    pub(super) async fn collect_instance(
        &mut self,
        point: Point,
        instance: &Interned<Ty>,
        expected: &TraitRef,
    ) {
        // A missing trait reference is recovery from an error reported already.
        let Ok(actual) = instance.instance_trait_ref(self.solver.engine()).await else {
            return;
        };

        // The two only differ in lifetimes, so this only fails on an error that
        // was reported already.
        if let Some(outlives) = self.solver.relate_trait_refs_without_unify(&actual, expected).await
        {
            for constraint in outlives.iter() {
                self.constraints.add(point, constraint);
            }
        }

        // A dictionary may be built from other dictionaries, to any depth.
        Box::pin(self.collect_dictionary_requirements(point, instance)).await;
    }

    /// Requires what the dictionary `instance` was built from: the where clause
    /// of its instance declaration, and the dictionaries passed to it.
    #[allow(clippy::match_same_arms)]
    pub(super) async fn collect_dictionary_requirements(
        &mut self,
        point: Point,
        instance: &Interned<Ty>,
    ) {
        match &**instance {
            Ty::Application(application) => match application.view() {
                // A declared instance assumes its where clause and instance
                // parameters.
                ApplicationView::Instance(view) => {
                    let substitution = self
                        .solver
                        .engine()
                        .build_subst_from_args(view.symbol_id(), view.args())
                        .await;
                    self.collect_where_clause(point, view.symbol_id(), &substitution).await;
                    self.collect_instance_arguments(point, view.symbol_id(), &substitution).await;
                }

                // One `Drop` dictionary per element of the tuple.
                ApplicationView::TupleDropInstance(view) => {
                    let elements = view
                        .tuple()
                        .as_tuple_view()
                        .expect("a tuple `Drop` instance is built for a tuple type");

                    self.collect_drop_dictionaries(
                        point,
                        elements.args(),
                        view.element_instances(),
                    )
                    .await;
                }

                // One `Drop` dictionary per capture of the closure.
                ApplicationView::ClosureDropInstance(view) => {
                    let captured = view
                        .closure()
                        .as_closure_view()
                        .and_then(|closure| closure.captured_tuple().as_tuple_view())
                        .expect("a closure `Drop` instance is built for a closure type");

                    self.collect_drop_dictionaries(
                        point,
                        captured.args(),
                        view.capture_instances(),
                    )
                    .await;
                }

                // One `Drop` dictionary per requirement of the generated drop
                // plan.
                ApplicationView::GeneratedAdtDropInstance(view) => {
                    let nominal = view
                        .nominal()
                        .as_adt_view()
                        .expect("a nominal `Drop` instance is built for a struct or an enum");
                    let plan = self.solver.engine().get_drop_plan(nominal.symbol_id()).await;

                    if let DropPlan::Generated(plan) = &*plan {
                        let substitution = nominal.create_subst(self.solver.engine()).await;
                        let engine = self.solver.engine().clone();

                        for (requirement, dictionary) in
                            plan.requirements().iter().zip(view.external_instances())
                        {
                            let dropped =
                                requirement.apply_subst_or_clone(&substitution, &engine).await;
                            self.collect_drop_dictionary(point, &dropped, dictionary).await;
                        }
                    }
                }

                // One `Drop` dictionary per upvar of the coroutine: the
                // parameters of the function it suspends.
                ApplicationView::CoroutineDropInstance(view) => {
                    self.collect_coroutine_drop_requirements(point, view).await;
                }

                // The `Coroutine` dictionary of the coroutine that the
                // continuation resumes.
                ApplicationView::ContinuationDefInstance(view) => {
                    let coroutine = view
                        .continuation()
                        .as_struct_view()
                        .map(|continuation| continuation.args()[1].clone())
                        .expect("a continuation `Def` instance is built for a continuation type");
                    let expected = TraitRef::new(
                        self.solver.engine().get_core_item(CoreItem::CoroutineTrait).await,
                        Args::new([coroutine], self.solver.engine()),
                    );

                    self.collect_instance(point, view.coroutine_instance(), &expected).await;
                }

                // Built from a type alone.
                ApplicationView::DefInstance(_)
                | ApplicationView::NoOpDropInstance(_)
                | ApplicationView::CoroutineInstance(_) => {}

                // Not dictionaries.
                ApplicationView::Primitive(_)
                | ApplicationView::Tuple(_)
                | ApplicationView::Pointer(_)
                | ApplicationView::Reference(_)
                | ApplicationView::Struct(_)
                | ApplicationView::Enum(_)
                | ApplicationView::InstanceAssociated(_)
                | ApplicationView::Closure(_)
                | ApplicationView::DefCoroutine(_)
                | ApplicationView::TraitDefCoroutine(_)
                | ApplicationView::ClosureCoroutine(_)
                | ApplicationView::Never
                | ApplicationView::Error => {}
            },

            // Given to the current function, whose caller proved what it
            // requires.
            Ty::PolyVar(_) | Ty::SelfInstance(_) => {}

            // Not dictionaries.
            Ty::EffectRow2(_) | Ty::Inference(_) | Ty::EffectRow(_) | Ty::Lifetime(_) => {}
        }
    }

    /// Requires, at `point`, the `Drop` dictionary of each upvar of a
    /// coroutine's `Drop` dictionary: the parameters of the function it
    /// suspends.
    async fn collect_coroutine_drop_requirements(
        &mut self,
        point: Point,
        view: CoroutineDropInstanceView<'_>,
    ) {
        let coroutine = view
            .coroutine()
            .as_coroutine_view()
            .expect("a coroutine `Drop` instance is built for a coroutine type");
        let engine = self.solver.engine().clone();
        let substitution = coroutine.create_subst(&engine).await;
        let parameters = engine.get_parameter_map(coroutine.signature_id(&engine).await).await;

        for ((_, parameter), dictionary) in parameters.iter().zip(view.upvar_instances()) {
            let upvar = parameter.ty().apply_subst_or_clone(&substitution, &engine).await;
            self.collect_drop_dictionary(point, &upvar, dictionary).await;
        }
    }

    /// Requires, at `point`, each of `dictionaries` to implement `Drop` for
    /// the type of `droppeds` at the same position.
    pub(super) async fn collect_drop_dictionaries(
        &mut self,
        point: Point,
        droppeds: &[Interned<Ty>],
        dictionaries: &[Interned<Ty>],
    ) {
        for (dropped, dictionary) in droppeds.iter().zip(dictionaries) {
            self.collect_drop_dictionary(point, dropped, dictionary).await;
        }
    }

    /// Requires, at `point`, `dictionary` to implement `Drop[dropped]`.
    pub(super) async fn collect_drop_dictionary(
        &mut self,
        point: Point,
        dropped: &Interned<Ty>,
        dictionary: &Interned<Ty>,
    ) {
        let expected = TraitRef::new(
            self.solver.engine().get_core_item(CoreItem::DropTrait).await,
            Args::new([dropped.clone()], self.solver.engine()),
        );

        self.collect_instance(point, dictionary, &expected).await;
    }
}
