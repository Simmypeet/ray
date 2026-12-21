use std::collections::BTreeMap;

use qbice::storage::intern::Interned;
use rayc_hash::FxHashSet;
use rayc_qbice::TrackedEngine;
use rayc_resolution::{PredicateConstraint, PredicateObligation};
use rayc_solver::solver::{
    InstanceResolutionError, InstanceResolutionObligation, InstanceResolutionResult,
};
use rayc_type::{
    constraint::{instance_trait_ref::InstanceTraitRef, ty_relate::TyRelate},
    fold::{TyFoldable, TyFolder, fold_pair},
    trait_ref::TraitRef,
    ty::{Ty, TyKind, inference::Inference},
};

use super::{CauseID, ConstraintSolver};
use crate::tast_builder::constraint_solver::{
    constraints::Constraint,
    solve::{ConstraintError, PendingConstraint},
};

/// An implicit instance that unification has not bound yet.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ParkedInstance {
    instance: Interned<Ty>,
    trait_ref: TraitRef,
}

impl ParkedInstance {
    fn inference(&self) -> Option<Inference> { self.instance.as_inference().copied() }

    fn is_resolved(&self) -> bool { self.inference().is_none() }

    /// Checks the instance unification bound against the required trait.
    fn into_check(self, cause_id: CauseID) -> PendingConstraint {
        PendingConstraint::builder()
            .constraint(Constraint::InstanceTraitRef(InstanceTraitRef::new(
                self.instance,
                self.trait_ref,
            )))
            .cause_id(cause_id)
            .build()
    }
}

impl TyFoldable for ParkedInstance {
    async fn fold_with(&self, folder: &mut impl TyFolder, engine: &TrackedEngine) -> Option<Self> {
        fold_pair(&self.instance, &self.trait_ref, folder, engine)
            .await
            .map(|(instance, trait_ref)| Self { instance, trait_ref })
    }
}

/// The parked implicit instances, in the order they were created.
#[derive(Debug, Default)]
pub(super) struct ImplicitInstances {
    // NOTE: We currently, relies on the fact that CauseID is monotonically
    // increasing, so the oldest parked instance is always the first one in the
    // map. Perhaps, there could be a more **explicit** way to track the order.
    parked: BTreeMap<CauseID, ParkedInstance>,
}

impl ImplicitInstances {
    pub(super) fn causes(&self) -> impl Iterator<Item = CauseID> + '_ {
        self.parked.keys().copied()
    }
}

/// Which parked instances a resolution pass may decide.
enum Wanted<'a> {
    All,
    Only(&'a FxHashSet<Inference>),
}

impl Wanted<'_> {
    fn contains(&self, parked: &ParkedInstance) -> bool {
        match self {
            Self::All => true,
            Self::Only(wanted) => {
                parked.inference().is_some_and(|inference| wanted.contains(&inference))
            }
        }
    }
}

impl ConstraintSolver {
    /// Parks the fresh implicit instance `inference` until unification
    /// binds it.
    pub(super) fn park_implicit_instance(
        &mut self,
        inference: Inference,
        trait_ref: TraitRef,
        cause_id: CauseID,
    ) {
        let instance = self.engine().intern(Ty::Inference(inference));
        self.implicit_instances.parked.insert(cause_id, ParkedInstance { instance, trait_ref });
    }

    pub(super) async fn try_take_instance_trait_ref_check(
        &mut self,
        queued: &mut Vec<PendingConstraint>,
    ) {
        let mut removes = Vec::new();

        for (cause_id, parked) in &self.implicit_instances.parked {
            let parked = self.latest(parked).await;

            // has bound into a concrete instance but some other constraints.
            // turn this into a trait-ref check.
            if parked.inference().is_none() {
                removes.push(*cause_id);
                queued.push(parked.into_check(*cause_id));
            }
        }

        for cause_id in removes {
            self.implicit_instances.parked.remove(&cause_id);
        }
    }

    /// Resolves every parked instance whose trait ref is ready.
    pub(super) async fn resolve_implicit_instances(&mut self) -> bool {
        self.resolve_parked(&Wanted::All).await
    }

    pub(in crate::tast_builder) async fn force_latest_head(
        &mut self,
        ty: &Interned<Ty>,
    ) -> Interned<Ty> {
        loop {
            let latest = self.latest_type(ty).await;
            if !latest.is_projection() {
                return latest;
            }

            let wanted = self.instances_waited_on(&latest).await;
            if !self.resolve_parked(&Wanted::Only(&wanted)).await {
                return latest;
            }
        }
    }

