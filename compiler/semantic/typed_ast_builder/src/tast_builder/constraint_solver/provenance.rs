use bon::Builder;
use derive_more::From;
use qbice::{Decode, Encode, StableHash, storage::intern::Interned};
use rayc_arena::{Arena, ID};
use rayc_hash::FxHashSet;
use rayc_lexical::tree::RelativeSpan;
use rayc_qbice::TrackedEngine;
use rayc_resolution::{PredicateObligation, TraitRefCheck};
use rayc_solver::{Solver, ty_relate::DerivationRule};
use rayc_type::{
    constraint::ty_relate::TyRelate,
    fold::{TyFoldable, TyFolder, fold_pair},
    subst::{Subst, Substitutable},
    ty::{Ty, inference::Inference},
};

use crate::{
    diagnostic::{EffectUnificationSite, IncompatibleEffectRows, ResidualSubtype},
    tast_builder::{
        TAstBuilder,
        constraint_solver::{ConstraintSolver, solve::PendingConstraint},
    },
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Provenance {
    causes: Arena<Cause>,
    subst: Subst,
    bound: Vec<Inference>,
}

impl Provenance {
    pub fn new() -> Self {
        Self { causes: Arena::new(), subst: Subst::default(), bound: Vec::new() }
    }

    /// Takes the inferences bound since the last call.
    pub(super) fn take_bound(&mut self) -> Vec<Inference> { std::mem::take(&mut self.bound) }

    pub(super) fn is_bound(&self, inference: Inference) -> bool {
        self.subst.get(&inference).is_some()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
pub enum SubtypeSource {
    FunctionCall,
    ClosureCaptures,
    VariableAssignment,
    BinaryOperator,
    IfCondition,
    WhileCondition,
    IfBranch,
    ReturnType,
    StructFieldInitialization,

    /// The payload a variant is constructed with.
    VariantPayload,

    /// The callee of the call that a `handle` resumes has to be a
    /// continuation.
    HandleContinuation,

    /// The value a `handle` resumes a coroutine with.
    HandleResumeValue,

    /// Every clause of a `handle` has the type of the whole expression.
    HandleClause,

    /// The type an inherent member is used through has to be the self type
    /// of its implementation.
    ImplSelfType,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Builder)]
pub struct SubtypeConstraintOrigin {
    original_subtype: TyRelate,
    source: SubtypeSource,
    span: RelativeSpan,
}

// REVIEW: Let's rename into something else. Like Effect flow?
// In the legacy effect row, it is indeed unification but in the new effect row
// it becomes the question of "flow".
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Builder)]
pub struct EffectUnificationOrigin {
    lesser: Interned<Ty>,
    greater: Interned<Ty>,
    source: EffectUnificationSource,
    span: RelativeSpan,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
pub enum EffectUnificationSource {
    EffectSharing,
    EffectIntroduction {
        original_effect: Interned<Ty>,
    },

    /// The clauses of a `handle` handle `handled`, which therefore has to be
    /// visible in the effect of the coroutine.
    HandledEffect {
        handled: Interned<Ty>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, From)]
pub enum RootCauseOrigin {
    TraitRefCheck(TraitRefCheck),
    PredicateObligation(PredicateObligation),
    InstanceResolve { trait_ref: rayc_type::trait_ref::TraitRef, span: RelativeSpan },
    Subtype(SubtypeConstraintOrigin),
    EffectUnification(EffectUnificationOrigin),
}

/// Describes that the constraint was generated from the source code of the
/// program. Whenever a constraint is pushed into the solver, it will always
/// have a [`RootCause`].
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct RootCause {
    origin: RootCauseOrigin,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum StepRule {
    InstanceResolved { parent_cause_id: CauseID },
    Derivation(DerivationStep),
}

/// The original constraint was simplified into smaller sets but euivalent
/// constraints.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct DerivationStep {
    derivation_rule: DerivationRule,
    parent_cause_id: CauseID,
}

/// The constraints were generated from an existing constraint.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct DerivedCause {
    rule: StepRule,
}

