//! The one renderer of goals that could not be proved.

use qbice::{Decode, Encode, StableHash};
use rayc_diagnostic::{ByteIndex, Explain, Explanation, Highlight, Note};
use rayc_lexical::tree::RelativeSpan;
use rayc_qbice::TrackedEngine;
use rayc_semantic_element::{
    drop_plan::DropPlanError,
    parameter::get_parameter_map,
    saved_local::SavedLocalKind,
    struct_body::{FieldID, get_struct_body},
};
use rayc_symbol::{
    GlobalSymbolID,
    core_item::{CoreItem, get_core_item},
    name::{get_name, get_qualified_name},
    source_map::to_absolute_span,
    span::get_span,
};
use rayc_type::{
    poly_var::{GlobalPolyVarID, get_poly_var_map},
    ty::{
        Ty,
        application::CoroutineView,
        effect_row::{EffectRow, Generator, Guard, LabelOrType},
    },
    where_clause::{LinearEffectPredicate, PredicateKind},
};

use super::{
    BuiltInMarkerRule, CandidateFailure, CoroutineSavedLocal, DropComponent, Goal, Leaf,
    ProofFailure, Reason, Step, StructuralComponent,
};
use crate::solver::{InstanceResolutionCycle, InstanceResolutionFrame, InstanceResolutionLimit};

/// The most step notes shown for one chain. A longer chain shows its first
/// [`HEAD_STEPS`] and last [`TAIL_STEPS`] steps.
const MAX_STEPS: usize = 6;
const HEAD_STEPS: usize = 2;
const TAIL_STEPS: usize = 3;

/// The most failed candidates explained one by one.
const MAX_CANDIDATES: usize = 4;

/// The most goals shown of a search that stopped at a limit.
const MAX_LIMIT_GOALS: usize = 5;

/// A goal that could not be proved, reported where it was required.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode)]
pub struct ExplainedGoal {
    span: RelativeSpan,
    required_by: RequiredBy,
    failure: ProofFailure,
}

impl ExplainedGoal {
    #[must_use]
    pub const fn new(span: RelativeSpan, required_by: RequiredBy, failure: ProofFailure) -> Self {
        Self { span, required_by, failure }
    }
}

/// A where-clause predicate that does not hold and that the solver cannot
/// explain, such as an associated type equality.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode)]
pub struct UnexplainedPredicate {
    span: RelativeSpan,
    symbol_id: GlobalSymbolID,
    predicate: PredicateKind,
}

impl UnexplainedPredicate {
    #[must_use]
    pub const fn new(
        span: RelativeSpan,
        symbol_id: GlobalSymbolID,
        predicate: PredicateKind,
    ) -> Self {
        Self { span, symbol_id, predicate }
    }
}

/// Why an effect row has to be linear.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode)]
pub enum LinearityRequiredBy {
    /// The where clause of a resolved symbol.
    WhereClause { symbol_id: GlobalSymbolID },

    /// A `run ... with` handler of an operation of a linear effect.
    OperationHandler { operation: GlobalSymbolID },
}

impl LinearityRequiredBy {
    async fn message(self, engine: &TrackedEngine) -> String {
        match self {
            Self::WhereClause { symbol_id } => {
                let name = engine.get_qualified_name(symbol_id).await;
                format!("where-clause obligation for `{name}` is not satisfied")
            }
            Self::OperationHandler { operation } => {
                let name = engine.get_qualified_name(operation).await;
                format!("handler for linear effect operation `{name}` performs a non-linear effect")
            }
        }
    }
}

/// A row that has to be linear but is not, with the parts that are not linear.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode)]
pub struct UnsatisfiedLinearEffect {
    span: RelativeSpan,
    required_by: LinearityRequiredBy,
    predicate: LinearEffectPredicate,
    non_linear: Vec<Generator>,
}

impl UnsatisfiedLinearEffect {
    #[must_use]
    pub const fn new(
        span: RelativeSpan,
        required_by: LinearityRequiredBy,
        predicate: LinearEffectPredicate,
        non_linear: Vec<Generator>,
    ) -> Self {
        Self { span, required_by, predicate, non_linear }
    }
}

/// A where-clause predicate that does not hold, explained by its proof
/// failure when the solver has one.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode)]
pub enum UnsatisfiedPredicate {
    Explained(Box<ExplainedGoal>),
    Unexplained(UnexplainedPredicate),
    LinearEffect(UnsatisfiedLinearEffect),
}

impl UnsatisfiedPredicate {
    #[must_use]
    pub fn new_explained(
        span: RelativeSpan,
        required_by: RequiredBy,
        failure: ProofFailure,
    ) -> Self {
        Self::Explained(Box::new(ExplainedGoal::new(span, required_by, failure)))
    }
}

/// Why the site required the goal. It decides the label at the primary span.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode)]
pub enum RequiredBy {
    /// An implicit given of a call or a path.
    ImplicitInstance,

