use rayc_ir_builder::builder::IrBuilder;
use rayc_qbice::TrackedEngine;
use rayc_symbol::GlobalSymbolID;
use rayc_typed_ast::{
    body_dependency_graph::BodyDependencyGraph, capture_plan::CapturePlanBuilder,
    typed_function::TypedFunctionID,
};
use rayc_typed_ast_builder::tast_builder::TAstBuilder;

use crate::DefBody;

/// Infers the types of a def, lowering each of its bodies as soon as nothing
/// in it can change anymore.
#[derive(Debug)]
pub struct DefBodyBuilder {
    typed_ast: TAstBuilder,
    captures: CapturePlanBuilder,
    ir: IrBuilder,
    graph: BodyDependencyGraph,
}

impl DefBodyBuilder {
    pub async fn new(engine: &TrackedEngine, def_id: GlobalSymbolID) -> Self {
        let typed_ast = TAstBuilder::build(engine, def_id).await;

        Self {
            captures: typed_ast.create_capture_plan_builder(),
            ir: IrBuilder::new(engine.clone(), def_id, typed_ast.functions()).await,
            graph: typed_ast.create_body_dependency_graph(),
            typed_ast,
        }
    }

    /// Alternates between solving and lowering, defaulting numeric types only
    /// when neither progresses.
    pub async fn progress(&mut self) {
        loop {
            self.typed_ast.try_progress_constraints(&mut self.captures).await;

            if !self.lower_ready_bodies().await && !self.typed_ast.default_numerics().await {
                break;
            }
        }
    }

    /// Solves what is left by assumption, then lowers every body left.
    pub async fn finish(self) -> DefBody {
        let Self { mut typed_ast, mut captures, mut ir, graph } = self;
        typed_ast.solve_remaining(&mut captures).await;
        let captures = captures.finish();

        let engine = typed_ast.engine().clone();
        let (typed_ast, type_diagnostics) = typed_ast.finish().await;

        for function_id in graph.innermost_first() {
            if !ir.is_lowered(function_id) {
                ir.lower_body(typed_ast.functions(), &captures, function_id).await;
                ir.analyze_body(function_id).await;
            }
        }

        let (ir, ir_diagnostics) = ir.finish(&typed_ast).await;

        DefBody::new(
            engine.intern(typed_ast),
            engine.intern(ir),
            engine.intern_unsized(type_diagnostics),
            engine.intern_unsized(ir_diagnostics),
        )
    }

    async fn lower_ready_bodies(&mut self) -> bool {
        let mut progressed = false;

        // a body comes after the ones nested in it, so one pass is enough
        for function_id in self.graph.innermost_first() {
            if self.ir.is_lowered(function_id) || !self.is_ready(function_id) {
                continue;
            }

            self.ir
                .lower_body(self.typed_ast.functions(), self.captures.plans(), function_id)
                .await;
            self.ir.analyze_body(function_id).await;
            progressed = true;
        }

        progressed
    }

    fn is_ready(&self, function_id: TypedFunctionID) -> bool {
        self.graph.children_of(function_id).all(|child| self.ir.is_lowered(child))
            && self.typed_ast.is_fully_solved(function_id, &self.captures)
    }
}