/// Describes how the **constraint** is generated and why it exists.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Cause {
    Root(RootCause),
    Derived(DerivedCause),
}

pub type CauseID = ID<Cause>;

impl TyFoldable for RootCauseOrigin {
    async fn fold_with(&self, folder: &mut impl TyFolder, engine: &TrackedEngine) -> Option<Self> {
        match self {
            Self::TraitRefCheck(check) => {
                check.fold_with(folder, engine).await.map(Self::TraitRefCheck)
            }
            Self::PredicateObligation(predicate) => {
                predicate.fold_with(folder, engine).await.map(Self::PredicateObligation)
            }
            Self::InstanceResolve { trait_ref, span } => trait_ref
                .fold_with(folder, engine)
                .await
                .map(|trait_ref| Self::InstanceResolve { trait_ref, span: *span }),
            Self::Subtype(origin) => origin.fold_with(folder, engine).await.map(Self::Subtype),
            Self::EffectUnification(origin) => {
                origin.fold_with(folder, engine).await.map(Self::EffectUnification)
            }
        }
    }
}

impl TyFoldable for SubtypeConstraintOrigin {
    async fn fold_with(&self, folder: &mut impl TyFolder, engine: &TrackedEngine) -> Option<Self> {
        self.original_subtype.fold_with(folder, engine).await.map(|original_subtype| Self {
            original_subtype,
            source: self.source,
            span: self.span,
        })
    }
}

impl TyFoldable for EffectUnificationOrigin {
    async fn fold_with(&self, folder: &mut impl TyFolder, engine: &TrackedEngine) -> Option<Self> {
        let rows = fold_pair(&self.lesser, &self.greater, folder, engine).await;
        let source = self.source.fold_with(folder, engine).await;
        if rows.is_none() && source.is_none() {
            return None;
        }

        let (lesser, greater) = rows.unwrap_or_else(|| (self.lesser.clone(), self.greater.clone()));
        Some(Self {
            lesser,
            greater,
            source: source.unwrap_or_else(|| self.source.clone()),
            span: self.span,
        })
    }
}

impl TyFoldable for EffectUnificationSource {
    async fn fold_with(&self, folder: &mut impl TyFolder, engine: &TrackedEngine) -> Option<Self> {
        match self {
            Self::EffectSharing => None,
            Self::EffectIntroduction { original_effect } => original_effect
                .fold_with(folder, engine)
                .await
                .map(|original_effect| Self::EffectIntroduction { original_effect }),
            Self::HandledEffect { handled } => handled
                .fold_with(folder, engine)
                .await
                .map(|handled| Self::HandledEffect { handled }),
        }
    }
}

impl SubtypeConstraintOrigin {
    pub(super) fn into_residual_subtype(self) -> ResidualSubtype {
        ResidualSubtype::builder()
            .source(self.source)
            .span(self.span)
            .subype(self.original_subtype)
            .build()
    }
}

impl EffectUnificationOrigin {
    pub(super) fn into_incompatible_effect_rows(
        self,
        related_sites: Vec<EffectUnificationSite>,
    ) -> IncompatibleEffectRows {
        IncompatibleEffectRows::builder()
            .primary_span(self.span)
            .lesser(self.lesser)
            .greater(self.greater)
            .source(self.source)
            .related_sites(related_sites)
            .build()
    }

    /// The row this origin brings in at its own site, if any.
    const fn introduced_row(&self) -> Option<&Interned<Ty>> {
        match &self.source {
            EffectUnificationSource::EffectIntroduction { original_effect } => {
                Some(original_effect)
            }
            EffectUnificationSource::HandledEffect { handled } => Some(handled),
            EffectUnificationSource::EffectSharing => None,
        }
    }
}

impl EffectUnificationSource {
    pub(super) const fn relates_part_of_effect(&self) -> bool {
        match self {
            Self::EffectSharing | Self::EffectIntroduction { .. } => true,
            Self::HandledEffect { .. } => false,
        }
    }
}

