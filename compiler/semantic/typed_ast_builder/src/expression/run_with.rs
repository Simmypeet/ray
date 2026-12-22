use std::{collections::hash_map::Entry, ops::Not, pin::Pin};

use qbice::storage::intern::Interned;
use rayc_hash::FxHashMap;
use rayc_lexical::tree::RelativeSpan;
use rayc_semantic_element::parameter::get_parameter_map;
use rayc_source_file::SourceElement;
use rayc_symbol::{
    GlobalSymbolID, SymbolID,
    linear_effect::get_effect_linearity,
    member::{Member, get_members},
};
use rayc_syntax::{Passable, expression::RunWith as RunWithSyntax};
use rayc_target::TargetID;
use rayc_type::{
    signature::get_return_type,
    subst::Substitutable,
    ty::{Ty, effect_row::EffectLabel},
};
use rayc_typed_ast::{
    name_binding::Source,
    typed_expr::{TypedExprID, errored::Errored, run_with::RunWith},
    typed_function::TypedFunctionID,
    typed_operation_handler::TypedOperationHandlerParameter,
};

use crate::{
    diagnostic::{
        Diagnostic, DuplicateEffectOperationHandler, ExtraneousEffectOperationHandler,
        MismatchedEffectOperationHandlerParameterCount, MissingEffectOperationHandler,
    },
    tast_builder::{Position, TAstBuilder},
};

impl TAstBuilder {
    pub(crate) async fn bind_run_with(
        &mut self,
        syn: RunWithSyntax,
        position: Position,
    ) -> TypedExprID {
        let unit = Ty::new_unit(self.engine());
        let Some(effect) = syn.effect() else {
            return self.insert_expression(Errored::new_empty(), syn.span(), unit);
        };
        // Erased: the resolution's future overflows the `Send` check here.
        // This is Rust compiler's fault!!!
        let resolution: Pin<Box<dyn Future<Output = _> + Send + '_>> =
            Box::pin(self.resolve_effect_path(&effect));
        let Ok(effect) = resolution.await else {
            return self.insert_expression(Errored::new_empty(), syn.span(), unit);
        };

        let effect_id = effect.symbol_id();
        let effect_label = self.engine().intern(EffectLabel::new(effect_id, effect.args().clone()));

        let effect_substitution = effect.substitution(self.engine()).await;

        let operation_handlers =
            self.bind_operation_handlers(&syn, effect_id, &effect_substitution).await;

        let (body_function, return_type) = self.build_run_with_body(&syn, position).await;

        let residual_effect = self.compose_run_with_effect(
            body_function,
            operation_handlers.values().copied(),
            effect_label,
            syn.span(),
        );

        let run_with = RunWith::new(
            effect_id,
            effect_substitution,
            body_function,
            operation_handlers,
            residual_effect,
        );

        self.insert_expression(run_with, syn.span(), return_type)
    }

    fn report_missing_effect_operation_handler(
        &mut self,
        operations: &Member,
        target_id: TargetID,
        built: &FxHashMap<SymbolID, RelativeSpan>,
        syn: &RunWithSyntax,
    ) {
        let missing_operations = operations
            .namable_members()
            .filter_map(|x| built.contains_key(&x).not().then_some(target_id.make_global(x)))
            .collect::<Vec<_>>();

        if !missing_operations.is_empty() {
            self.push_diagnostic(Diagnostic::MissingEffectOperationHandler(
                MissingEffectOperationHandler::builder()
                    .operations(missing_operations)
                    .span(syn.effect().map_or_else(|| syn.span(), |effect| effect.span()))
                    .build(),
            ));
        }
    }

    async fn build_run_with_body(
        &mut self,
        syn: &RunWithSyntax,
        position: Position,
    ) -> (TypedFunctionID, Interned<Ty>) {
        let (body_function, return_type) =
            self.start_thunk(syn.block().map_or_else(|| syn.span(), |body| body.span()));
        let mut has_explicit_return = false;

        // TODO: determining return type like this is quite fragile, we should
        // probably have a more robust way
        if let Some(body) = syn.block() {
            has_explicit_return =
                body.statements().filter_map(Passable::into_option).any(|statement| {
                    matches!(
                        statement,
                        rayc_syntax::statement::Statement::Expression(
                            rayc_syntax::expression::Expression::Return(_)
                        )
                    )
                });
            has_explicit_return |= Box::pin(self.bind_function_body(&body, position)).await;
        }

        if !has_explicit_return {
            self.push_unit_return_type_constraint(
                syn.block().map_or_else(|| syn.span(), |body| body.span()),
            )
            .await;
        }

        self.finish_thunk();

        (body_function, return_type)
    }