    /// The where clause of a resolved symbol, or of an instance selected for
    /// an implicit given.
    WhereClause { symbol_id: GlobalSymbolID },

    /// A value dropped when its scope ends, or, with a suspension span, because
    /// its function may be dropped while suspended there.
    ScopeDrop { suspension: Option<RelativeSpan> },

    /// The arguments a `coro` stores, which are dropped if the coroutine is
    /// never resumed or is dropped while suspended.
    CoroutineArguments { suspension: Option<RelativeSpan> },
}

impl RequiredBy {
    /// Returns the failure the headline is about.
    fn headline_failure(self, failure: &ProofFailure) -> &ProofFailure {
        match self {
            Self::CoroutineArguments { .. } => failure.innermost_part(),
            Self::ImplicitInstance | Self::WhereClause { .. } | Self::ScopeDrop { .. } => failure,
        }
    }

    /// Returns the label of the primary span.
    async fn label(self, engine: &TrackedEngine) -> Option<String> {
        let label = match self {
            Self::ImplicitInstance => return None,
            Self::WhereClause { symbol_id } => {
                return Some(format!(
                    "required by the where clause of `{}`",
                    engine.get_qualified_name(symbol_id).await
                ));
            }
            Self::ScopeDrop { suspension: Some(_) }
            | Self::CoroutineArguments { suspension: Some(_) } => {
                "this value is held across a suspension point"
            }
            Self::ScopeDrop { suspension: None } => {
                "this value is dropped when it goes out of scope"
            }
            Self::CoroutineArguments { suspension: None } => {
                "the arguments of this coroutine are dropped if it is never resumed"
            }
        };
        Some(label.to_owned())
    }

    /// Returns the suspension point the value is held across, if it is
    /// dropped only because the function is abandoned there.
    const fn suspension(self) -> Option<RelativeSpan> {
        match self {
            Self::ScopeDrop { suspension } | Self::CoroutineArguments { suspension } => suspension,
            Self::ImplicitInstance | Self::WhereClause { .. } => None,
        }
    }
}

/// The kind of failure the headline of an instance goal states. A marker
/// goal always has the same headline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Headline {
    NoInstance,
    AmbiguousLexical,
    AmbiguousGlobal,
    Cycle,
    Limit,
    NotReady,
}

impl Headline {
    const fn message(self) -> &'static str {
        match self {
            Self::NoInstance => "no implicit instance found",
            Self::AmbiguousLexical => "ambiguous lexical instances",
            Self::AmbiguousGlobal => "ambiguous global instances",
            Self::Cycle => "cyclic instance resolution",
            Self::Limit => "instance resolution limit exceeded",
            Self::NotReady => "cannot infer instance requirement",
        }
    }
}

impl Reason {
    /// Returns the headline of a goal that failed for this reason.
    const fn headline(&self) -> Headline {
        match self {
            Self::Requires { .. } | Self::CandidatesFailed(_) => Headline::NoInstance,
            Self::Leaf(leaf) => leaf.headline(),
        }
    }

    /// Describes how a goal that failed for this reason failed, after the
    /// goal itself, as in "`Show[Secret]` has no instance".
    const fn summary(&self) -> &'static str {
        match self {
            Self::Requires { .. } | Self::CandidatesFailed(_) => "has no instance that applies",
            Self::Leaf(leaf) => leaf.summary(),
        }
    }
}

impl Leaf {
    /// Returns the headline of a goal that failed for this leaf.
    const fn headline(&self) -> Headline {
        match self {
            // An instance goal whose chain ends at a marker has no instance
            // that applies either.
            Self::NoMatchingInstance
            | Self::UndeterminedParameter(_)
            | Self::LinearType
            | Self::DropPlan(_)
            | Self::NegativeImplementation(_)
            | Self::BuiltIn(_)
            | Self::Opaque
            | Self::Overflow { .. }
            | Self::Unexplained => Headline::NoInstance,
            Self::AmbiguousLexical(_) => Headline::AmbiguousLexical,
            Self::AmbiguousGlobal(_) => Headline::AmbiguousGlobal,
            Self::Cycle(_) => Headline::Cycle,
            Self::Limit { .. } => Headline::Limit,
            Self::NotReady => Headline::NotReady,
        }
    }

    /// See [`Reason::summary`].
    const fn summary(&self) -> &'static str {
        match self {
            Self::NoMatchingInstance => "has no instance",
            Self::AmbiguousLexical(_) | Self::AmbiguousGlobal(_) => "has several instances",
            Self::UndeterminedParameter(_) => "has an instance that cannot be completed",
            Self::LinearType => "is linear",
            Self::DropPlan(_) => "has no generated `Drop` instance",
            Self::Cycle(_) => "requires itself",
            Self::Limit { .. } => "is too deep to resolve",
            Self::NotReady => "is not inferred yet",
            Self::NegativeImplementation(_) => "is excluded by a negative implementation",
            Self::BuiltIn(_) => "is never satisfied",
            Self::Opaque => "is not known to hold",
            Self::Overflow { .. } => "is too deep to decide",
            Self::Unexplained => "does not hold",
        }
    }
}

