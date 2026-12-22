use qbice::storage::intern::Interned;
use rayc_ir::{
    cfg::{Call as IRCall, CallTarget},
    ir_expr::IRExprID,
};
use rayc_mono_ir::{
    operand::Constant,
    place::Place,
    rvalue::{OffsetDirection, PointerCast, PointerOffset, Rvalue},
    ty::MonoType,
};
use rayc_symbol::core_item::{
    ConstPtrIntrinsic, Intrinsic, MemIntrinsic, MutPtrInstrinsic, PtrIntrinsic,
};
use rayc_type::poly_var::{GlobalPolyVarID, get_poly_var_map};

use crate::{
    context::Context,
    emitter::{Block, Emitter},
};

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
    pub(super) async fn try_lower_intrinsic_call(
        &mut self,
        block: &mut Block,
        call: &IRCall,
        result: IRExprID,
        ctx: &Context<'_>,
    ) -> bool {
        let Some(intrinsic) = self.intrinsic_callee(call) else { return false };
        self.lower_intrinsic_call(block, intrinsic, call, result, ctx).await;
        true
    }

    /// Stores the value of `intrinsic` in the place of `result`.
    async fn lower_intrinsic_call(
        &mut self,
        block: &mut Block,
        intrinsic: Intrinsic,
        call: &IRCall,
        result: IRExprID,
        ctx: &Context<'_>,
    ) {
        let destination = ctx.expression_place(result);
        let arguments = call.arguments();

        match intrinsic {
            // A reference and a raw pointer share their representation.
            Intrinsic::Mem(MemIntrinsic::CastMutRefToPtr | MemIntrinsic::CastRefToPtr)
            | Intrinsic::Ptr(
                PtrIntrinsic::Mut(MutPtrInstrinsic::ToRef)
                | PtrIntrinsic::Const(ConstPtrIntrinsic::ToRef),
            ) => {
                let [source] = arguments else { panic!("{intrinsic:?} takes one argument") };
                self.store(block, destination, ctx.expression_operand(*source));
            }
            Intrinsic::Ptr(
                PtrIntrinsic::Mut(MutPtrInstrinsic::Cast | MutPtrInstrinsic::CastConst)
                | PtrIntrinsic::Const(ConstPtrIntrinsic::Cast),
            ) => {
                let [pointer] = arguments else { panic!("{intrinsic:?} takes one argument") };
                let cast = PointerCast::new(
                    ctx.expression_operand(*pointer),
                    ctx.expression_type(result).clone(),
                );
                self.assign(block, destination, Rvalue::PointerCast(cast));
            }
            Intrinsic::Ptr(
                PtrIntrinsic::Mut(MutPtrInstrinsic::Add | MutPtrInstrinsic::Offset)
                | PtrIntrinsic::Const(ConstPtrIntrinsic::Add | ConstPtrIntrinsic::Offset),
            ) => self.lower_pointer_offset(block, call, destination, OffsetDirection::Forward, ctx),
            Intrinsic::Ptr(
                PtrIntrinsic::Mut(MutPtrInstrinsic::Sub)
                | PtrIntrinsic::Const(ConstPtrIntrinsic::Sub),
            ) => {
                self.lower_pointer_offset(block, call, destination, OffsetDirection::Backward, ctx);
            }
            Intrinsic::Mem(MemIntrinsic::SizeOf) => {
                let ty = self.sole_type_argument(call).await;
                self.assign(block, destination, Rvalue::SizeOf(ty));
            }
            Intrinsic::Mem(MemIntrinsic::AlignOf) => {
                let ty = self.sole_type_argument(call).await;
                self.assign(block, destination, Rvalue::AlignOf(ty));
            }
            Intrinsic::Ptr(
                PtrIntrinsic::Mut(MutPtrInstrinsic::Read)
                | PtrIntrinsic::Const(ConstPtrIntrinsic::Read),
            ) => {
                let [pointer] = arguments else { panic!("{intrinsic:?} takes one argument") };
                let slot = self.pointee(*pointer, ctx);
                self.store(block, destination, slot);
            }
            Intrinsic::Ptr(PtrIntrinsic::Mut(MutPtrInstrinsic::Write)) => {
                let [pointer, value] = arguments else {
                    panic!("{intrinsic:?} takes two arguments")
                };
                let slot = self.pointee(*pointer, ctx);
                self.store(block, slot, ctx.expression_operand(*value));
                self.store(block, destination, Constant::Unit);
            }
        }
    }

    /// Stores the pointer argument of `call` moved by its count argument.
    fn lower_pointer_offset(
        &mut self,
        block: &mut Block,
        call: &IRCall,
        destination: Place,
        direction: OffsetDirection,
        ctx: &Context<'_>,
    ) {
        let [pointer, count] = call.arguments() else {
            panic!("a pointer offset takes two arguments")
        };
        let element = ctx.expression_type(*pointer).assert_as_pointer().pointee().clone();
        let offset = PointerOffset::new(
            ctx.expression_operand(*pointer),
            direction,
            ctx.expression_operand(*count),
            element,
        );
        self.assign(block, destination, Rvalue::PointerOffset(offset));
    }

    /// The type that `call` gives the only type parameter of its callee.
    async fn sole_type_argument(&self, call: &IRCall) -> Interned<MonoType> {
        let CallTarget::Direct { function_id, subst } = call.target() else {
            panic!("an intrinsic is only called directly")
        };
        let poly_vars = self.engine().get_poly_var_map(*function_id).await;
        let mut parameters = poly_vars.type_parameters();
        let (Some((parameter, _)), None) = (parameters.next(), parameters.next()) else {
            panic!("the intrinsic takes one type parameter")
        };
        let ty = subst
            .get(&GlobalPolyVarID::new(*function_id, parameter))
            .expect("a direct call instantiates every type parameter");
        self.resolver().lower_type(ty).await
    }

    /// The place that the pointer or reference `pointer` points to.
    fn pointee(&self, pointer: IRExprID, ctx: &Context<'_>) -> Place {
        self.project(&ctx.expression_place(pointer)).dereference()
    }
}
