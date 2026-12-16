use qbice::storage::intern::Interned;
use rayc_lexical::tree::RelativeSpan;
use rayc_source_file::SourceElement;
use rayc_syntax::expression::{Arm as ArmSyntax, IfElse as IfElseSyntax, IfElseCondition};
use rayc_type::ty::{Primitive, Ty};
use rayc_typed_ast::typed_expr::{
    TypedExprID,
    arm::{Arm, ArmWithSpan},
    if_else::{ConditionalArm, IfElse},
};

use crate::{
    bind::Bind,
    tast_builder::{StatementBlockKind, TAstBuilder},
};

impl Bind<IfElseSyntax> for TAstBuilder {
    async fn bind(&mut self, syn: IfElseSyntax) -> TypedExprID {
        // Bind every condition and arm in source order so names introduced by a
        // statement block remain local to that block.
        let mut conditional_arms = Vec::new();

        let condition = self.bind_if_condition(syn.condition()).await;
        let then_arm = self.bind_if_arm(syn.then_arm()).await;
        if let (Some(condition), Some(arm)) = (condition, then_arm) {
            conditional_arms.push(ConditionalArm::new(condition, arm));
        }

        for elif in syn.elif_arms() {
            let condition = self.bind_if_condition(elif.condition()).await;
            let arm = self.bind_if_arm(elif.arm()).await;
            if let (Some(condition), Some(arm)) = (condition, arm) {
                conditional_arms.push(ConditionalArm::new(condition, arm));
            }
        }

        let else_arm = if let Some(else_syntax) = syn.else_arm() {
            self.bind_if_arm(else_syntax.arm()).await
        } else {
            None
        };

        // If somehow, we don't have any conditional arms or the presence of an
        // else arm doesn't match the syntax, then we have a malformed
        // if-else expression. In that case, we want to return an error
        // expression.
        if conditional_arms.is_empty() || syn.else_arm().is_some() != else_arm.is_some() {
            let mut children = Vec::new();
            for conditional_arm in conditional_arms {
                children.push(conditional_arm.condition().into());
                children.extend(conditional_arm.into_arm().into_errored_children());
            }
            if let Some(else_arm) = else_arm {
                children.extend(else_arm.into_arm().into_errored_children());
            }

            return self.push_error_expression_with_children(syn.span(), children);
        }

        let if_else = IfElse::new(conditional_arms, else_arm);
        let ty = self.type_if_else(&if_else).await;

        self.insert_expression(if_else, syn.span(), ty)
    }
}

impl TAstBuilder {
    /// Returns the type of `if_else`, constraining to it each arm that does
    /// not diverge.
    async fn type_if_else(&mut self, if_else: &IfElse) -> Interned<Ty> {
        let mut converging = Vec::new();
        for (arm, span) in if_else.spanned_arms() {
            if !self.arm_diverges(arm).await {
                converging.push((arm, span));
            }
        }

        // An omitted else supplies an implicit unit path, making the complete
        // expression unit and requiring every explicit arm to agree.
        let ty = if if_else.else_arm().is_none() {
            Ty::new_unit(self.engine())
        } else if converging.is_empty() {
            Ty::new_never(self.engine())
        } else {
            self.new_type_inference()
        };
        for (arm, span) in converging {
            self.push_if_arm_constraint(&ty, arm, span).await;
        }

        ty
    }

    async fn bind_if_condition(
        &mut self,
        condition: Option<IfElseCondition>,
    ) -> Option<TypedExprID> {
        let expression = condition.and_then(|condition| condition.expression())?;
        let expression = Box::pin(self.bind(expression)).await;

        let bool_ty = Ty::new_primitive(Primitive::Bool, self.engine());
        self.push_if_condition_constraint(&bool_ty, expression).await;

        Some(expression)
    }

    async fn bind_if_arm(&mut self, arm: Option<ArmSyntax>) -> Option<ArmWithSpan> {
        let arm = arm?;
        let span = arm.span();
        match arm {
            ArmSyntax::Expression(expression_arm) => {
                let expression = expression_arm.expression()?;
                Some(ArmWithSpan::new_expression(Box::pin(self.bind(expression)).await, span))
            }
            ArmSyntax::Block(block) => {
                self.enter_statement_block(StatementBlockKind::Plain, block.span());
                for statement in block.statements().filter_map(rayc_syntax::Passable::into_option) {
                    Box::pin(self.bind_statement(&statement)).await;
                }
                Some(ArmWithSpan::new_block(self.exit_statement_block(), span))
            }
        }
    }

    async fn push_if_arm_constraint(
        &mut self,
        expected_ty: &Interned<Ty>,
        arm: &Arm,
        span: RelativeSpan,
    ) {
        match arm {
            Arm::Expression(expression) => {
                self.push_if_branch_constraint(expected_ty, *expression).await;
            }
            Arm::Block(_) => {
                self.push_if_unit_branch_constraint(expected_ty, span).await;
            }
        }
    }
}