impl Goal {
    /// Displays the goal, as in `main.Show[Secret]` or `Secret: main.Send`.
    async fn display(&self, engine: &TrackedEngine) -> String {
        match self {
            Self::Instance(trait_ref) => trait_ref.display(engine).await.to_string(),
            Self::Marker(predicate) => format!(
                "{}: {}",
                predicate.implementor().display(engine).await,
                engine.get_qualified_name(predicate.marker_id()).await
            ),
        }
    }

    /// Returns the type the goal is about, which the headline names.
    fn subject_ty(&self) -> Option<&Ty> {
        match self {
            Self::Instance(trait_ref) => {
                let mut args = trait_ref.args().iter();
                match (args.next(), args.next()) {
                    (Some(ty), None) => Some(ty),
                    (None | Some(_), _) => None,
                }
            }
            Self::Marker(predicate) => Some(&**predicate.implementor()),
        }
    }

    /// Describes the value the goal is about, or the whole goal when it is
    /// about several.
    async fn subject(&self, engine: &TrackedEngine) -> String {
        match self.subject_ty() {
            Some(ty) => ty.display(engine).await.to_string(),
            None => self.display(engine).await,
        }
    }

    /// Returns whether the goal mentions a type variable, so that the site
    /// can require the goal of its own caller.
    fn contains_poly_var(&self) -> bool {
        match self {
            Self::Instance(trait_ref) => trait_ref.contains_poly_var(),
            Self::Marker(predicate) => predicate.implementor().contains_poly_var(),
        }
    }

    /// States that the goal failed, given the kind of failure of an instance
    /// goal.
    async fn headline(&self, engine: &TrackedEngine, kind: Headline) -> String {
        match self {
            Self::Instance(trait_ref) => {
                format!("{}: `{}`", kind.message(), trait_ref.display(engine).await)
            }
            Self::Marker(predicate) => format!(
                "`{}` does not satisfy marker `{}`",
                predicate.implementor().display(engine).await,
                engine.get_qualified_name(predicate.marker_id()).await
            ),
        }
    }
}

impl ProofFailure {
    /// Returns the failure at the end of the chain of sub-goals.
    fn deepest(&self) -> &Self {
        match self.reason() {
            Reason::Requires { failure, .. } => failure.deepest(),
            Reason::CandidatesFailed(_) | Reason::Leaf(_) => self,
        }
    }
}

/// The notes, related highlights and help that explain a failure.
#[derive(Debug, Default)]
struct FailureExplanation {
    notes: Vec<Note<ByteIndex>>,
    related: Vec<Highlight<ByteIndex>>,
    help: Option<String>,
}

impl FailureExplanation {
    fn note(&mut self, message: String, highlight: Option<Highlight<ByteIndex>>) {
        self.notes
            .push(Note::builder().message(message).maybe_primary_highlight(highlight).build());
    }

    /// Explains the chain of steps from `failure` to its leaf, one note per
    /// step, followed by the leaf.
    async fn explain(&mut self, engine: &TrackedEngine, failure: &ProofFailure) {
        // Walk the chain down to the failure that ends it.
        let mut steps = Vec::new();
        let mut current = failure;
        let end = loop {
            match current.reason() {
                Reason::Requires { step, failure: child } => {
                    steps.push((current.goal(), *step, child.goal()));
                    current = child;
                }
                Reason::CandidatesFailed(_) | Reason::Leaf(_) => break current,
            }
        };

        // A long chain keeps its first steps, where it starts from the
        // site, and its last ones, which lead to the leaf.
        if steps.len() > MAX_STEPS {
            let omitted = steps.len() - HEAD_STEPS - TAIL_STEPS;
            for (parent, step, child) in &steps[..HEAD_STEPS] {
                self.step(engine, parent, *step, child).await;
            }
            self.note(format!("… {omitted} more requirements"), None);
            for (parent, step, child) in &steps[steps.len() - TAIL_STEPS..] {
                self.step(engine, parent, *step, child).await;
            }
        } else {
            for (parent, step, child) in &steps {
                self.step(engine, parent, *step, child).await;
            }
        }

        // The end of the chain is what the programmer acts on.
        let at_root = steps.is_empty();
        match end.reason() {
            Reason::CandidatesFailed(candidates) => self.candidates(engine, end, candidates).await,
            Reason::Leaf(leaf) => self.leaf(engine, end.goal(), leaf, at_root).await,
            Reason::Requires { .. } => unreachable!("the chain ends at a failure of its own"),
        }
    }