    /// The instances in `ty`, and those their trait refs wait on in turn.
    async fn instances_waited_on(&self, ty: &Interned<Ty>) -> FxHashSet<Inference> {
        let mut wanted = instance_inferences(ty).collect::<FxHashSet<_>>();

        loop {
            let mut grown = false;
            for parked in self.implicit_instances.parked.values() {
                if !Wanted::Only(&wanted).contains(parked) {
                    continue;
                }

                let trait_ref = self.latest(&parked.trait_ref).await;
                for ty in trait_ref.args().interned_iter() {
                    for inference in instance_inferences(ty) {
                        grown |= wanted.insert(inference);
                    }
                }
            }

            if !grown {
                return wanted;
            }
        }
    }

    async fn resolve_parked(&mut self, wanted: &Wanted<'_>) -> bool {
        let mut progressed = false;
        while self.resolve_first_parked(wanted).await {
            progressed = true;
        }
        progressed
    }

    async fn resolve_first_parked(&mut self, wanted: &Wanted<'_>) -> bool {
        for (&cause_id, parked) in &self.implicit_instances.parked {
            // not needed
            if !wanted.contains(parked) {
                continue;
            }

            let parked = self.latest(parked).await;
            if parked.is_resolved() {
                continue;
            }

            // if the parked instance's trait ref is already resolved, we should
            // avoid it.
            let resolution = self.infer_ctx.resolve_instance(parked.trait_ref).await;

            if resolution == Err(InstanceResolutionError::NotReady) {
                continue;
            }

            let parked = self.implicit_instances.parked.remove(&cause_id).unwrap();

            let mut queued = Vec::new();
            self.apply_instance_resolution(parked.instance, resolution, cause_id, &mut queued);
            self.push_constraints(queued).await;
            return true;
        }

        false
    }

    fn apply_instance_resolution(
        &mut self,
        instance: Interned<Ty>,
        resolution: InstanceResolutionResult,
        cause_id: CauseID,
        queued: &mut Vec<PendingConstraint>,
    ) {
        match resolution {
            Ok(resolved) => {
                let derived_cause_id = self.insert_instance_resolution_cause(cause_id);

                let (result, obligations, _) = resolved.into_parts();
                self.enqueue_instance_resolution_obligations(obligations, derived_cause_id, queued);

                queued.push(
                    PendingConstraint::builder()
                        .constraint(Constraint::TyRelate(TyRelate::new_invariant(instance, result)))
                        .cause_id(derived_cause_id)
                        .build(),
                );
            }

            Err(error) => {
                self.push_errored_constraint(ConstraintError::InstanceResolve(error), cause_id);
            }
        }
    }

    fn enqueue_instance_resolution_obligations(
        &mut self,
        obligations: Vec<InstanceResolutionObligation>,
        cause_id: CauseID,
        queued: &mut Vec<PendingConstraint>,
    ) {
        let span = self.instance_resolution_span(cause_id);

        // Give each returned predicate its own diagnostic root at the
        // implicit-use site.
        for obligation in obligations {
            let (instance_id, predicate) = obligation.into_parts();
            let obligation = PredicateObligation::new(predicate, instance_id, span);
            let constraint = match obligation.constraint() {
                PredicateConstraint::TyRelate(constraint) => Constraint::TyRelate(constraint),
                PredicateConstraint::Marker(marker) => Constraint::MarkerPredicate(marker),
                PredicateConstraint::Agreement(predicate) => {
                    Constraint::AgreementPredicate(predicate)
                }
                // linearity is not checked yet
                PredicateConstraint::Outlives(_) | 
                // TOOD(LinearEffect): check it
                PredicateConstraint::LinearEffect(_) => continue,
            };

            let predicate_cause_id = self.insert_root_cause(obligation.clone());

            queued.push(
                PendingConstraint::builder()
                    .constraint(constraint)
                    .cause_id(predicate_cause_id)
                    .build(),
            );
        }
    }
}

fn instance_inferences(ty: &Interned<Ty>) -> impl Iterator<Item = Inference> + '_ {
    Ty::interned_recursive_iter(ty)
        .filter_map(|ty| ty.as_inference())
        .filter(|inference| inference.kind() == TyKind::Instance)
        .copied()
}
