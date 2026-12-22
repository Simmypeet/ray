//! Lowers one concrete function into an independently cached
//! [`MonoFunction`]: one function of the semantic IR of a concrete definition,
//! one generated nominal Drop instance, or the `coroutine_resume` or the
//! `coroutine_drop` of one coroutine.
//!
//! The crate executes the [`MonoFunctionKey`] query, which callers ask through
//! `get_mono_function`. It exposes nothing else.

// The cursor methods of `Emitter` are marked until every caller passes blocks.
#![allow(deprecated)]

use linkme::distributed_slice;
use qbice::{executor, program::Registration, storage::intern::Interned};
use rayc_ir::get_ir;
use rayc_mono_ir::{
    MonoBodyInstance, MonoCoroutineInstance, MonoFunctionInstance,
    function::{MonoFunction, MonoFunctionKey},
    signature::get_coroutine_signature,
};
use rayc_qbice::{Config, RAY_PROGRAM, TrackedEngine};

use crate::{context::Context, emitter::Emitter, resolver::Resolver};

mod context;
mod emitter;
mod lower;
mod nominal_drop;
mod resolver;

/// Keeps this crate linked so its distributed query registration is retained.
pub const fn black_box() {}

#[executor(config = Config)]
async fn mono_function_executor(
    key: &MonoFunctionKey,
    engine: &TrackedEngine,
) -> Interned<MonoFunction> {
    let function = lower_function(engine, key.instance.clone()).await;
    assert_terminated(&function);

    engine.intern(function)
}

/// Catches a block that lowering forgot to end, while it is known which
/// function it is in.
fn assert_terminated(function: &MonoFunction) {
    for (id, block) in function.blocks() {
        assert!(
            block.terminator().is_some(),
            "MonoIR block {id:?} of {:?} should be terminated",
            function.instance()
        );
    }
}

#[distributed_slice(RAY_PROGRAM)]
static MONO_FUNCTION_EXECUTOR: Registration<Config> =
    Registration::new::<MonoFunctionKey, MonoFunctionExecutor>();

/// Lowers the function that `instance` identifies into `MonoFunction`.
///
/// # Panics
///
/// Panics for an `extern def`, which has no body to lower: it is only
/// declared.
async fn lower_function(engine: &TrackedEngine, instance: MonoFunctionInstance) -> MonoFunction {
    match instance {
        MonoFunctionInstance::Body(instance) => lower_body(engine, instance).await,
        MonoFunctionInstance::ExternDef(_) => panic!("an `extern def` has no body to lower"),
        MonoFunctionInstance::NominalDrop(instance) => nominal_drop::lower(engine, instance).await,
        MonoFunctionInstance::CoroutineResume(instance) => {
            lower_coroutine_resume(engine, instance).await
        }
        MonoFunctionInstance::CoroutineDrop(instance) => {
            lower_coroutine_drop(engine, instance).await
        }
    }
}

/// Lowers one function of the IR of a concrete definition in callback style.
async fn lower_body(engine: &TrackedEngine, instance: MonoBodyInstance) -> MonoFunction {
    let resolver = Resolver::new(engine.clone(), instance.substitution().clone());
    let source = engine.get_ir(instance.def_id()).await;

    // The function implements the signature its callers spell.
    let signature = resolver.callback_signature(&instance).await;
    let mut output = MonoFunction::new(instance.clone(), signature, engine);

    let (mut emit, entry) = Emitter::new(&resolver, &mut output).await;
    emit.set_cursor(entry);
    let ctx = Context::new_callback(&resolver, instance, source, &mut emit).await;
    Box::pin(emit.lower_function(&ctx)).await;

    output
}

/// Lowers the `coroutine_resume` function of one concrete coroutine.
async fn lower_coroutine_resume(
    engine: &TrackedEngine,
    instance: MonoCoroutineInstance,
) -> MonoFunction {
    let resolver = Resolver::new(engine.clone(), instance.body().substitution().clone());
    let source = engine.get_ir(instance.body().def_id()).await;

    let signature = engine.get_coroutine_signature(instance.clone()).await;
    let mut output =
        MonoFunction::new(instance.clone(), signature.resume_signature().clone(), engine);

    let (mut emit, entry) = Emitter::new(&resolver, &mut output).await;
    emit.set_cursor(entry);
    assert!(
        emit.intrinsic_of(instance.body().def_id()).is_none(),
        "an intrinsic is not a coroutine"
    );
    let ctx = Context::new_coroutine(&resolver, &instance, source, &mut emit).await;
    Box::pin(emit.lower_coroutine(&ctx)).await;

    output
}

/// Lowers the `coroutine_drop` function of one concrete coroutine.
async fn lower_coroutine_drop(
    engine: &TrackedEngine,
    instance: MonoCoroutineInstance,
) -> MonoFunction {
    let resolver = Resolver::new(engine.clone(), instance.body().substitution().clone());
    let source = engine.get_ir(instance.body().def_id()).await;

    let signature = engine.get_coroutine_signature(instance.clone()).await;
    let mut output = MonoFunction::new(
        MonoFunctionInstance::CoroutineDrop(instance.clone()),
        signature.drop_signature().clone(),
        engine,
    );

    let (emit, entry) = Emitter::new(&resolver, &mut output).await;
    assert!(
        emit.intrinsic_of(instance.body().def_id()).is_none(),
        "an intrinsic is not a coroutine"
    );
    let ctx = Context::new_coroutine_drop(&resolver, &instance, source, &emit).await;
    Box::pin(emit.lower_coroutine_drop(entry, &ctx)).await;

    output
}