    /// Explains why `parent` requires `child`.
    async fn step(&mut self, engine: &TrackedEngine, parent: &Goal, step: Step, child: &Goal) {
        let child_display = child.display(engine).await;
        let (message, highlight) = match step {
            Step::NestedInstanceGiven { instance_id, parameter } => {
                let (given, span) = given_parameter(engine, parameter).await;
                let message = format!(
                    "`{}` matches `{}`, but its {given} needs `{child_display}`",
                    engine.get_qualified_name(instance_id).await,
                    parent.display(engine).await,
                );
                (message, Some(highlight(engine, span).await))
            }
            Step::DropComponent(component) => {
                let owner = parent.subject(engine).await;
                let value = child.subject(engine).await;
                match component {
                    DropComponent::TupleElement(index) => (
                        format!(
                            "dropping `{owner}` drops its element `{index}`, of type `{value}`"
                        ),
                        None,
                    ),
                    DropComponent::ClosureCapture(_) => (
                        format!(
                            "dropping the closure drops a value it captures, of type `{value}`"
                        ),
                        None,
                    ),
                    DropComponent::CoroutineUpvar(index) => {
                        coroutine_upvar(engine, parent, index, &value).await
                    }
                    DropComponent::DropPlanRequirement(_) => (
                        format!(
                            "the generated `Drop` of `{owner}` drops a value of type `{value}`"
                        ),
                        None,
                    ),
                }
            }
            Step::ContinuationCoroutine => (
                format!(
                    "calling `{}` resumes its coroutine, which needs `{child_display}`",
                    parent.subject(engine).await
                ),
                None,
            ),
            Step::MarkerImplementationPremise { implementation_id } => {
                let message = format!(
                    "`{}` holds only if `{child_display}`, by this implementation",
                    parent.display(engine).await
                );
                (message, declaration(engine, implementation_id).await)
            }
            Step::Structural(StructuralComponent::CoroutineSavedLocal(saved_local)) => {
                self.notes.push(coroutine_saved_local(engine, parent, saved_local, child).await);
                return;
            }
            Step::Structural(component) => structural(engine, parent, component, child).await,
        };

        self.note(message, highlight);
    }

    /// Explains a goal that failed for a reason of its own, without repeating
    /// what the root headline already says.
    async fn leaf(&mut self, engine: &TrackedEngine, goal: &Goal, leaf: &Leaf, at_root: bool) {
        match leaf {
            Leaf::NoMatchingInstance => {
                if !at_root {
                    self.note(
                        format!("no instance of `{}` exists", goal.display(engine).await),
                        None,
                    );
                }

                // A requirement on a type variable can be passed in by the
                // caller; one on a concrete type cannot.
                if goal.contains_poly_var() {
                    self.help = Some(format!(
                        "add `given {}` to the type-parameter list",
                        goal.display(engine).await
                    ));
                }
            }
            Leaf::UndeterminedParameter(parameter) => {
                let (name, span) = poly_var(engine, *parameter).await;
                self.note(
                    format!(
                        "`{}` matches `{}`, but does not determine its parameter `{name}`",
                        engine.get_qualified_name(parameter.parent_id()).await,
                        goal.display(engine).await,
                    ),
                    Some(highlight(engine, span).await),
                );
            }
            Leaf::AmbiguousGlobal(candidates) => {
                self.ambiguous_global(engine, goal, candidates, at_root).await;
            }
            Leaf::AmbiguousLexical(givens) => {
                self.ambiguous_lexical(engine, goal, givens, at_root).await;
            }
            Leaf::LinearType => {
                self.help = Some(format!(
                    "`{}` is a linear type: it has no Drop instance and must be consumed \
                     explicitly",
                    goal.subject(engine).await
                ));
            }
            Leaf::DropPlan(error) => self.drop_plan(engine, goal, error).await,
            Leaf::Cycle(cycle) => self.cycle(engine, cycle).await,
            Leaf::Limit { limit, recent_goals } => self.limit(engine, *limit, recent_goals).await,
            Leaf::NotReady | Leaf::Unexplained => {}
            Leaf::Overflow { limit } => {
                self.help = Some(format!("the search stopped at its depth limit of {limit}"));
            }
            Leaf::NegativeImplementation(implementation_id) => self.note(
                format!(
                    "`{}` is excluded by this negative implementation",
                    goal.subject(engine).await
                ),
                declaration(engine, *implementation_id).await,
            ),
            Leaf::BuiltIn(rule) => self.note(rule.explain(engine, goal).await, None),
            Leaf::Opaque => self.opaque(engine, goal, at_root).await,
        }
    }

    /// Explains a marker goal on a type that no marker rule applies to.
    async fn opaque(&mut self, engine: &TrackedEngine, goal: &Goal, at_root: bool) {
        // A goal on a type variable can be required of the caller; one on a
        // concrete type cannot.
        let goal_display = goal.display(engine).await;
        let help = goal.contains_poly_var().then(|| format!("add `where ({goal_display})`"));

        // At the root, the headline already states the goal, and the help
        // says what is missing.
        if !at_root || help.is_none() {
            self.note(format!("no implementation or given proves `{goal_display}`"), None);
        }
        self.help = help;
    }

