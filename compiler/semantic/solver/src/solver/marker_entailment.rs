use qbice::storage::intern::Interned;
use rayc_ir::get_ir;
use rayc_semantic_element::{
    all_marker_implementations::get_all_marker_implementations,
    marker_implementation::get_marker_implementation,
    parameter::get_parameter_map,
    saved_local::{ClosureCoroutineBodyID, CoroutineBody, get_saved_locals},
    struct_body::get_struct_body,
    variant_payload_ty::get_variant_payload_ty,
};
use rayc_symbol::{
    GlobalSymbolID,
    core_item::{CoreItem, get_core_item},
    member::get_members,
    syntax::is_linear_type,
};
use rayc_type::{
    constraint::outlives::OutlivesConstraints,
    poly_var::build_subst_from_args,
    subst::Substitutable,
    ty::{Mutability, Ty, application::View as ApplicationView},
    where_clause::{MarkerPredicate, PredicateKind, get_declared_where_clause},
};

use crate::{
    Solver,
    explain::{BuiltInMarkerRule, CoroutineSavedLocal, Leaf, Step, StructuralComponent},
    solver::goal_stack::{ActiveGoal, DEFAULT_MAX_DEPTH, Entered, GoalStack},
};

mod explain;

pub use explain::MarkerFailure;
use explain::RuleAnswer;

/// The answer to a marker goal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MarkerEntailment {
    Holds(OutlivesConstraints),

    /// The goal depends on what a coroutine holds, which is not visible to
    /// this solver. It is proved later, by a solver that can see it.
    Deferred,

    /// The goal does not follow, or could not be decided.
    Fails(MarkerFailure),
}

impl MarkerEntailment {
    /// Returns whether the goal follows.
    #[must_use]
    pub const fn holds(&self) -> bool { matches!(self, Self::Holds(_)) }

    #[must_use]
    pub fn into_outlives(self) -> Option<OutlivesConstraints> {
        match self {
            Self::Holds(outlives) => Some(outlives),
            Self::Deferred | Self::Fails(_) => None,
        }
    }

    /// Adds the lifetime relations that normalizing the goal required.
    fn requiring(self, normalization: OutlivesConstraints) -> Self {
        match self {
            Self::Holds(outlives) => Self::Holds(outlives.union(normalization)),
            Self::Deferred | Self::Fails(_) => self,
        }
    }

    const fn strength(&self) -> Strength {
        match self {
            Self::Holds(_) => Strength::Holds,
            Self::Deferred => Strength::Deferred,
            Self::Fails(failure) => failure.strength(),
        }
    }
}

/// How strong a marker answer is, ordered weakest to strongest so a goal
/// takes the weakest answer among its premises.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Strength {
    Fails,

    /// The goal could not be decided within the solver's depth limit.
    Overflow,
    Deferred,
    Holds,
}

impl Strength {
    fn into_unexplained(self) -> MarkerEntailment {
        match self {
            Self::Fails => MarkerEntailment::Fails(MarkerFailure::unexplained()),
            Self::Overflow => MarkerEntailment::Fails(MarkerFailure::overflow()),
            Self::Deferred => MarkerEntailment::Deferred,
            Self::Holds => MarkerEntailment::Holds(OutlivesConstraints::new()),
        }
    }
}

#[derive(Debug)]
enum EnteredMarkerGoal {
    Answered(MarkerEntailment),
    Active(ActiveGoal<MarkerPredicate>),
}

/// The rule that decides a marker goal, with its premises not yet
/// evaluated.
#[derive(Debug)]
enum MarkerRule {
    /// The goal holds without premises, under these lifetime relations: a
    /// given provides it, or it is `Copy` of a shared reference.
    Holds(OutlivesConstraints),

    /// The compiler rejects the goal, whatever the givens say.
    BuiltIn(BuiltInMarkerRule),

    /// An explicit marker implementation applies, and the goal holds when
    /// its premises do.
    Explicit { implementation_id: GlobalSymbolID, premises: Vec<PredicateKind> },

    /// A negative marker implementation excludes the type.
    Negative(GlobalSymbolID),

    /// No explicit implementation applies, and the goal holds when every
    /// value the type stores satisfies the marker.
    Structural(Vec<(StructuralComponent, MarkerPredicate)>),

    /// No rule applies to the type.
    Opaque,

    /// [`MarkerEntailmentState`]'s is told to defer evaluating the saved locals
    /// of the coroutine, which could cause cyclic queries.
    CoroutineDeferred,
}

/// Determines whether when encoutering a coroutine, should the solver query
/// for its saved locals or defer the query to be solved later when ready.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum CoroutineSavedLocalsVisibility {
    /// The solver is allowed to query for the saved locals of the coroutine.
    #[default]
    Visible,

    /// The solver shouldn't query for the saved locals of the coroutine.
    Deferred,
}

