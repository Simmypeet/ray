use rayc_arena::ID;
use rayc_hash::FxHashMap;
use rayc_ir::{
    address::Address,
    cfg::{Block, BlockID, Terminator, VariantSwitch},
    scope::ScopeID,
};
use rayc_lexical::tree::RelativeSpan;
use rayc_typed_ast::typed_expr::r#match::{DecisionTree, Match, MatchArm};

use crate::{
    builder::{Builder, function_build_state::scope_tracker::ScopeKind},
    context::LoweringContext,
    expression::{Lower, LoweredExpression, TypedExprWithID},
};

/// The place a match tests, with its source.
#[derive(Clone, Copy)]
struct Scrutinee<'a> {
    address: &'a Address,
    span: RelativeSpan,
}

impl<'a> Lower<TypedExprWithID<&'a Match>> for Builder {
    async fn lower(
        &mut self,
        context: &LoweringContext<'_>,
        expression: TypedExprWithID<&'a Match>,
    ) -> LoweredExpression {
        let scrutinee = expression.node().scrutinee();
        let address = self.lower_to_address_or_temporary2(context, scrutinee).await;
        self.register_match_scrutinee(scrutinee, address.clone());

        let span = context.span_of_expression(expression.id());
        let ty = context.type_of_expression(expression.id()).clone();
        let (merge_block, merged) = self.create_block_with_param(span, ty);
        let arm_entries = self.lower_arms(context, merge_block, expression).await;

        // connect the decision tree to the lowered arms
        let scrutinee =
            Scrutinee { address: &address, span: context.span_of_expression(scrutinee) };
        self.lower_decision_tree(
            context,
            scrutinee,
            &arm_entries,
            expression.node().decision_tree(),
        )
        .await;

        self.select_block(merge_block);
        LoweredExpression::RValue(merged)
    }
}

impl Builder {
    async fn lower_arms(
        &mut self,
        context: &LoweringContext<'_>,
        merge_block: ID<Block>,
        expression: TypedExprWithID<&Match>,
    ) -> FxHashMap<ID<MatchArm>, BlockID> {
        let mut arm_entries = FxHashMap::default();

        // a scope branch needs at least one scope
        let arm_count = expression.node().match_arms_in_order().len();
        if arm_count == 0 {
            return arm_entries;
        }

        let mut scopes = self.create_scope_branch(arm_count).into_iter();

        for (arm_id, arm) in expression.node().match_arms_in_order() {
            let entry =
                self.lower_match_arm(context, arm, scopes.next().unwrap(), merge_block).await;
            arm_entries.insert(arm_id, entry);
        }

        arm_entries
    }

    async fn lower_match_arm(
        &mut self,
        context: &LoweringContext<'_>,
        arm: &MatchArm,
        scope_id: ScopeID,
        merge_block: BlockID,
    ) -> BlockID {
        let (entry, ()) = self
            .in_new_block(async move |builder| {
                let value = builder
                    .in_existing_scope(scope_id, ScopeKind::Lexical, async move |builder| {
                        builder.register_name_binding_group(context, arm.name_binding_group_id());
                        builder.lower_arm(context, arm.arm(), arm.span()).await
                    })
                    .await;

                builder.jump_with(merge_block, value);
            })
            .await;

        entry
    }

    async fn lower_decision_tree(
        &mut self,
        context: &LoweringContext<'_>,
        scrutinee: Scrutinee<'_>,
        arm_entries: &FxHashMap<ID<MatchArm>, BlockID>,
        decision_tree: &DecisionTree,
    ) {
        match decision_tree {
            DecisionTree::Leaf(id) => {
                self.jump_to(arm_entries[id]);
            }

            DecisionTree::VariantSwitch(variant_switch) => {
                let mut cases = FxHashMap::default();

                for (variant_id, inner_decision) in variant_switch.cases() {
                    let (id, ()) = self
                        .in_new_block(async move |builder| {
                            Box::pin(builder.lower_decision_tree(
                                context,
                                scrutinee,
                                arm_entries,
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
                                scrutinee,
                                arm_entries,
                                otherwise,
                            ))
                            .await;
                        })
                        .await;

                    Some(id)
                } else {
                    None
                };

                let test_place = scrutinee
                    .address
                    .extend_with_pattern_projections(variant_switch.projections(), self.engine());

                self.terminate(Terminator::VariantSwitch(VariantSwitch::new(
                    test_place,
                    cases,
                    otherwise,
                    scrutinee.span,
                )));
            }

            DecisionTree::Missing | DecisionTree::Uninhabited => {
                self.terminate(Terminator::Unreachable);
            }
        }
    }
}
