use rayc_ir::cfg::{BlockID as IRBlockID, Suspendable, Terminator as IRTerminator, VariantSwitch};
use rayc_mono_ir::{
    cfg::{Branch, Switch, Terminator},
    layout::{TagType, VariantIndex},
    operand::{Constant, Operand},
    rvalue::Rvalue,
};

use crate::{context::Context, emitter::Emitter};

impl Emitter<'_> {
    pub(super) async fn lower_terminator(
        &mut self,
        source_block: IRBlockID,
        terminator: &IRTerminator,
        ctx: &Context<'_>,
    ) {
        let terminator = match terminator {
            IRTerminator::Suspendable(suspendable) => {
                let result = ctx.source_result_param(suspendable);
                let invoke = match suspendable {
                    Suspendable::Invoke(invoke) => invoke,
                    Suspendable::Handle(handle) => {
                        self.lower_handle(source_block, handle, result, ctx).await;
                        return;
                    }
                };
                if let Some(point) = ctx.suspension_point(source_block) {
                    self.lower_suspension(point, invoke, result, ctx).await;
                    return;
                }
                self.lower_invocation(invoke.invocation(), result, ctx).await;
                Terminator::Goto(ctx.block(invoke.resume_block()))
            }
            IRTerminator::VariantSwitch(switch) => {
                self.lower_variant_switch(switch, ctx).await;
                return;
            }
            IRTerminator::Jump(jump) => {
                let param = ctx.source_jump_param(jump);
                if let (Some(param), Some(argument)) = (param, jump.argument()) {
                    self.store_at_cursor(
                        ctx.expression_place(param),
                        ctx.expression_operand(argument),
                    );
                }
                Terminator::Goto(ctx.block(jump.target()))
            }
            IRTerminator::Conditional(conditional) => Terminator::Branch(Branch::new(
                ctx.expression_operand(conditional.condition()),
                ctx.block(conditional.then_block()),
                ctx.block(conditional.else_block()),
            )),
            // Only an abandon edge reaches it, which neither direct form nor
            // `coroutine_resume` takes. Only `coroutine_drop` lowers abandon
            // blocks, with `lower_abandon_block`.
            IRTerminator::Abandon => {
                unreachable!("an abandon block is only lowered into `coroutine_drop`")
            }
            IRTerminator::Panic(panic) => Terminator::Panic(panic.message().cloned()),
            IRTerminator::Unreachable => Terminator::Unreachable,
            IRTerminator::Return(value) => {
                let value = value.map_or_else(
                    || Operand::Constant(Constant::Unit),
                    |value| ctx.expression_operand(value),
                );

                if ctx.is_coroutine() {
                    self.lower_complete_coroutine(value, ctx);
                    return;
                }
                Terminator::Return(Some(value))
            }
        };
        self.set_terminator(terminator);
    }

    async fn lower_variant_switch(&mut self, switch: &VariantSwitch, ctx: &Context<'_>) {
        let engine = self.engine();
        let otherwise = switch.otherwise().map(|otherwise| ctx.block(otherwise));

        // every variant goes to `otherwise`, so the discriminant is not read
        let Some((first_variant, _)) = switch.cases().next() else {
            self.set_terminator(otherwise.map_or(Terminator::Unreachable, Terminator::Goto));
            return;
        };

        let discriminant_type = TagType::of_variant_enum(first_variant, engine).await;
        let scrutinee = self.lower_address(switch.address(), ctx).await;
        let discriminant = self.new_temporary_place(engine.intern(discriminant_type.mono_type()));
        self.assign_at_cursor(discriminant.clone(), Rvalue::Discriminant(scrutinee));

        let mut targets = Vec::with_capacity(switch.cases().len());
        for (variant_id, target) in switch.cases() {
            let index = VariantIndex::of_variant(variant_id, engine).await;
            let target = ctx.block(target);
            targets.push((discriminant_type.constant(u64::from(index.index())), target));
        }

        let discriminant = Operand::Copy(discriminant);
        match otherwise {
            Some(otherwise) => {
                self.set_terminator(Terminator::Switch(Switch::new(
                    discriminant,
                    targets,
                    otherwise,
                )));
            }
            None => self.set_switch_terminator(discriminant, targets),
        }
    }
}
