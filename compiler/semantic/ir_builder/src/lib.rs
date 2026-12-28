use qbice::storage::intern::Interned;
use rayc_ir::ir_function::IRFunctionMap as IrFunctionMap;
use rayc_lexical::tree::RelativeSpan;
use rayc_qbice::TrackedEngine;
use rayc_symbol::GlobalSymbolID;
use rayc_type::ty::Ty;
use rayc_typed_ast::{TypedAst, body_dependency_graph::BodyDependencyGraph};

use crate::{builder::IrBuilder, context::LoweringContext, diagnostic::Diagnostic};

pub mod builder;
mod context;
mod coroutine_marker;
pub mod diagnostic;
mod expression;
pub mod query;
mod saved_local;
mod statement;
mod verification;

/// Keeps this crate linked so its distributed query registration is retained.
pub const fn black_box() {}

/// Lowers every body of a def into control-flow IR and runs memory analysis
/// on it, innermost first.
///
/// Dictionaries the IR selects itself are resolved in the environment of
/// `def_id`.
pub async fn lower_function(
    engine: &TrackedEngine,
    def_id: GlobalSymbolID,
    typed_ast: &TypedAst,
    return_ty: Interned<Ty>,
    span: Option<RelativeSpan>,
) -> (IrFunctionMap, Vec<Diagnostic>) {
    let functions = typed_ast.functions();
    let graph = BodyDependencyGraph::new(functions);
    let context = LoweringContext::new(functions, typed_ast.captures(), &graph);
    let mut builder = IrBuilder::new(engine.clone(), def_id, functions, return_ty, span).await;

    for function_id in graph.innermost_first() {
        builder.lower_body(&context, function_id).await;
        builder.analyze_body(function_id).await;
    }

    builder.finish(typed_ast.no_error())
}
