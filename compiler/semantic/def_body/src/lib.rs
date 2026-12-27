use linkme::distributed_slice;
use qbice::{Decode, Encode, Query, StableHash, executor, program::Registration};
use rayc_ir::ir_function::IRFunctionMap;
use rayc_qbice::{Config, RAY_PROGRAM, TrackedEngine};
use rayc_symbol::GlobalSymbolID;
use rayc_typed_ast::typed_function::TypedFunctionMap;
use rayc_typed_ast_builder::tast_builder::TAstBuilder;

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode, Query,
)]
#[value((TypedFunctionMap, IRFunctionMap))]
pub struct DefBodyKey {
    symbol_id: GlobalSymbolID,
}

#[executor(config = Config)]
async fn def_body(
    &DefBodyKey { symbol_id }: &DefBodyKey,
    engine: &TrackedEngine,
) -> (TypedFunctionMap, IRFunctionMap) {
    let mut typed_ast_builder = TAstBuilder::build(engine, symbol_id).await;
    let body_dependency_graph = typed_ast_builder.create_body_dependency_graph();

    let mut capture_plan_builder = typed_ast_builder.create_capture_plan_builder();

    loop {
        typed_ast_builder.try_progress_constraints(&mut capture_plan_builder).await;
    }

    todo!()
}

#[distributed_slice(RAY_PROGRAM)]
static PARSE_EXECUTOR: Registration<Config> = Registration::new::<DefBodyKey, DefBody>();