impl Provenance {
    pub fn insert_instance_resolution_cause(&mut self, parent_cause_id: CauseID) -> CauseID {
        self.insert_derived_cause(StepRule::InstanceResolved { parent_cause_id })
    }

    pub fn insert_root_cause(&mut self, root_cause: impl Into<RootCauseOrigin>) -> CauseID {
        self.causes.insert(Cause::Root(RootCause { origin: root_cause.into() }))
    }

    pub fn insert_derivation_cause(
        &mut self,
        derivation_rule: DerivationRule,
        parent_cause_id: CauseID,
    ) -> CauseID {
        self.causes.insert(Cause::Derived(DerivedCause {
            rule: StepRule::Derivation(DerivationStep { derivation_rule, parent_cause_id }),
        }))
    }

    /// `pending_constraint` under the substitution, if it changes; a rewrite
    /// keeps the cause, as it doesn't change why the constraint exists.
    pub async fn apply_subst(
        &self,
        pending_constraint: &PendingConstraint,
        engine: &TrackedEngine,
    ) -> Option<PendingConstraint> {
        let constraint = pending_constraint.constraint().apply_subst(&self.subst, engine).await?;
        let cause_id = pending_constraint.cause_id();

        Some(PendingConstraint::builder().constraint(constraint).cause_id(cause_id).build())
    }

    fn insert_derived_cause(&mut self, rule: StepRule) -> CauseID {
        self.causes.insert(Cause::Derived(DerivedCause { rule }))
    }

    pub async fn compose_subst(&mut self, subst: &Subst, engine: &TrackedEngine) {
        self.bound.extend(subst.inference_mappings().map(|(inference, _)| inference));
        self.subst.compose(subst, engine).await;
    }

    pub(super) fn primary_root_cause_id(&self, mut cause_id: CauseID) -> CauseID {
        loop {
            match &self.causes[cause_id] {
                Cause::Root(_root) => return cause_id,
                Cause::Derived(derived_cause) => match &derived_cause.rule {
                    StepRule::InstanceResolved { parent_cause_id } => cause_id = *parent_cause_id,
                    StepRule::Derivation(step) => cause_id = step.parent_cause_id,
                },
            }
        }
    }

    /// The origin of the root cause `cause_id` comes from.
    fn primary_root_origin(&self, cause_id: CauseID) -> &RootCauseOrigin {
        let Cause::Root(root) = &self.causes[self.primary_root_cause_id(cause_id)] else {
            unreachable!("the primary root cause ID must identify a root cause")
        };

        &root.origin
    }

    /// Where the root cause of `cause_id` is written.
    pub(super) fn root_span(&self, cause_id: CauseID) -> RelativeSpan {
        match self.primary_root_origin(cause_id) {
            RootCauseOrigin::TraitRefCheck(check) => check.span(),
            RootCauseOrigin::PredicateObligation(predicate) => predicate.span(),
            RootCauseOrigin::InstanceResolve { span, .. } => *span,
            RootCauseOrigin::Subtype(origin) => origin.span,
            RootCauseOrigin::EffectUnification(origin) => origin.span,
        }
    }

    pub(super) fn instance_resolution_span(&self, cause_id: CauseID) -> RelativeSpan {
        let RootCauseOrigin::InstanceResolve { span, .. } = self.primary_root_origin(cause_id)
        else {
            unreachable!("an instance-resolution constraint must originate from instance search")
        };
        *span
    }

    /// Where the effects `carried_by` brought to the failure of
    /// `primary_root_id` were introduced.
    pub(super) async fn effect_sites(
        &self,
        primary_root_id: CauseID,
        carried_by: impl IntoIterator<Item = CauseID>,
        solver: &Solver,
    ) -> Vec<EffectUnificationSite> {
        let primary_span = self.root_span(primary_root_id);
        let mut sites = Vec::new();

        for cause_id in carried_by {
            let RootCauseOrigin::EffectUnification(origin) = self.primary_root_origin(cause_id)
            else {
                continue;
            };
            if origin.span == primary_span {
                continue;
            }

            let origin = self.latest(origin, solver).await;
            let Some(effect_row) = origin.introduced_row().cloned() else {
                continue;
            };
            sites.push((origin.span, origin.source, effect_row));
        }

        sites.sort();
        sites.dedup();
        sites
            .into_iter()
            .map(|(span, source, effect_row)| {
                EffectUnificationSite::builder()
                    .effect_row(effect_row)
                    .source(source)
                    .span(span)
                    .build()
            })
            .collect()
    }

