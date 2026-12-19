use std::collections::hash_map::Entry;

use qbice::storage::intern::Interned;
use rayc_arena::{ID, VecArena};
use rayc_hash::FxHashMap;
use rayc_qbice::TrackedEngine;
use rayc_source_file::SourceElement;
use rayc_symbol::{GlobalSymbolID, member::get_members, parent::get_parent_global};
use rayc_syntax::{
    Passable,
    expression::{Arm as ArmSyntax, Match as MatchSyntax, MatchBody},
    pattern::Pattern as PatternSyn,
};
use rayc_type::ty::Ty;
use rayc_typed_ast::{
    name_binding::{PatternProjection, Source},
    typed_expr::{
        TypedExprID,
        arm::Arm,
        r#match::{Check, CheckKind, DecisionTree, Match, MatchArm, VariantSwitch},
    },
};

use crate::{
    bind::Bind,
    diagnostic::NonExhaustiveMatch,
    tast_builder::{StatementBlockKind, TAstBuilder},
};

#[derive(Clone)]
struct MatchRow {
    arm_id: ID<MatchArm>,
    checks: Vec<Check>,
}

impl Bind<MatchSyntax> for TAstBuilder {
    async fn bind(&mut self, syn: MatchSyntax) -> TypedExprID {
        let arm_syn = syn.body();

        let Some(scrtuinee) = syn.expression() else {
            return self.push_error_expression(syn.span());
        };

        let scrutinee = self.bind(scrtuinee).await;

        let mut arms = VecArena::new();
        let mut match_row = Vec::new();

        for arm_syn in arm_syn.iter().flat_map(MatchBody::arms).filter_map(Passable::into_option) {
            let (Some(pat), Some(arm)) = (arm_syn.pattern(), arm_syn.arm()) else {
                continue;
            };

            let Some((checks, arm)) = self.bind_match_arm(arm, pat, scrutinee).await else {
                continue;
            };

            let arm_id = arms.insert(arm);
            match_row.push(MatchRow { arm_id, checks });
        }

        let tree = if match_row.is_empty() && self.is_uninhabited_enum(scrutinee).await {
            DecisionTree::Uninhabited
        } else {
            build_decision_tree(match_row, self.engine()).await
        };

        if tree.has_missing() {
            self.push_diagnostic(NonExhaustiveMatch::builder().match_span(syn.span()).build());
        }

        let ty = self.type_match_arms(&arms).await;
        self.insert_expression(Match::new(scrutinee, arms, tree), syn.span(), ty)
    }
}

impl TAstBuilder {
    /// Whether the expression is an enum without variants, which needs no arm.
    async fn is_uninhabited_enum(&mut self, expression: TypedExprID) -> bool {
        let ty = self.type_of_expression(expression);
        let ty = self.force_latest_head(&ty).await;

        let Some(enum_view) = ty.as_enum_view() else {
            return false;
        };

        self.engine().get_members(enum_view.symbol_id()).await.namable_members().len() == 0
    }

    async fn type_match_arms(&mut self, arms: &VecArena<MatchArm>) -> Interned<Ty> {
        let mut converging = Vec::new();
        for (_, arm) in arms.iter() {
            if let Some(arm_ty) = self.converging_arm_type(arm.arm()).await {
                converging.push((arm_ty, arm.span()));
            }
        }

        // control never leaves a `match` with no converging arm
        if converging.is_empty() {
            return Ty::new_never(self.engine());
        }

        let ty = self.new_type_inference();
        for (arm_ty, span) in converging {
            self.push_match_arm_constraint(&arm_ty, &ty, span).await;
        }

        ty
    }