/// State shared by marker goals solved with the same givens.
#[derive(Debug)]
pub(crate) struct MarkerEntailmentState {
    goals: GoalStack<MarkerPredicate, MarkerEntailment, Strength>,
    visibility: CoroutineSavedLocalsVisibility,

    /// Whether answers carry why they don't hold.
    explaining: bool,
}

impl MarkerEntailmentState {
    #[must_use]
    pub fn new(visibility: CoroutineSavedLocalsVisibility) -> Self {
        Self { goals: GoalStack::new(DEFAULT_MAX_DEPTH), visibility, explaining: false }
    }

    fn enter_goal(
        &mut self,
        goal: MarkerPredicate,
        introduced_by: Option<Step>,
    ) -> EnteredMarkerGoal {
        match self.goals.enter(goal, introduced_by) {
            Entered::Memoized(answer) => EnteredMarkerGoal::Answered(answer),

            // a repeated goal reads the provisional answer of the goal it
            // repeats: `Holds` for a coinductive proof, only lowered after;
            // the repeated goal collects the lifetime relations itself
            Entered::Repeated(start) => {
                let provisional = self.goals.provisional(start, Strength::Holds);
                EnteredMarkerGoal::Answered(provisional.into_unexplained())
            }

            Entered::TooDeep => EnteredMarkerGoal::Answered(Strength::Overflow.into_unexplained()),
            Entered::Active(active) => EnteredMarkerGoal::Active(active),
        }
    }

    /// Explains the answers from now on, solving the memoized ones that don't
    /// hold again.
    fn start_explaining(&mut self) {
        assert!(self.goals.is_empty(), "a marker goal is explained between root goals");
        self.goals.forget(MarkerEntailment::holds);
        self.explaining = true;
    }

    /// Stops explaining, forgetting the explained answers.
    fn stop_explaining(&mut self) {
        self.goals.forget(MarkerEntailment::holds);
        self.explaining = false;
    }
}

impl Solver {
    pub async fn entails_marker_predicate(
        &mut self,
        predicate: MarkerPredicate,
    ) -> MarkerEntailment {
        let (goal, normalization) = self.normalize_marker_goal(predicate).await;
        self.evaluate_marker_goal(goal, None).await.requiring(normalization)
    }

    async fn normalize_marker_goal(
        &self,
        goal: MarkerPredicate,
    ) -> (MarkerPredicate, OutlivesConstraints) {
        let (implementor, outlives) = self.normalize_with_outlives(goal.implementor()).await;
        (MarkerPredicate::new(goal.marker_id(), implementor), outlives)
    }

    /// Evaluates a normalized goal, entered through `introduced_by`.
    async fn evaluate_marker_goal(
        &mut self,
        goal: MarkerPredicate,
        introduced_by: Option<Step>,
    ) -> MarkerEntailment {
        let active = match self.marker_entailment.enter_goal(goal.clone(), introduced_by) {
            EnteredMarkerGoal::Answered(answer) => return answer,
            EnteredMarkerGoal::Active(active) => active,
        };

        // Keep the cyclic root on the stack while revising its provisional
        // result. It is complete only when one evaluation reproduces that
        // value.
        loop {
            let answer = Box::pin(self.prove_active_marker_goal(&goal)).await;
            if self.marker_entailment.goals.revise(&active, &answer.strength()) {
                continue;
            }

            self.marker_entailment.goals.complete(active, answer.clone());
            return answer;
        }
    }

    /// Normalizes and evaluates a premise, entered through `step`.
    async fn evaluate_marker_premise(
        &mut self,
        step: Step,
        premise: MarkerPredicate,
        answer: &mut RuleAnswer,
    ) {
        let (premise, normalization) = self.normalize_marker_goal(premise).await;
        let premise = self.evaluate_marker_goal(premise, Some(step)).await;
        answer.require(step, premise.requiring(normalization));
    }

    /// Returns the rule that decides `goal`.
    async fn marker_rule(&mut self, goal: &MarkerPredicate) -> MarkerRule {
        if let Some(rule) = self.built_in_copy_rule(goal).await {
            return rule;
        }

        let matching_givens = self
            .givens()
            .filter_map(PredicateKind::as_marker)
            .filter(|predicate| predicate.marker_id() == goal.marker_id())
            .map(|predicate| predicate.implementor().clone())
            // we have to collect here because the `relate_without_unify` call below mutably borrows
            // `self`, which prevents us from using the iterator directly
            .collect::<Vec<_>>();

        // prefers a given that relates no lifetimes
        let mut matched = None;
        for given in matching_givens {
            let Some(outlives) = self.relate_without_unify(&given, goal.implementor()).await else {
                continue;
            };

            if outlives.is_empty() {
                return MarkerRule::Holds(outlives);
            }

            matched.get_or_insert(outlives);
        }

        if let Some(outlives) = matched {
            return MarkerRule::Holds(outlives);
        }

        if let Some(rule) = self.explicit_marker_rule(goal).await {
            return rule;
        }

        // Without an explicit rule, synthesize the auto-trait rule from the
        // values stored by the type. Empty structural types prove immediately.
        self.structural_fields(goal).await
    }