    /// Points at each global instance that provides the goal.
    async fn ambiguous_global(
        &mut self,
        engine: &TrackedEngine,
        goal: &Goal,
        candidates: &[GlobalSymbolID],
        at_root: bool,
    ) {
        let mut highlights = Vec::new();
        for candidate in candidates {
            let message = format!("candidate `{}`", engine.get_qualified_name(*candidate).await);
            if let Some(span) = engine.get_span(*candidate).await {
                highlights.push(labeled(engine, span, message).await);
            }
        }
        self.ambiguity(engine, goal, "several instances provide", highlights, at_root).await;
    }

    /// Points at each given in scope that provides the goal.
    async fn ambiguous_lexical(
        &mut self,
        engine: &TrackedEngine,
        goal: &Goal,
        givens: &[GlobalPolyVarID],
        at_root: bool,
    ) {
        let mut highlights = Vec::new();
        for parameter in givens {
            let (given, span) = given_parameter(engine, *parameter).await;
            highlights.push(labeled(engine, span, given).await);
        }
        self.ambiguity(engine, goal, "several givens provide", highlights, at_root).await;
    }

    /// Follows a cycle around to the goal it repeats.
    async fn cycle(&mut self, engine: &TrackedEngine, cycle: &InstanceResolutionCycle) {
        let path = cycle.path();
        self.frames(engine, path).await;
        if let Some(repeated) = path.last() {
            self.note(
                format!(
                    "`{}` is required again while it is being resolved",
                    repeated.goal().display(engine).await
                ),
                None,
            );
        }
    }

    /// Shows the last goals of a search that stopped at a limit.
    async fn limit(
        &mut self,
        engine: &TrackedEngine,
        limit: InstanceResolutionLimit,
        recent_goals: &[InstanceResolutionFrame],
    ) {
        let shown = recent_goals.len().saturating_sub(MAX_LIMIT_GOALS);
        self.frames(engine, &recent_goals[shown..]).await;
        self.help = Some(match limit {
            InstanceResolutionLimit::Depth { limit } => {
                format!("the search stopped at its depth limit of {limit}")
            }
            InstanceResolutionLimit::CandidateVisits { limit, .. } => {
                format!("the search stopped after trying {limit} instances")
            }
        });
    }

    /// Shows the highlights of an ambiguity: in the diagnostic itself when
    /// the goal is the one in the headline, and in a note otherwise.
    async fn ambiguity(
        &mut self,
        engine: &TrackedEngine,
        goal: &Goal,
        message: &str,
        highlights: Vec<Highlight<ByteIndex>>,
        at_root: bool,
    ) {
        if at_root {
            self.related.extend(highlights);
        } else {
            self.notes.push(
                Note::builder()
                    .message(format!("{message} `{}`", goal.display(engine).await))
                    .related(highlights)
                    .build(),
            );
        }
    }

    /// Explains why the `Drop` plan of a struct cannot be generated.
    async fn drop_plan(&mut self, engine: &TrackedEngine, goal: &Goal, error: &DropPlanError) {
        let owner = goal.subject(engine).await;
        match error {
            DropPlanError::LinearField(field) => {
                self.help = Some(format!(
                    "`{owner}` has no generated Drop instance because it contains the linear type \
                     `{}`; consume it explicitly or implement Drop for it by hand",
                    field.display(engine).await
                ));
            }
            DropPlanError::MultipleInstances(instances) => {
                let mut highlights = Vec::new();
                for instance in instances {
                    if let Some(span) = engine.get_span(*instance).await {
                        let message =
                            format!("`{}` is one", engine.get_qualified_name(*instance).await);
                        highlights.push(labeled(engine, span, message).await);
                    }
                }
                self.notes.push(
                    Note::builder()
                        .message(format!("`{owner}` has several `Drop` instances"))
                        .related(highlights)
                        .build(),
                );
            }
            DropPlanError::InvalidExplicitInstance(instance) => {
                let span = match engine.get_span(*instance).await {
                    Some(span) => Some(highlight(engine, span).await),
                    None => None,
                };
                self.note(
                    format!(
                        "the `Drop` instance `{}` of `{owner}` is invalid",
                        engine.get_qualified_name(*instance).await
                    ),
                    span,
                );
            }
            DropPlanError::MissingFieldDictionary(field) => self.note(
                format!(
                    "the `Drop` of `{owner}` cannot be generated, because it stores a value of \
                     type `{}`, which has no `Drop`",
                    field.display(engine).await
                ),
                None,
            ),
            DropPlanError::NonConvergentRequirements => {
                self.note(format!("the `Drop` of `{owner}` cannot be generated"), None);
            }
        }
    }

