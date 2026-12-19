use rayc_ir::{
    cfg::{Call as IRCall, CallTarget},
    ir_expr::IRExprID,
};
use rayc_mono_ir::{
    operand::{Constant, Operand},
    place::Place,
};
use rayc_symbol::core_item::{
    ConstPtrIntrinsic, Intrinsic, MemIntrinsic, MutPtrInstrinsic, PtrIntrinsic,
};

use crate::{context::Context, emitter::Emitter};

impl Emitter<'_> {
    /// The intrinsic that `call` calls, if any.
    pub(super) fn intrinsic_callee(&self, call: &IRCall) -> Option<Intrinsic> {
        match call.target() {
            CallTarget::Direct { function_id, .. } => self.intrinsic_of(*function_id),
            CallTarget::UnresolvedInstanceAssociated { .. } => None,
        }
    }

    /// Lowers `call` to plain instructions if it calls an intrinsic, and tells
    /// whether it did.
    pub(super) fn try_lower_intrinsic_call(
        &mut self,
        call: &IRCall,
        result: IRExprID,
        ctx: &Context<'_>,
    ) -> bool {
        let Some(intrinsic) = self.intrinsic_callee(call) else { return false };
        self.lower_intrinsic_call(intrinsic, call.arguments(), result, ctx);
        true
    }

    /// Stores the value of `intrinsic` in the place of `result`.
    fn lower_intrinsic_call(
        &mut self,
        intrinsic: Intrinsic,
        arguments: &[IRExprID],
        result: IRExprID,
        ctx: &Context<'_>,
    ) {
        let destination = ctx.expression_place(result);

        match intrinsic {
            // A reference and a raw pointer share their representation.
            Intrinsic::Mem(MemIntrinsic::FromMutRef | MemIntrinsic::FromRef) => {
                let [reference] = arguments else { panic!("{intrinsic:?} takes one argument") };
                self.store(destination, ctx.expression_operand(*reference));
            }
            Intrinsic::Ptr(
                PtrIntrinsic::Mut(MutPtrInstrinsic::Read)
                | PtrIntrinsic::Const(ConstPtrIntrinsic::Read),
            ) => {
                let [pointer] = arguments else { panic!("{intrinsic:?} takes one argument") };
                let slot = self.pointee(*pointer, ctx);
                self.store(destination, Operand::Copy(slot));
            }
            Intrinsic::Ptr(PtrIntrinsic::Mut(MutPtrInstrinsic::Write)) => {
                let [pointer, value] = arguments else {
                    panic!("{intrinsic:?} takes two arguments")
                };
                let slot = self.pointee(*pointer, ctx);
                self.store(slot, ctx.expression_operand(*value));
                self.store_constant(destination, Constant::Unit);
            }
        }
    }

    /// The place that the pointer or reference `pointer` points to.
    fn pointee(&self, pointer: IRExprID, ctx: &Context<'_>) -> Place {
        self.project(&ctx.expression_place(pointer)).dereference()
    }
}
