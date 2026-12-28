use linkme::distributed_slice;
use qbice::{
    Decode, Encode, Identifiable, Query, StableHash, executor, program::Registration,
    storage::intern::Interned,
};
use rayc_ir::ir_function::IRFunctionMap;
use rayc_ir_builder::diagnostic::Diagnostic as IrDiagnostic;
use rayc_qbice::{Config, RAY_PROGRAM, TrackedEngine};
use rayc_symbol::GlobalSymbolID;
use rayc_typed_ast::TypedAst;
use rayc_typed_ast_builder::diagnostic::Diagnostic as TypeDiagnostic;

use crate::builder::DefBodyBuilder;

pub mod builder;
pub mod diagnostic;

/// Keeps this crate linked so its distributed query registration is retained.
pub const fn black_box() {}

/// The typed AST and the IR of a def, which are built together.
#[derive(Debug, Clone, PartialEq, Eq, StableHash, Encode, Decode, Identifiable)]
pub struct DefBody {
    typed_ast: Interned<TypedAst>,
    ir: Interned<IRFunctionMap>,
    type_diagnostics: Interned<[TypeDiagnostic]>,
    ir_diagnostics: Interned<[IrDiagnostic]>,
}

impl DefBody {
    pub(crate) const fn new(
        typed_ast: Interned<TypedAst>,
        ir: Interned<IRFunctionMap>,
        type_diagnostics: Interned<[TypeDiagnostic]>,
        ir_diagnostics: Interned<[IrDiagnostic]>,
    ) -> Self {
        Self { typed_ast, ir, type_diagnostics, ir_diagnostics }
    }

    #[must_use]
    pub const fn typed_ast(&self) -> &Interned<TypedAst> { &self.typed_ast }

    #[must_use]
    pub const fn ir(&self) -> &Interned<IRFunctionMap> { &self.ir }

    #[must_use]
    pub const fn type_diagnostics(&self) -> &Interned<[TypeDiagnostic]> { &self.type_diagnostics }

    #[must_use]
    pub const fn ir_diagnostics(&self) -> &Interned<[IrDiagnostic]> { &self.ir_diagnostics }
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode, Query,
)]
#[value(DefBody)]
pub struct DefBodyKey {
    pub symbol_id: GlobalSymbolID,
}

#[executor(config = Config)]
async fn def_body_executor(
    &DefBodyKey { symbol_id }: &DefBodyKey,
    engine: &TrackedEngine,
) -> DefBody {
    let mut builder = DefBodyBuilder::new(engine, symbol_id).await;
    builder.progress().await;
    Box::pin(builder.finish()).await
}

#[distributed_slice(RAY_PROGRAM)]
static DEF_BODY_EXECUTOR: Registration<Config> = Registration::new::<DefBodyKey, DefBodyExecutor>();

#[executor(config = Config)]
async fn typed_ast_executor(
    &rayc_typed_ast::Key { def_id }: &rayc_typed_ast::Key,
    engine: &TrackedEngine,
) -> Interned<TypedAst> {
    engine.query(&DefBodyKey { symbol_id: def_id }).await.typed_ast
}

#[distributed_slice(RAY_PROGRAM)]
static TYPED_AST_EXECUTOR: Registration<Config> =
    Registration::new::<rayc_typed_ast::Key, TypedAstExecutor>();

#[executor(config = Config)]
async fn ir_executor(
    &rayc_ir::Key { def_id }: &rayc_ir::Key,
    engine: &TrackedEngine,
) -> Interned<IRFunctionMap> {
    engine.query(&DefBodyKey { symbol_id: def_id }).await.ir
}

#[distributed_slice(RAY_PROGRAM)]
static IR_EXECUTOR: Registration<Config> = Registration::new::<rayc_ir::Key, IrExecutor>();
