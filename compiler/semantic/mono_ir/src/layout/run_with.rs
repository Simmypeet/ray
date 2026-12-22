use linkme::distributed_slice;
use qbice::{
    Decode, Encode, Identifiable, Query, StableHash, executor, program::Registration,
    storage::intern::Interned,
};
use rayc_ir::{
    cfg::{Invocation, Suspendable, Terminator},
    get_ir,
};
use rayc_qbice::{Config, RAY_PROGRAM, TrackedEngine};
use rayc_symbol::{GlobalSymbolID, linear_effect::get_effect_linearity};

use crate::{
    MonoCoroutineInstance, MonoEnvironmentInstance, MonoRunWithInstance, layout::TagType,
    operand::Constant,
};

/// The clause of one operation of a `run ... with`, which runs as a
/// coroutine.
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode, Identifiable,
)]
pub struct CoroutineClause {
    operation_id: GlobalSymbolID,
    coroutine: MonoCoroutineInstance,
}

impl CoroutineClause {
    /// The operation that the clause handles.
    #[must_use]
    pub const fn operation_id(&self) -> GlobalSymbolID { self.operation_id }

    /// The coroutine that runs the clause.
    #[must_use]
    pub const fn coroutine(&self) -> &MonoCoroutineInstance { &self.coroutine }
}

/// How the clauses of a `run ... with` run.
#[derive(Debug, Clone, PartialEq, Eq, StableHash, Encode, Decode, Identifiable)]
pub enum RunWithClauses {
    /// The body calls them through a handler record, so they have no frame.
    /// The handled effect is linear.
    Callbacks,

    /// The body yields to them.
    Coroutines(CoroutineClauses),
}

/// The clauses of a `run ... with` that run as coroutines, in the order it
/// lists them. A phase tells which of them runs, or that the body does.
#[derive(Debug, Clone, PartialEq, Eq, StableHash, Encode, Decode, Identifiable)]
pub struct CoroutineClauses(Vec<CoroutineClause>);

impl CoroutineClauses {
    pub fn iter(&self) -> impl ExactSizeIterator<Item = &CoroutineClause> { self.0.iter() }

    /// The clause of `operation_id`.
    ///
    /// # Panics
    ///
    /// Panics if no clause handles the operation.
    #[must_use]
    pub fn get(&self, operation_id: GlobalSymbolID) -> &CoroutineClause {
        &self.0[self.position(operation_id)]
    }

    fn position(&self, operation_id: GlobalSymbolID) -> usize {
        self.0
            .iter()
            .position(|clause| clause.operation_id == operation_id)
            .expect("a `run ... with` should have a clause for every operation it handles")
    }

    /// The type of the phase, which tells the body and the clauses apart.
    #[must_use]
    pub fn phase_tag_type(&self) -> TagType { TagType::for_variant_count(1 + self.0.len()) }

    /// The tag of `phase`: `0` for the body, and one more than its position
    /// for a clause.
    #[must_use]
    pub fn phase_tag(&self, phase: RunWithPhase) -> Constant {
        let tag = match phase {
            RunWithPhase::Body => 0,
            RunWithPhase::Clause(operation_id) => self.position(operation_id) + 1,
        };

        self.phase_tag_type().constant(u64::try_from(tag).expect("a tag should fit in u64"))
    }
}

/// What runs while a function is suspended at a `run ... with`: the handled
/// body, or the clause of one operation, which the body waits for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunWithPhase {
    Body,
    /// The clause of the operation runs.
    Clause(GlobalSymbolID),
}

/// The members of a [`AggregateType::RunWithFrames`].
///
/// At most one clause runs at a time, since the body waits at its operation
/// until the clause returns, so the frames of the clauses overlap.
///
/// [`AggregateType::RunWithFrames`]: crate::ty::AggregateType::RunWithFrames
#[derive(Debug, Clone, PartialEq, Eq, StableHash, Encode, Decode, Identifiable)]
pub struct RunWithLayout {
    instance: MonoRunWithInstance,
    handler_environment: Option<MonoEnvironmentInstance>,
    body: MonoCoroutineInstance,
    clauses: RunWithClauses,
}

impl RunWithLayout {
    #[must_use]
    pub const fn instance(&self) -> &MonoRunWithInstance { &self.instance }

    /// The environment that the clauses share, which only borrow it, if the
    /// `run ... with` has clauses.
    #[must_use]
    pub const fn handler_environment(&self) -> Option<&MonoEnvironmentInstance> {
        self.handler_environment.as_ref()
    }

    /// The coroutine that runs the handled body.
    #[must_use]
    pub const fn body(&self) -> &MonoCoroutineInstance { &self.body }

    /// How the clauses run.
    #[must_use]
    pub const fn clauses(&self) -> &RunWithClauses { &self.clauses }

    /// The clauses that have a frame, unless they are callbacks.
    #[must_use]
    pub const fn coroutine_clauses(&self) -> Option<&CoroutineClauses> {
        match &self.clauses {
            RunWithClauses::Callbacks => None,
            RunWithClauses::Coroutines(clauses) => Some(clauses),
        }
    }
}

/// Derives the members of what a function holds while it is suspended at a
/// `run ... with`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, StableHash, Encode, Decode, Query)]
#[value(Interned<RunWithLayout>)]
#[extend(name = build_run_with_layout, by_val)]
pub struct BuildRunWithLayout {
    /// The `run ... with` whose body and clauses determine the layout.
    pub instance: MonoRunWithInstance,
}

#[executor(config = Config)]
async fn build_run_with_layout_executor(
    key: &BuildRunWithLayout,
    engine: &TrackedEngine,
) -> Interned<RunWithLayout> {
    let instance = &key.instance;
    let owner = instance.owner();
    let source = engine.get_ir(owner.def_id()).await;
    let function = source.get_function(owner.ir_function_id());
    let invocation = function
        .block_terminator(instance.block())
        .and_then(Terminator::as_suspendable)
        .and_then(Suspendable::invocation);
    let Some(Invocation::RunWith(run_with)) = invocation else {
        panic!("the frames of a `run ... with` should be keyed by the block it ends")
    };

    // The body and the clauses are functions of the IR of the owner, in its
    // instantiation. A clause of a linear effect never suspends.
    let body = MonoCoroutineInstance::new(owner.with_ir_function(run_with.body().function_id()));
    let clauses = if engine.get_effect_linearity(run_with.effect_id()).await {
        RunWithClauses::Callbacks
    } else {
        let clauses = run_with.handlers().iter().map(|handler| CoroutineClause {
            operation_id: handler.operation_id(),
            coroutine: MonoCoroutineInstance::new(owner.with_ir_function(handler.function_id())),
        });
        RunWithClauses::Coroutines(CoroutineClauses(clauses.collect()))
    };
    let handler_environment = run_with
        .handler_capture_map()
        .map(|capture_map| MonoEnvironmentInstance::new(owner, capture_map));

    engine.intern(RunWithLayout { instance: instance.clone(), handler_environment, body, clauses })
}

#[distributed_slice(RAY_PROGRAM)]
static BUILD_RUN_WITH_LAYOUT_EXECUTOR: Registration<Config> =
    Registration::new::<BuildRunWithLayout, BuildRunWithLayoutExecutor>();
