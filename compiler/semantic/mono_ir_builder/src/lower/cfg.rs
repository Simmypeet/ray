use rayc_ir::cfg::{BlockID as IRBlockID, Suspendable, Terminator as IRTerminator, VariantSwitch};
use rayc_mono_ir::{
    layout::{TagType, VariantIndex, coroutine::FrameState},
    operand::{Constant, Operand},
    rvalue::Rvalue,
};

use super::{next::Next, suspension::OpenSuspension};
use crate::{
    context::Context,
    emitter::{Block, Emitter, Switch},
};

impl Emitter<'_> {
    pub(super) async fn lower_terminator(
        &mut self,
        mut block: Block,
        source_block: IRBlockID,
        terminator: &IRTerminator,
        dispatch: Option<&mut Switch>,
        ctx: &Context<'_>,
    ) {
        match terminator {
            IRTerminator::Suspendable(suspendable) => {
                let suspension = self.create_suspension(source_block, dispatch, ctx);
                self.lower_suspendable(block, suspension, suspendable, ctx).await;
            }
            IRTerminator::VariantSwitch(switch) => {
                self.lower_variant_switch(block, switch, ctx).await;
            }
            IRTerminator::Jump(jump) => {
                let param = ctx.source_jump_param(jump);
                if let (Some(param), Some(argument)) = (param, jump.argument()) {
                    let argument = ctx.expression_operand(argument);
                    self.store(&mut block, ctx.expression_place(param), argument);
                }
                self.goto(block, ctx.get_label_of_source_block(jump.target()));
            }
            IRTerminator::Conditional(conditional) => self.branch(
                block,
                ctx.expression_operand(conditional.condition()),
                ctx.get_label_of_source_block(conditional.then_block()),
                ctx.get_label_of_source_block(conditional.else_block()),
            ),
            // Only an abandon edge reaches it, which neither direct form nor
            // `coroutine_resume` takes. Only `coroutine_drop` lowers abandon
            // blocks, with `lower_abandon_block`.
            IRTerminator::Abandon => {
                unreachable!("an abandon block is only lowered into `coroutine_drop`")
            }
            IRTerminator::Panic(panic) => self.panic(block, panic.message().cloned()),
            IRTerminator::Unreachable => self.unreachable(block),
            IRTerminator::Return(value) => {
                let value = value.map_or_else(
                    || Operand::Constant(Constant::Unit),
                    |value| ctx.expression_operand(value),
                );

                if ctx.is_coroutine() {
                    self.lower_complete_coroutine(block, value, ctx);
                } else {
                    self.return_value(block, value);
                }
            }
        }
    }

    /// The suspension at the end of `source_block`, if the function suspends
    /// there, whose resumed block `dispatch` enters.
    fn create_suspension(
        &mut self,
        source_block: IRBlockID,
        dispatch: Option<&mut Switch>,
        ctx: &Context<'_>,
    ) -> Option<OpenSuspension> {
        let point = ctx.suspension_point(source_block)?;
        let dispatch = dispatch.expect("only a `coroutine_resume` suspends");
        let state = ctx.frame().state_tag(FrameState::Suspended(point));

        Some(OpenSuspension::new(point, dispatch.add_new_block_to_case(self, state)))
    }

    async fn lower_suspendable(
        &mut self,
        block: Block,
        suspension: Option<OpenSuspension>,
        suspendable: &Suspendable,
        ctx: &Context<'_>,
    ) {
        let result = ctx.source_result_param(suspendable);
        match (suspendable, suspension) {
            (Suspendable::Handle(handle), suspension) => {
                let next = Next::new(result, ctx.get_label_of_source_block(handle.return_block()));
                self.lower_handle(block, suspension, handle, next, ctx).await;
            }
            (Suspendable::Invoke(invoke), Some(suspension)) => {
                let next = Next::new(result, ctx.get_label_of_source_block(invoke.resume_block()));
                self.lower_suspension(block, suspension, invoke.invocation(), next, ctx).await;
            }
            (Suspendable::Invoke(invoke), None) => {
                let block = self.lower_invocation(block, invoke.invocation(), result, ctx).await;
                self.goto(block, ctx.get_label_of_source_block(invoke.resume_block()));
            }
        }
    }

    async fn lower_variant_switch(
        &mut self,
        mut block: Block,
        switch: &VariantSwitch,
        ctx: &Context<'_>,
    ) {
        let engine = self.engine();
        let otherwise =
            switch.otherwise().map(|otherwise| ctx.get_label_of_source_block(otherwise));

        // every variant goes to `otherwise`, so the discriminant is not read
        let Some((first_variant, _)) = switch.cases().next() else {
            match otherwise {
                Some(otherwise) => self.goto(block, otherwise),
                None => self.unreachable(block),
            }
            return;
        };

        let discriminant_type = TagType::of_variant_enum(first_variant, engine).await;
        let scrutinee = self.lower_address(switch.address(), ctx).await;
        let discriminant = self.bind(
            &mut block,
            engine.intern(discriminant_type.mono_type()),
            Rvalue::Discriminant(scrutinee),
        );

        let mut targets = Switch::new(block, discriminant);
        for (variant_id, target) in switch.cases() {
            let index = VariantIndex::of_variant(variant_id, engine).await;
            let tag = discriminant_type.constant(u64::from(index.index()));
            targets.add_jump(tag, ctx.get_label_of_source_block(target));
        }

        match otherwise {
            Some(otherwise) => targets.finish_or(self, otherwise),
            None => targets.finish(self),
        }
    }
}