    /// Returns the rule of a `Copy` goal whose answer the compiler fixes, or
    /// `None` to leave it to givens, explicit rules and structural inference.
    async fn built_in_copy_rule(&self, goal: &MarkerPredicate) -> Option<MarkerRule> {
        if goal.marker_id() != self.engine().get_core_item(CoreItem::Copy).await {
            return None;
        }

        // A linear value must be consumed exactly once, so copying it is never
        // allowed. Types containing it are rejected structurally.
        if let Some(adt_id) = goal.implementor().as_adt_id()
            && self.engine().is_linear_type(adt_id).await
        {
            return Some(MarkerRule::BuiltIn(BuiltInMarkerRule::LinearTypeNotCopy));
        }

        // A coroutine type is never `Copy`, even when a given says so: a copy
        // of a suspended coroutine could be resumed twice, and would still
        // point into the original where a saved local borrows another.
        if goal.implementor().as_coroutine_view().is_some() {
            return Some(MarkerRule::BuiltIn(BuiltInMarkerRule::CoroutineNotCopy));
        }

        // `Copy` for references is built in: a shared reference is always
        // `Copy`, and a unique one never is.
        goal.implementor().as_reference_view().map(|reference| match reference.mutability() {
            Mutability::Immutable => MarkerRule::Holds(OutlivesConstraints::new()),
            Mutability::Mutable => MarkerRule::BuiltIn(BuiltInMarkerRule::UniqueReferenceNotCopy),
        })
    }

    async fn prove_active_marker_goal(&mut self, goal: &MarkerPredicate) -> MarkerEntailment {
        let mut answer = self.rule_answer();

        // The goal takes the weakest answer among the premises of its rule.
        // Every premise is evaluated, even after one fails.
        match self.marker_rule(goal).await {
            MarkerRule::Holds(outlives) => answer.require_outlives(outlives),
            MarkerRule::CoroutineDeferred => answer.defer(),
            MarkerRule::BuiltIn(rule) => answer.fail(Leaf::BuiltIn(rule)),
            MarkerRule::Negative(implementation_id) => {
                answer.fail(Leaf::NegativeImplementation(implementation_id));
            }
            MarkerRule::Opaque => answer.fail(Leaf::Opaque),
            MarkerRule::Explicit { implementation_id, premises } => {
                let step = Step::MarkerImplementationPremise { implementation_id };

                for premise in premises {
                    self.evaluate_explicit_premise(step, premise, &mut answer).await;
                }
            }
            MarkerRule::Structural(premises) => {
                for (component, premise) in premises {
                    let step = Step::Structural(component);
                    self.evaluate_marker_premise(step, premise, &mut answer).await;
                }
            }
        }

        answer.into_entailment(goal)
    }

    async fn evaluate_explicit_premise(
        &mut self,
        step: Step,
        premise: PredicateKind,
        answer: &mut RuleAnswer,
    ) {
        match premise {
            PredicateKind::Marker(predicate) => {
                self.evaluate_marker_premise(step, predicate, answer).await;
            }

            PredicateKind::AssociatedTypeEquality(_)
            | PredicateKind::Outlives(_)
            | PredicateKind::Agreement(_)
            | PredicateKind::LinearEffect(_) => {}
        }
    }

    async fn explicit_marker_rule(&mut self, goal: &MarkerPredicate) -> Option<MarkerRule> {
        let engine = self.engine().clone();
        let target_id = self.site().target_id;
        let implementations =
            engine.get_all_marker_implementations(goal.marker_id(), target_id).await;

        for symbol_id in implementations.iter().copied() {
            let implementation = engine.get_marker_implementation(symbol_id).await;

            let Some(subst) = self
                .simple_head_match(implementation.implementor().clone(), goal.implementor().clone())
                .await
            else {
                continue;
            };

            if implementation.is_negative() {
                return Some(MarkerRule::Negative(symbol_id));
            }

            // we use "declared" where-clause to faithfully only uses marker
            // predicates that user really written.
            let clause = engine.get_declared_where_clause(symbol_id).await;
            let mut premises = Vec::new();
            for predicate in clause.predicates() {
                premises.push(predicate.kind().apply_subst_or_clone(&subst, self.engine()).await);
            }

            return Some(MarkerRule::Explicit { implementation_id: symbol_id, premises });
        }

        None
    }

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

    fn should_defer_coroutine_body_of(&self, def_id: GlobalSymbolID) -> bool {
        self.marker_entailment.visibility == CoroutineSavedLocalsVisibility::Deferred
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

        if self.should_defer_coroutine_body_of(closure_body_id.def_id()) {
            return MarkerRule::CoroutineDeferred;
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
    async fn structural_fields(&self, goal: &MarkerPredicate) -> MarkerRule {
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

                    // An enum holds the payload of whichever variant it is, so each
                    // payload type is a field.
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