    /// `value` under the substitution so far, normalized.
    pub(super) async fn latest<T>(&self, value: &T, solver: &Solver) -> T
    where
        T: Substitutable + Clone + PartialEq + Send + Sync,
    {
        let value = value.apply_subst_or_clone(&self.subst, solver.engine()).await;
        solver.normalize(&value).await
    }

    /// The root cause of `primary_root_id`, with its types up to date.
    pub(super) async fn latest_root_origin(
        &self,
        primary_root_id: CauseID,
        solver: &Solver,
    ) -> RootCauseOrigin {
        self.latest(self.primary_root_origin(primary_root_id), solver).await
    }

    /// Returns whether any inference was defaulted.
    pub(super) async fn default_unbound_inferences(
        &mut self,
        inferences: impl IntoIterator<Item = Inference>,
        default: &Interned<Ty>,
        solver: &Solver,
    ) -> bool {
        let engine = solver.engine();

        let mut defaults = Subst::default();
        for inference in inferences {
            // can we do this without interning?
            let latest = self.latest(&engine.intern(Ty::Inference(inference)), solver).await;

            if let Ty::Inference(infer) = &*latest {
                defaults.insert(*infer, default.clone());
            }
        }

        let defaulted = !defaults.is_empty();
        self.compose_subst(&defaults, engine).await;
        defaulted
    }

    pub(super) async fn default_unbound_effect_rows(
        &mut self,
        effect_rows: impl IntoIterator<Item = Inference>,
        excluded: &FxHashSet<Inference>,
        engine: &TrackedEngine,
    ) -> bool {
        let empty = Ty::new_effect_row([], None, engine);

        let mut defaults = Subst::default();
        for effect_row in effect_rows {
            if self.subst.get(&effect_row).is_some() {
                continue;
            }

            if !excluded.contains(&effect_row) {
                defaults.insert(effect_row, empty.clone());
            }
        }

        let defaulted = defaults.inference_mappings().next().is_some();
        self.compose_subst(&defaults, engine).await;
        defaulted
    }

    /// Collects the inferences that `constraints` still mention after the
    /// current substitution.
    pub(super) async fn inferences_in<'a>(
        &self,
        constraints: impl IntoIterator<Item = &'a PendingConstraint>,
        engine: &TrackedEngine,
    ) -> FxHashSet<Inference> {
        let mut inferences = FxHashSet::default();
        for pending in constraints {
            let latest = pending.constraint().apply_subst(&self.subst, engine).await;
            let constraint = latest.as_ref().unwrap_or_else(|| pending.constraint());

            inferences
                .extend(constraint.interned_recursive_iter().filter_map(|ty| ty.as_inference()));
        }
        inferences
    }

    pub(super) fn into_subst(self) -> Subst { self.subst }

    #[must_use]
    pub(super) fn get_predicate_obligation_from_cause_id(
        &self,
        cause_id: CauseID,
    ) -> &PredicateObligation {
        let RootCauseOrigin::PredicateObligation(predicate) = self.primary_root_origin(cause_id)
        else {
            panic!("the primary cause of a predicate obligation must be a predicate obligation")
        };

        predicate
    }
}

impl ConstraintSolver {
    pub async fn latest_type(&self, ty: &Interned<Ty>) -> Interned<Ty> {
        self.provenance.latest(ty, &self.solver).await
    }
}

impl TAstBuilder {
    pub async fn latest_type(&self, ty: &Interned<Ty>) -> Interned<Ty> {
        self.constraint_solver.latest_type(ty).await
    }
}