    /// Explains why every matching instance head failed, one note per
    /// candidate, each naming the deepest goal it failed on.
    async fn candidates(
        &mut self,
        engine: &TrackedEngine,
        failure: &ProofFailure,
        candidates: &[CandidateFailure],
    ) {
        let goal = failure.goal().display(engine).await;
        for candidate in candidates.iter().take(MAX_CANDIDATES) {
            let instance_id = candidate.instance_id();
            let instance = engine.get_qualified_name(instance_id).await;
            let message = match candidate.reason() {
                Reason::Requires { failure, .. } => {
                    let deepest = failure.deepest();
                    format!(
                        "`{instance}` matches `{goal}`, but needs `{}`, which {}",
                        deepest.goal().display(engine).await,
                        deepest.reason().summary()
                    )
                }
                Reason::Leaf(Leaf::UndeterminedParameter(parameter)) => {
                    let (name, _) = poly_var(engine, *parameter).await;
                    format!(
                        "`{instance}` matches `{goal}`, but does not determine its parameter \
                         `{name}`"
                    )
                }
                reason @ (Reason::CandidatesFailed(_) | Reason::Leaf(_)) => {
                    format!("`{instance}` matches `{goal}`, but it {}", reason.summary())
                }
            };

            let span = match engine.get_span(instance_id).await {
                Some(span) => Some(highlight(engine, span).await),
                None => None,
            };
            self.note(message, span);
        }

        match candidates.len().saturating_sub(MAX_CANDIDATES) {
            0 => {}
            1 => self.note("and 1 more candidate".to_owned(), None),
            more => self.note(format!("and {more} more candidates"), None),
        }
    }

    /// Explains a path of goals the search entered, one note per step.
    async fn frames(&mut self, engine: &TrackedEngine, frames: &[InstanceResolutionFrame]) {
        for pair in frames.windows(2) {
            let [parent, child] = pair else { unreachable!("windows of two") };
            match child.introduced_by() {
                Some(step) => {
                    let parent = Goal::Instance(parent.goal().clone());
                    let child = Goal::Instance(child.goal().clone());
                    self.step(engine, &parent, step, &child).await;
                }
                None => self.note(
                    format!(
                        "`{}` requires `{}`",
                        parent.goal().display(engine).await,
                        child.goal().display(engine).await
                    ),
                    None,
                ),
            }
        }
    }
}

impl BuiltInMarkerRule {
    /// Explains why the compiler rejects `goal`.
    async fn explain(self, engine: &TrackedEngine, goal: &Goal) -> String {
        match self {
            Self::LinearTypeNotCopy => {
                format!("`{}` is linear, so it is never `Copy`", goal.subject(engine).await)
            }
            Self::CoroutineNotCopy => "a coroutine is never `Copy`".to_owned(),
            Self::UniqueReferenceNotCopy => "a unique reference is never `Copy`".to_owned(),
        }
    }
}

/// Explains why a type that satisfies a marker structurally requires a value
/// it stores to satisfy it.
async fn structural(
    engine: &TrackedEngine,
    owner: &Goal,
    component: StructuralComponent,
    value: &Goal,
) -> (String, Option<Highlight<ByteIndex>>) {
    let owner_display = owner.subject(engine).await;
    let value = value.subject(engine).await;
    match component {
        StructuralComponent::StructField(field_id) => {
            struct_field(engine, owner, &owner_display, field_id, &value).await
        }
        StructuralComponent::VariantPayload(variant_id) => (
            format!(
                "`{owner_display}` stores the payload of variant `{}`, of type `{value}`",
                &*engine.get_name(variant_id).await
            ),
            declaration(engine, variant_id).await,
        ),
        StructuralComponent::TupleElement(index) => {
            (format!("`{owner_display}` stores element `{index}`, of type `{value}`"), None)
        }
        StructuralComponent::ClosureCaptures => {
            (format!("the closure stores its captures, of type `{value}`"), None)
        }
        StructuralComponent::ClosureCapture(_) => {
            (format!("the closure stores a capture of type `{value}`"), None)
        }
        StructuralComponent::CoroutineUpvar(span) => (
            format!(
                "{} stores an argument of type `{value}`",
                coroutine_name(engine, owner, &owner_display).await
            ),
            if let Some(span) = span { Some(highlight(engine, span).await) } else { None },
        ),
        StructuralComponent::CoroutineClosureCapture(span) => (
            format!(
                "{} stores a value of type `{value}`, which the closure captures",
                coroutine_name(engine, owner, &owner_display).await
            ),
            Some(highlight(engine, span).await),
        ),
        StructuralComponent::CoroutineSavedLocal(_) => {
            unreachable!("a saved local is explained by `coroutine_saved_local`")
        }
    }
}

