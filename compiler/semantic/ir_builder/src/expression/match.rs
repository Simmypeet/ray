use rayc_arena::ID;
use rayc_hash::FxHashMap;
use rayc_ir::{
    address::Address,
    cfg::{Block, BlockID, Terminator, VariantSwitch},
    ir_expr::{IRExpr, IRExprID, IRExprKind, phi::Phi},
    scope::ScopeID,
};
use rayc_typed_ast::typed_expr::r#match::{DecisionTree, Match, MatchArm};

use crate::{
    builder::{Builder, function_build_state::scope_tracker::ScopeKind},
    context::LoweringContext,
    expression::{Lower, LoweredExpression, TypedExprWithID},
};

struct LoweredArm {
    block: ID<Block>,
    expression: Option<IRExprID>,
}

// TODO: lower the decision tree; an error expression stands in until then.
impl<'a> Lower<TypedExprWithID<&'a Match>> for Builder {
    async fn lower(
        &mut self,
        context: &LoweringContext<'_>,
        expression: TypedExprWithID<&'a Match>,
    ) -> LoweredExpression {
        let address = self.lower_to_address_or_temporary2(context, expression.id()).await;
        self.register_match_scrutinee(expression.id(), address.clone());

        let merge_block = self.create_block();
        let lowered_arms = self.lower_arms(context, merge_block, expression).await;

        // connect the decision tree to the lowered arms
        self.lower_decision_tree(
            context,
            &address,
            &lowered_arms,
            expression.node().decision_tree(),
        )
        .await;

        self.select_block(merge_block);
        let mut phi = FxHashMap::default();

        for (_, lowered_arm) in lowered_arms {
            if let Some(expression) = lowered_arm.expression {
                phi.insert(lowered_arm.block, expression);
            }
        }

        let span = context.span_of_expression(expression.id());

        if phi.is_empty() {
            LoweredExpression::RValue(self.diverge(
                Terminator::Unreachable,
                span,
                context.type_of_expression(expression.id()).clone(),
            ))
        } else {
            LoweredExpression::RValue(self.emit_expression(IRExpr::new(
                IRExprKind::Phi(Phi::new(phi)),
                span,
                context.type_of_expression(expression.id()).clone(),
            )))
        }
    }
}

impl Builder {
    async fn lower_arms(
        &mut self,
        context: &LoweringContext<'_>,
        merge_block: ID<Block>,
        expression: TypedExprWithID<&Match>,
    ) -> FxHashMap<ID<MatchArm>, LoweredArm> {
        let mut scopes =
            self.create_scope_branch(expression.node().match_arms_in_order().len()).into_iter();
        let mut lowered_arms = FxHashMap::default();

        for (arm_id, arm) in expression.node().match_arms_in_order() {
            let (block, expression) =
                self.lower_match_arm(context, arm, scopes.next().unwrap(), merge_block).await;
            lowered_arms.insert(arm_id, LoweredArm { block, expression });
        }

        lowered_arms
    }

    async fn lower_match_arm(
        &mut self,
        context: &LoweringContext<'_>,
        arm: &MatchArm,
        scope_id: ScopeID,
        merge_block: BlockID,
    ) -> (BlockID, Option<IRExprID>) {
        self.in_new_block_and_existing_scope(scope_id, ScopeKind::Lexical, async move |builder| {
            builder.register_name_binding_group(context, arm.name_binding_group_id());
            let result = builder.lower_arm(context, arm.arm(), arm.span()).await;
            if result.is_some() {
                builder.jump_to(merge_block);
            }
            result
        })
        .await
    }

    async fn lower_decision_tree(
        &mut self,
        context: &LoweringContext<'_>,
        scrutinee_place: &Address,
        lowered_arms: &FxHashMap<ID<MatchArm>, LoweredArm>,
        decision_tree: &DecisionTree,
    ) {
        match decision_tree {
            DecisionTree::Leaf(id) => {
                self.jump_to(lowered_arms[id].block);
            }

            DecisionTree::VariantSwitch(variant_switch) => {
                let mut cases = FxHashMap::default();

                for (variant_id, inner_decision) in variant_switch.cases() {
                    let (id, ()) = self
                        .in_new_block(async move |builder| {
                            Box::pin(builder.lower_decision_tree(
                                context,
                                scrutinee_place,
                                lowered_arms,
                                inner_decision,
                            ))
                            .await;
                        })
                        .await;
                    cases.insert(variant_id, id);
                }

                let otherwise = if let Some(otherwise) = variant_switch.otherwise() {
                    let (id, ()) = self
                        .in_new_block(async move |builder| {
                            Box::pin(builder.lower_decision_tree(
                                context,
                                scrutinee_place,
                                lowered_arms,
                                otherwise,
                            ))
                            .await;
                        })
                        .await;

                    Some(id)
                } else {
                    None
                };

                let test_place = scrutinee_place
                    .extend_with_pattern_projections(variant_switch.projections(), self.engine());

                self.terminate(Terminator::VariantSwitch(VariantSwitch::new(
                    test_place, cases, otherwise,
                )));
            }

            DecisionTree::Missing => {
                self.terminate(Terminator::Unreachable);
            }
        }
    }
}
