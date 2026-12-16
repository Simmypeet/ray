use rayc_ir::{
    cfg::{
        BlockID as IRBlockID, Instruction as IRInstruction, Terminator as IRTerminator,
        VariantSwitch,
    },
    ir_expr::IRExprKind,
};
use rayc_mono_ir::{
    cfg::{BlockID, Branch, Switch, Terminator},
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
            IRTerminator::Suspend(suspend) => {
                if let Some(point) = ctx.suspension_point(source_block) {
                    self.lower_suspension(point, suspend, ctx).await;
                    return;
                }
                self.lower_expression(suspend.expression(), ctx).await;
                Terminator::Goto(self.lower_edge(source_block, suspend.resume_block(), ctx))
            }
            IRTerminator::VariantSwitch(switch) => {
                self.lower_variant_switch(source_block, switch, ctx).await;
                return;
            }
            IRTerminator::Handle(handle) => {
                self.lower_handle(source_block, handle, ctx).await;
                return;
            }
            IRTerminator::Jump(successor) => {
                Terminator::Goto(self.lower_edge(source_block, *successor, ctx))
            }
            IRTerminator::Conditional(conditional) => Terminator::Branch(Branch::new(
                ctx.expression_operand(conditional.condition()),
                self.lower_edge(source_block, conditional.then_block(), ctx),
                self.lower_edge(source_block, conditional.else_block(), ctx),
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

    async fn lower_variant_switch(
        &mut self,
        source_block: IRBlockID,
        switch: &VariantSwitch,
        ctx: &Context<'_>,
    ) {
        let engine = self.engine();
        let otherwise =
            switch.otherwise().map(|otherwise| self.lower_edge(source_block, otherwise, ctx));

        // every variant goes to `otherwise`, so the discriminant is not read
        let Some((first_variant, _)) = switch.cases().next() else {
            self.set_terminator(otherwise.map_or(Terminator::Unreachable, Terminator::Goto));
            return;
        };

        let discriminant_type = TagType::of_variant_enum(first_variant, engine).await;
        let scrutinee = self.lower_address(switch.address(), ctx).await;
        let discriminant = self.new_temporary_place(engine.intern(discriminant_type.mono_type()));
        self.assign(discriminant.clone(), Rvalue::Discriminant(scrutinee));

        let mut targets = Vec::with_capacity(switch.cases().len());
        for (variant_id, target) in switch.cases() {
            let index = VariantIndex::of_variant(variant_id, engine).await;
            let target = self.lower_edge(source_block, target, ctx);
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

    pub(super) fn lower_edge(
        &mut self,
        predecessor: IRBlockID,
        successor: IRBlockID,
        ctx: &Context<'_>,
    ) -> BlockID {
        let target = ctx.block(successor);

        // place all incoming phi values into their destination locals.
        let copies = ctx
            .source_block_instructions(successor)
            .iter()
            .filter_map(|instruction| {
                let IRInstruction::Expression(expression_id) = instruction else {
                    return None;
                };
                let IRExprKind::Phi(phi) = ctx.source_expression(*expression_id).kind() else {
                    return None;
                };
                let incoming = phi.value_from(predecessor).unwrap_or_else(|| {
                    panic!("phi {expression_id:?} has no input for predecessor {predecessor:?}")
                });
                Some((ctx.expression_place(*expression_id), ctx.expression_operand(incoming)))
            })
            .collect::<Vec<_>>();

        if copies.is_empty() {
            return target;
        }

        // create a temporary block between the predecessor and successor to
        // perform the phi copies
        self.in_new_block(|emit| {
            for (destination, value) in copies {
                emit.store(destination, value);
            }

            emit.set_terminator(Terminator::Goto(target));
        })
    }
}
