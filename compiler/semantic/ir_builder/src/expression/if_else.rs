use rayc_ir::cfg::{Conditional, Terminator};
use rayc_typed_ast::typed_expr::if_else::IfElse;

use crate::{
    builder::{BodyBuilder, function_build_state::scope_tracker::ScopeKind},
    context::LoweringContext,
    expression::{Lower, LoweredExpression, TypedExprWithID},
};

impl<'a> Lower<TypedExprWithID<&'a IfElse>> for BodyBuilder<'_> {
    async fn lower(
        &mut self,
        context: &LoweringContext<'_>,
        expression: TypedExprWithID<&'a IfElse>,
    ) -> LoweredExpression {
        let typed_expression = context.expression(expression.id());
        let span = typed_expression.span();
        let ty = typed_expression.ty().clone();
        let if_else = expression.node();

        // Lower the conditional arms as a chain whose false edges advance to
        // the next condition (or the final else path).
        let (merge_block, merged) = self.create_block_with_param(span, ty);
        let branch_count =
            if_else.conditional_arms().count() + usize::from(if_else.else_arm().is_some());
        let mut arm_scopes = self.create_scope_branch(branch_count).into_iter();

        for conditional_arm in if_else.conditional_arms() {
            let condition = self.lower_rvalue_by_id(context, conditional_arm.condition()).await;
            let arm_block = self.create_block();
            let next_condition_block = self.create_block();
            self.terminate(Terminator::Conditional(Conditional::new(
                condition,
                arm_block,
                next_condition_block,
            )));

            self.select_block(arm_block);
            self.enter_existing_scope(
                arm_scopes.next().expect("a conditional arm scope should exist"),
                ScopeKind::Lexical,
            );
            let value = self.lower_rvalue_by_id(context, conditional_arm.arm()).await;
            self.exit_scope();
            self.jump_with(merge_block, value);

            self.select_block(next_condition_block);
        }

        // A missing else is the implicit unit-valued fallthrough path.
        let else_value = if let Some(else_arm) = if_else.else_arm() {
            self.enter_existing_scope(
                arm_scopes.next().expect("an else arm scope should exist"),
                ScopeKind::Lexical,
            );
            let value = self.lower_rvalue_by_id(context, else_arm).await;
            self.exit_scope();
            value
        } else {
            self.emit_unit(span)
        };
        assert!(arm_scopes.next().is_none(), "all if arm scopes should be lowered");
        self.jump_with(merge_block, else_value);

        self.select_block(merge_block);
        LoweredExpression::RValue(merged)
    }
}