    async fn bind_match_arm(
        &mut self,
        arm: ArmSyntax,
        pattern: PatternSyn,
        scrutinee_id: TypedExprID,
    ) -> Option<(Vec<Check>, MatchArm)> {
        let scrutinee_ty = self.type_of_expression(scrutinee_id);
        let scrutinee_span = self.span_of_expression(scrutinee_id);

        match arm {
            ArmSyntax::Expression(expression_arm) => {
                let expression = expression_arm.expression()?;

                self.enter_scope(expression_arm.span(), async move |builder| {
                    let name_binding_group_id =
                        builder.push_new_name_binding_group(expression_arm.span().start);
                    let checks = builder
                        .insert_name_binding_to_group_from_pattern(
                            name_binding_group_id,
                            &pattern,
                            &scrutinee_ty,
                            Source::MatchScrutinee(scrutinee_id),
                            scrutinee_span,
                        )
                        .await;
                    let expr = builder.bind(expression).await;

                    Some((
                        checks,
                        MatchArm::new(
                            Arm::Expression(expr),
                            expression_arm.span(),
                            name_binding_group_id,
                        ),
                    ))
                })
                .await
            }

            ArmSyntax::Block(block) => {
                let (statements, (checks, span, name_binding_group_id)) = self
                    .enter_statement_block2(
                        StatementBlockKind::Plain,
                        block.span(),
                        async |builder| {
                            let name_binding_group_id =
                                builder.push_new_name_binding_group(block.span().start);
                            let checks = builder
                                .insert_name_binding_to_group_from_pattern(
                                    name_binding_group_id,
                                    &pattern,
                                    &scrutinee_ty,
                                    Source::MatchScrutinee(scrutinee_id),
                                    scrutinee_span,
                                )
                                .await;

                            for stmt in block.statements().filter_map(Passable::into_option) {
                                builder.bind_statement(&stmt).await;
                            }

                            (checks, block.span(), name_binding_group_id)
                        },
                    )
                    .await;

                Some((checks, MatchArm::new(Arm::Block(statements), span, name_binding_group_id)))
            }
        }
    }
}

async fn build_decision_tree(rows: Vec<MatchRow>, engine: &TrackedEngine) -> DecisionTree {
    let Some(first) = rows.first() else {
        return DecisionTree::Missing;
    };

    // all checks are processed, we can bind this arm to the decision tree
    if first.checks.is_empty() {
        return DecisionTree::Leaf(first.arm_id);
    }

    // pick the first path to check
    let path = first.checks.first().unwrap();

    match path.kind() {
        CheckKind::Variant(variant_check) => {
            let enum_id = engine.get_parent_global(variant_check.variant_id()).await.unwrap();
            let projections = path.projections().to_vec();
            DecisionTree::VariantSwitch(
                Box::pin(add_variant_case(enum_id, rows, &projections, engine)).await,
            )
        }
    }
}

async fn add_variant_case(
    enum_id: GlobalSymbolID,
    rows: Vec<MatchRow>,
    projections: &[PatternProjection],
    engine: &TrackedEngine,
) -> VariantSwitch {
    let variants = engine.get_members(enum_id).await;
    let mut next_rows_by_variant_id = FxHashMap::<GlobalSymbolID, Vec<MatchRow>>::default();
    let mut default = Vec::new();

    for row in rows {
        // irrefutable pattern, we can just add it to the default case and all
        // other cases
        let Some(idx) = row.checks.iter().position(|x| x.projections() == projections) else {
            default.push(row.clone());

            for existing in next_rows_by_variant_id.values_mut() {
                existing.push(row.clone());
            }

            continue;
        };

        let mut row = row.clone();
        let removed_check = row.checks.remove(idx);
        let CheckKind::Variant(variant_check) = removed_check.kind();

        match next_rows_by_variant_id.entry(variant_check.variant_id()) {
            Entry::Occupied(mut occupied_entry) => occupied_entry.get_mut().push(row),
            Entry::Vacant(vacant_entry) => {
                let mut new = default.clone();
                new.push(row);

                vacant_entry.insert(new);
            }
        }
    }

    // build the cases for each variant
    let mut caases = FxHashMap::default();
    for (variant_id, next_rows) in next_rows_by_variant_id {
        let decision_tree = build_decision_tree(next_rows, engine).await;
        caases.insert(variant_id, decision_tree);
    }

    let all_covered = variants.namable_members().len() == caases.len();
    if all_covered {
        VariantSwitch::new(
            projections.to_vec(),
            caases,
            None, // no default case since all variants are covered
        )
    } else {
        VariantSwitch::new(
            projections.to_vec(),
            caases,
            // default cases for uncovered variants. if `default` is empty, then
            // this will be non-exhaustive match error
            Some(Box::new(build_decision_tree(default, engine).await)),
        )
    }
}