/// Names a coroutine by the function it suspends, as in "the coroutine of
/// `main.f`", since its type spells out every argument and given.
async fn coroutine_name(engine: &TrackedEngine, owner: &Goal, owner_display: &str) -> String {
    match owner.subject_ty().and_then(Ty::as_coroutine_view) {
        Some(CoroutineView::Def(coroutine)) => {
            format!("the coroutine of `{}`", engine.get_qualified_name(coroutine.def_id()).await)
        }
        Some(CoroutineView::TraitDef(coroutine)) => format!(
            "the coroutine of `{}`",
            engine.get_qualified_name(coroutine.trait_def_id()).await
        ),
        Some(CoroutineView::Closure(_)) => "the coroutine of the closure".to_owned(),
        None => format!("the coroutine `{owner_display}`"),
    }
}

/// Explains a value that a coroutine holds across a suspension point, at
/// where it comes from and at the suspension point.
async fn coroutine_saved_local(
    engine: &TrackedEngine,
    owner: &Goal,
    saved_local: CoroutineSavedLocal,
    value: &Goal,
) -> Note<ByteIndex> {
    let coroutine = coroutine_name(engine, owner, &owner.subject(engine).await).await;
    let value = value.subject(engine).await;

    // A callee is held by the suspension point itself, so it is the only
    // span to show.
    let (message, label) = match saved_local.kind() {
        SavedLocalKind::Variable => (
            format!("{coroutine} holds a variable of type `{value}` across a suspension point"),
            "this variable",
        ),
        SavedLocalKind::Parameter => (
            format!("{coroutine} holds a parameter of type `{value}` across a suspension point"),
            "this parameter",
        ),
        SavedLocalKind::Temporary | SavedLocalKind::Value => (
            format!("{coroutine} holds a value of type `{value}` across a suspension point"),
            "this value",
        ),
        SavedLocalKind::Continuation => (
            format!("{coroutine} holds a continuation of type `{value}` across a suspension point"),
            "this continuation",
        ),
        SavedLocalKind::Callee => (
            format!(
                "{coroutine} is suspended inside this call, so it holds the callee's coroutine of \
                 type `{value}`"
            ),
            "suspended here",
        ),
        SavedLocalKind::RunCapture => (
            format!(
                "{coroutine} is suspended inside a `run ... with`, which captures a value of type \
                 `{value}`"
            ),
            "captured by the `run ... with`",
        ),
    };

    let primary = labeled(engine, saved_local.span(), label.to_owned()).await;
    let related = if saved_local.span() == saved_local.suspension_span() {
        Vec::new()
    } else {
        vec![labeled(engine, saved_local.suspension_span(), "suspended here".to_owned()).await]
    };

    Note::builder().message(message).primary_highlight(primary).related(related).build()
}

/// Explains a field of a struct that satisfies a marker structurally, at the
/// field.
async fn struct_field(
    engine: &TrackedEngine,
    owner: &Goal,
    owner_display: &str,
    field_id: FieldID,
    value: &str,
) -> (String, Option<Highlight<ByteIndex>>) {
    let Some(struct_) = owner.subject_ty().and_then(Ty::as_struct_view) else {
        return (format!("`{owner_display}` stores a field of type `{value}`"), None);
    };

    // Only the compiler creates a continuation, so its field is not
    // something to point at in source.
    if struct_.symbol_id() == engine.get_core_item(CoreItem::ContinuationStruct).await {
        return (
            format!("the continuation stores the coroutine it resumes, of type `{value}`"),
            None,
        );
    }

    let body = engine.get_struct_body(struct_.symbol_id()).await;
    let field = &body[field_id];
    (
        format!("`{owner_display}` stores field `{}` of type `{value}`", &**field.name()),
        Some(highlight(engine, field.span()).await),
    )
}

/// Returns a highlight of the declaration of `symbol_id`, if it has one in
/// source.
async fn declaration(
    engine: &TrackedEngine,
    symbol_id: GlobalSymbolID,
) -> Option<Highlight<ByteIndex>> {
    match engine.get_span(symbol_id).await {
        Some(span) => Some(highlight(engine, span).await),
        None => None,
    }
}

/// Returns the name and declaration of a polymorphic variable, such as a
/// given parameter.
async fn poly_var(engine: &TrackedEngine, parameter: GlobalPolyVarID) -> (String, RelativeSpan) {
    let map = engine.get_poly_var_map(parameter.parent_id()).await;
    (map.name_of(parameter.id()).to_owned(), map[parameter.id()].span())
}

/// Describes a given parameter as "given `name`", or as "anonymous given"
/// when it has no name, and returns its declaration.
async fn given_parameter(
    engine: &TrackedEngine,
    parameter: GlobalPolyVarID,
) -> (String, RelativeSpan) {
    let map = engine.get_poly_var_map(parameter.parent_id()).await;
    let name = map.name_of(parameter.id());
    let description = if map.find_by_name(name) == Some(parameter.id()) {
        format!("given `{name}`")
    } else {
        "anonymous given".to_owned()
    };
    (description, map[parameter.id()].span())
}