    async fn bind_operation_handlers(
        &mut self,
        syntax: &RunWithSyntax,
        effect: GlobalSymbolID,
        substitution: &rayc_type::subst::Subst,
    ) -> FxHashMap<SymbolID, TypedFunctionID> {
        let mut seen = FxHashMap::default();
        let mut functions = FxHashMap::default();
        let operations = self.engine().get_members(effect).await;
        let is_linear = self.engine().get_effect_linearity(effect).await;

        // A `run ... with` without a handler block still misses every
        // operation, so it falls through to the report below.
        let handler_body = syntax.handler_body();
        let handlers =
            handler_body.iter().flat_map(rayc_syntax::expression::HandlerBody::operations);

        for handler in handlers {
            let Some(name) = handler.name() else { continue };

            // first retrieve the operation symbol ID from the name.
            let Some(operation) = operations.get_by_name(&name.kind) else {
                // oof, non-existent operation handler, report diagnostic and
                // continue
                self.push_diagnostic(Diagnostic::ExtraneousEffectOperationHandler(
                    ExtraneousEffectOperationHandler::builder()
                        .effect(effect)
                        .name(name.kind.0)
                        .span(name.span)
                        .build(),
                ));
                continue;
            };

            // if handler for this operation is already seen, report diagnostic
            // and continue
            match seen.entry(operation) {
                Entry::Vacant(vacant_entry) => {
                    vacant_entry.insert(name.span());
                }
                Entry::Occupied(occupied_entry) => {
                    self.push_diagnostic(Diagnostic::DuplicateEffectOperationHandler(
                        DuplicateEffectOperationHandler::builder()
                            .name(name.kind.0)
                            .original_span(*occupied_entry.get())
                            .duplicate_span(name.span)
                            .build(),
                    ));
                    continue;
                }
            }

            let operation_id = effect.target_id.make_global(operation);
            if let Some(function) =
                self.bind_operation_handler(operation_id, handler, substitution).await
            {
                if is_linear {
                    self.push_handler_linearity_constraint(function, operation_id, name.span).await;
                }
                assert!(functions.insert(operation, function).is_none());
            }
        }

        // report missing operation handlers before returning the functions
        self.report_missing_effect_operation_handler(&operations, effect.target_id, &seen, syntax);

        functions
    }

    async fn bind_operation_handler(
        &mut self,
        operation: GlobalSymbolID,
        handler: rayc_syntax::expression::HandlerOperation,
        substitution: &rayc_type::subst::Subst,
    ) -> Option<TypedFunctionID> {
        let parameters = self.engine().get_parameter_map(operation).await;
        let parameter_patterns = handler
            .parameter_list()
            .map_or_else(Vec::new, |parameters| parameters.parameters().collect());

        if parameters.len() != parameter_patterns.len() {
            self.push_diagnostic(Diagnostic::MismatchedEffectOperationHandlerParameterCount(
                MismatchedEffectOperationHandlerParameterCount::builder()
                    .operation(operation)
                    .expected(parameters.len())
                    .found(parameter_patterns.len())
                    .span(
                        handler
                            .parameter_list()
                            .map_or_else(|| handler.span(), |parameters| parameters.span()),
                    )
                    .build(),
            ));
            return None;
        }

        let declared_return_type = self.engine().get_return_type(operation).await;
        let declared_position = Position::of_body_returning(&declared_return_type);
        let return_type =
            declared_return_type.apply_subst_or_clone(substitution, self.engine()).await;
        let function_id = self.start_operation_handler(
            operation,
            return_type,
            handler.span(),
            handler.block().map_or_else(|| handler.span(), |body| body.span()),
        );
        self.bind_operation_handler_parameters(
            parameters.iter().map(|(_, parameter)| parameter.ty()),
            parameter_patterns,
            substitution,
        )
        .await;
        if let Some(body) = handler.block() {
            Box::pin(self.bind_function_body(&body, declared_position)).await;
        }
        self.finish_operation_handler();

        Some(function_id)
    }

    async fn bind_operation_handler_parameters<'a>(
        &mut self,
        parameter_types: impl Iterator<Item = &'a qbice::storage::intern::Interned<Ty>>,
        parameter_patterns: Vec<rayc_syntax::pattern::Pattern>,
        substitution: &rayc_type::subst::Subst,
    ) {
        let parameter_name_binding_group = self.parameter_name_binding_group();
        for (parameter_type, parameter_pattern) in parameter_types.zip(parameter_patterns) {
            let parameter_type =
                parameter_type.apply_subst_or_clone(substitution, self.engine()).await;
            let parameter_id =
                self.insert_operation_handler_parameter(TypedOperationHandlerParameter::new(
                    parameter_type.clone(),
                    parameter_pattern.span(),
                ));
            self.insert_name_binding_to_group_from_irrefutable_pattern(
                parameter_name_binding_group,
                &parameter_pattern,
                &parameter_type,
                Source::OperationHandlerParameter(parameter_id),
                parameter_pattern.span(),
            )
            .await;
        }
    }
}
