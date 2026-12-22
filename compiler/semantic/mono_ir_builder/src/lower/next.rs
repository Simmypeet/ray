use rayc_ir::ir_expr::IRExprID;
use rayc_mono_ir::operand::Operand;

use crate::{
    context::Context,
    emitter::{Block, Emitter, Label},
};

/// Where control continues with the result of an operation.
#[derive(Debug, Clone, Copy)]
pub(super) struct Next {
    /// The expression that receives the result.
    result: IRExprID,
    label: Label,
}

impl Next {
    pub(super) const fn new(result: IRExprID, label: Label) -> Self { Self { result, label } }

    pub(super) const fn result(self) -> IRExprID { self.result }
}

impl Emitter<'_> {
    /// Ends `block` by continuing in `next` with `value` as the result.
    pub(super) fn continue_with(
        &mut self,
        mut block: Block,
        next: Next,
        value: impl Into<Operand>,
        ctx: &Context<'_>,
    ) {
        self.store(&mut block, ctx.expression_place(next.result), value);
        self.goto(block, next.label);
    }
}
