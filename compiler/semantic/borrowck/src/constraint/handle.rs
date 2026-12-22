use qbice::storage::intern::Interned;
use rayc_ir::cfg::{Handle, Point};
use rayc_semantic_element::parameter::get_parameter_map;
use rayc_symbol::{
    GlobalSymbolID,
    core_item::{CoreItem, get_core_item},
    parent::get_parent_global,
};
use rayc_type::{
    signature::get_return_type,
    subst::{Subst, Substitutable},
    trait_ref::TraitRef,
    ty::{Ty, args::Args},
    variance::Variance,
};

use super::ConstraintCollector;

impl ConstraintCollector<'_> {
    pub(super) async fn collect_handle(
        &mut self,
        point: Point,
        handle: &Handle,
        ty: &Interned<Ty>,
    ) {
        // For a continuation of type `Continuation[r, c]`:
        //
        // - `typeof(value) <: r`;
        // - the dictionary of the `handle` implements `Coroutine[c]`;
        // - `Coroutine[c].Return <: ty`;
        // - `Coroutine[c].Effect` flows into the forwarded effect past the
        //   handled labels;
        // - the forwarded effect is performed in the effect of this function.
        let (resume_ty, coroutine_ty) = self.continuation_arguments(handle);

        // The coroutine continues with the value it is resumed with.
        let value_ty = self.function.get_expression(handle.value()).ty();
        self.relate(point, value_ty, &resume_ty, Variance::Covariant).await;

        // The dictionary tells what the coroutine returns and performs, so
        // its regions are tied to those of the coroutine that is resumed.
        let engine = self.solver.engine().clone();
        let instance = handle.coroutine_instance();
        let expected = TraitRef::new(
            engine.get_core_item(CoreItem::CoroutineTrait).await,
            Args::new([coroutine_ty], &engine),
        );
        self.collect_instance(point, instance, &expected).await;

        let return_ty = Ty::new_instance_associated(
            engine.get_core_item(CoreItem::CoroutineReturn).await,
            instance.clone(),
            [],
            &engine,
        )
        .await;
        self.relate(point, &return_ty, ty, Variance::Covariant).await;

        // Every effect of the coroutine is either handled by a clause or
        // forwarded.
        let mut labels = Vec::with_capacity(handle.handled_effects().len());
        for (effect_id, handled) in handle.handled_effects() {
            labels.push(handled.label(effect_id, &engine).await);

            // Handling an effect requires its where clause, as performing
            // it does.
            self.collect_where_clause(point, effect_id, handled.substitution()).await;
            self.collect_instance_arguments(point, effect_id, handled.substitution()).await;
        }
        let coroutine_effect = Ty::new_instance_associated(
            engine.get_core_item(CoreItem::CoroutineEffect).await,
            instance.clone(),
            [],
            &engine,
        )
        .await;

        self.collect_effect_flow(point, &coroutine_effect, &labels, handle.forwarded_effect())
            .await;

        // A forwarded operation is performed in the effect of this function.
        self.collect_introduced_effect(point, handle.forwarded_effect()).await;
    }

    pub(super) async fn collect_clauses(&mut self, point: Point, handle: &Handle) {
        let engine = self.solver.engine().clone();

        for (operation_id, block) in handle.clauses() {
            let effect_id = engine
                .get_parent_global(operation_id)
                .await
                .expect("an operation should belong to an effect");
            let substitution = handle.handled_effect(effect_id).substitution();
            let (continuation, arguments) = self
                .function
                .block_params(block)
                .split_last()
                .expect("a clause receives the continuation");

            let parameters = engine.get_parameter_map(operation_id).await;
            for ((_, parameter), argument) in parameters.iter().zip(arguments) {
                let given_ty = parameter.ty().apply_subst_or_clone(substitution, &engine).await;
                let argument_ty = self.function.get_expression(*argument).ty();
                self.relate(point, &given_ty, argument_ty, Variance::Covariant).await;
            }

            let given_ty = self.clause_continuation_ty(handle, operation_id, substitution).await;
            let continuation_ty = self.function.get_expression(*continuation).ty();
            self.relate(point, &given_ty, continuation_ty, Variance::Covariant).await;
        }
    }

    async fn clause_continuation_ty(
        &self,
        handle: &Handle,
        operation_id: GlobalSymbolID,
        substitution: &Subst,
    ) -> Interned<Ty> {
        let engine = self.solver.engine();
        let (_, coroutine_ty) = self.continuation_arguments(handle);
        let result_ty = engine
            .get_return_type(operation_id)
            .await
            .apply_subst_or_clone(substitution, engine)
            .await;

        Ty::new_struct(
            engine.get_core_item(CoreItem::ContinuationStruct).await,
            Args::new([result_ty, coroutine_ty], engine),
            engine,
        )
    }

    fn continuation_arguments(&self, handle: &Handle) -> (Interned<Ty>, Interned<Ty>) {
        let continuation_ty = self.function.get_expression(handle.continuation()).ty();
        let Some([resume_ty, coroutine_ty]) =
            continuation_ty.as_struct_view().map(|continuation| continuation.args())
        else {
            panic!("the continuation of a `handle` should be a `Continuation[r, c]`");
        };

        (resume_ty.clone(), coroutine_ty.clone())
    }
}