/// Explains a dropped argument of a coroutine, at the parameter it was
/// passed for.
async fn coroutine_upvar(
    engine: &TrackedEngine,
    coroutine: &Goal,
    index: usize,
    value: &str,
) -> (String, Option<Highlight<ByteIndex>>) {
    let Some(view) = coroutine.subject_ty().and_then(Ty::as_coroutine_view) else {
        return (format!("dropping the coroutine drops its argument of type `{value}`"), None);
    };

    let signature_id = view.signature_id(engine).await;
    let parameters = engine.get_parameter_map(signature_id).await;
    let message = format!(
        "dropping the coroutine of `{}` drops its argument of type `{value}`",
        engine.get_qualified_name(signature_id).await
    );
    let highlight = match parameters.iter().nth(index).and_then(|(_, parameter)| parameter.span()) {
        Some(span) => Some(highlight(engine, span).await),
        None => None,
    };

    (message, highlight)
}

async fn highlight(engine: &TrackedEngine, span: RelativeSpan) -> Highlight<ByteIndex> {
    Highlight::builder().span(engine.to_absolute_span(&span).await).build()
}

async fn labeled(
    engine: &TrackedEngine,
    span: RelativeSpan,
    message: String,
) -> Highlight<ByteIndex> {
    Highlight::builder().span(engine.to_absolute_span(&span).await).message(message).build()
}

impl Explain for ExplainedGoal {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        // The headline states what failed, taken from the innermost part of
        // a compiler-built dictionary, and names the goal the site asked for.
        let failure = self.required_by.headline_failure(&self.failure);
        let headline = self.failure.innermost_part().reason().headline();
        let message = failure.goal().headline(engine, headline).await;

        // The primary span says why the site required the goal.
        let primary = Highlight::builder()
            .span(engine.to_absolute_span(&self.span).await)
            .maybe_message(self.required_by.label(engine).await)
            .build();

        // A value held across a suspension point is dropped there if the
        // function is abandoned, which needs explaining.
        let mut explanation = FailureExplanation::default();
        if let Some(suspension) = self.required_by.suspension() {
            explanation.related.push(
                labeled(
                    engine,
                    suspension,
                    "it is dropped here if the coroutine is dropped while suspended".to_owned(),
                )
                .await,
            );
        }

        // The notes follow the chain from the goal down to its leaf.
        explanation.explain(engine, failure).await;
        if self.required_by.suspension().is_some() && explanation.help.is_none() {
            explanation.help = Some(
                "a value held across a suspension point needs a Drop instance, even if it is \
                 consumed later"
                    .to_owned(),
            );
        }

        Explanation::builder()
            .message(message)
            .primary_highlight(primary)
            .related(explanation.related)
            .notes(explanation.notes)
            .maybe_help_message(explanation.help)
            .build()
    }
}

impl Explain for UnexplainedPredicate {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        let name = engine.get_qualified_name(self.symbol_id).await;
        let requirement = self.predicate.describe_requirement(engine).await;

        Explanation::builder()
            .message(format!("where-clause obligation for `{name}` is not satisfied"))
            .primary_highlight(labeled(engine, self.span, requirement).await)
            .build()
    }
}

impl Explain for UnsatisfiedLinearEffect {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        let requirement =
            PredicateKind::LinearEffect(self.predicate.clone()).describe_requirement(engine).await;

        let mut notes = Vec::new();
        let mut atoms = Vec::new();
        for generator in &self.non_linear {
            match generator {
                Generator::Label(label) => {
                    let term = (LabelOrType::Label(label.clone()), Guard::new());
                    let row = EffectRow::new_effect_row([term], engine).await;
                    let message = format!(
                        "`{}` is not a control-flow linear effect",
                        row.display(engine).await
                    );
                    notes.push(Note::builder().message(message).build());
                }
                Generator::Atom(atom) => {
                    let atom = atom.as_ty().display(engine).await.to_string();
                    let message = format!("no given in scope says `{atom}` is linear");
                    notes.push(Note::builder().message(message).build());
                    atoms.push(atom);
                }
            }
        }

        let help = (!atoms.is_empty()).then(|| {
            format!("consider adding `@linear({})` to the where clause", atoms.join(", "))
        });

        Explanation::builder()
            .message(self.required_by.message(engine).await)
            .primary_highlight(labeled(engine, self.span, requirement).await)
            .notes(notes)
            .maybe_help_message(help)
            .build()
    }
}

impl Explain for UnsatisfiedPredicate {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        match self {
            Self::Explained(goal) => goal.explain(engine).await,
            Self::Unexplained(predicate) => predicate.explain(engine).await,
            Self::LinearEffect(predicate) => predicate.explain(engine).await,
        }
    }
}
