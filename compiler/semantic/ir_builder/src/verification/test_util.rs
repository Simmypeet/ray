use std::panic::AssertUnwindSafe;

use futures::FutureExt;
use qbice::storage::intern::Interned;
use rayc_arena::ID;
use rayc_ir::{
    cfg::{BlockID, Point, Terminator},
    ir_expr::{IRExpr, IRExprID, IRExprKind},
    ir_function::{IRFunctionID, IRFunctionMap},
    scope::{Scope, ScopeID},
};
use rayc_lexical::tree::{OffsetMode, ROOT_BRANCH_ID, RelativeLocation, RelativeSpan};
use rayc_qbice::create_minimal_engine;
use rayc_source_file::GlobalSourceID;
use rayc_symbol::GlobalSymbolID;
use rayc_type::ty::{Integer, Primitive, Ty};

/// Builds the root function of an [`IRFunctionMap`] to verify.
pub(super) struct FunctionBuilder {
    functions: IRFunctionMap,
    function_id: IRFunctionID,
    ty: Interned<Ty>,
    scopes: u64,
}

impl FunctionBuilder {
    pub(super) async fn new() -> Self {
        let engine = create_minimal_engine().await;
        let ty = Ty::new_primitive(Primitive::Integer(Integer::Int32), &engine);
        let functions = IRFunctionMap::new(GlobalSymbolID::default(), test_span());
        let function_id = functions.root_id();
        Self { functions, function_id, ty, scopes: 0 }
    }

    pub(super) fn entry(&self) -> BlockID { self.functions.entry_block(self.function_id) }

    pub(super) fn block(&mut self) -> BlockID { self.functions.create_block(self.function_id) }

    /// Returns a scope not returned before. Scope verification does not
    /// read the scope tree.
    pub(super) fn scope(&mut self) -> ScopeID {
        self.scopes += 1;
        ID::<Scope>::new(self.scopes - 1)
    }

    pub(super) fn next_point(&self, block_id: BlockID) -> Point {
        let instruction_idx =
            self.functions.get_function(self.function_id).block_instructions(block_id).len();
        Point::new_instruction(block_id, instruction_idx)
    }

    /// Defines an expression of kind `kind` at the end of `block_id`.
    pub(super) fn define(&mut self, block_id: BlockID, kind: impl Into<IRExprKind>) -> IRExprID {
        let expression = self
            .functions
            .insert_expression(self.function_id, IRExpr::new(kind, test_span(), self.ty.clone()));
        self.functions.push_expression(self.function_id, block_id, expression);
        expression
    }

    /// Defines a value with no operands at the end of `block_id`.
    pub(super) fn value(&mut self, block_id: BlockID) -> IRExprID {
        self.define(block_id, IRExprKind::Error)
    }

    pub(super) fn discard(&mut self, block_id: BlockID, expression: IRExprID) {
        let drop_instance = self.ty.clone();
        self.functions.push_expr_discard(self.function_id, block_id, expression, drop_instance);
    }

    pub(super) fn push_scope(&mut self, block_id: BlockID, scope_id: ScopeID) {
        self.functions.push_scope_push_instruction(self.function_id, block_id, scope_id);
    }

    pub(super) fn pop_scope(&mut self, block_id: BlockID, scope_id: ScopeID) {
        self.functions.push_scope_pop_instruction(self.function_id, block_id, scope_id);
    }

    pub(super) fn terminate(&mut self, block_id: BlockID, terminator: Terminator) {
        self.functions.set_terminator(self.function_id, block_id, terminator);
    }

    pub(super) async fn verify(&self) { super::verify(&self.functions).await }

    /// Returns the message that verification panics with.
    pub(super) async fn verification_failure(&self) -> String {
        let payload = AssertUnwindSafe(self.verify())
            .catch_unwind()
            .await
            .expect_err("verification should fail");
        *payload.downcast::<String>().expect("a formatted panic message")
    }
}

fn test_span() -> RelativeSpan {
    RelativeSpan {
        start: RelativeLocation { offset: 0, mode: OffsetMode::Start, relative_to: ROOT_BRANCH_ID },
        end: RelativeLocation { offset: 1, mode: OffsetMode::End, relative_to: ROOT_BRANCH_ID },
        source_id: GlobalSourceID::default(),
    }
}
