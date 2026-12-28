use rayc_lexical::tree::RelativeSpan;
use rayc_source_file::SourceElement;
use rayc_syntax::{
    expression::{Closure as ClosureSyntax, Expression},
    pattern::Pattern,
};
use rayc_type::{
    poly_var::get_enclosing_poly_var_maps,
    ty::{Ty, application::Closure},
};
use rayc_typed_ast::{
    name_binding::Source,
    typed_closure::TypedClosureParameter,
    typed_expr::{TypedExprID, TypedExprKind, closure::Closure as TypedClosure, r#return::Return},
};

use crate::{bind::Bind, tast_builder::TAstBuilder};

impl Bind<ClosureSyntax> for TAstBuilder {
    async fn bind(&mut self, syn: ClosureSyntax) -> TypedExprID {
        let parameters =
            syn.parameter_list().map(|list| list.parameters().collect()).unwrap_or_default();
        self.bind_closure(parameters, syn.body(), syn.span()).await
    }
}

impl TAstBuilder {
    async fn bind_closure(
        &mut self,
        parameters: Vec<Pattern>,
        body: Option<Expression>,
        span: RelativeSpan,
    ) -> TypedExprID {
        // the parameters are visible in the body
        let (function_id, return_type) =
            self.start_closure(span, body.as_ref().map_or(span, SourceElement::span));

        let parameter_name_binding_group = self.parameter_name_binding_group();
        let mut parameter_types = Vec::new();

        for parameter_pattern in parameters {
            let ty = self.new_type_inference();
            let parameter_id = self.insert_closure_parameter(TypedClosureParameter::new(
                ty.clone(),
                parameter_pattern.span(),
            ));

            self.insert_name_binding_to_group_from_irrefutable_pattern(
                parameter_name_binding_group,
                &parameter_pattern,
                &ty,
                Source::ClosureParameter(parameter_id),
                parameter_pattern.span(),
            )
            .await;
            parameter_types.push(ty);
        }

        let body = if let Some(body) = body {
            Box::pin(self.bind(body)).await
        } else {
            self.push_error_expression(span)
        };
        self.push_return_type_constraint(body).await;
        let ret = self.insert_expression(
            Return::new_with_value(body),
            self.span_of_expression(body),
            Ty::new_never(self.engine()),
        );
        let statement = self.expression_statement(ret).await;
        self.set_body(vec![statement]);

        let effect_row = self.finish_closure();
        let (kind, ty) = {
            // The capture pass resolves this placeholder once all nested bodies
            // exist.
            let captures = self.defer_closure_captures(function_id, span);
            let closure_id = self.register_closure(function_id);
            let owner_id = self.current_def_id();
            let poly_vars = self.engine().get_enclosing_poly_var_maps(owner_id).await;
            (
                TypedExprKind::Closure(TypedClosure::new(function_id)),
                Ty::new_closure(
                    Closure::new(owner_id, closure_id, poly_vars.all_poly_var_len()),
                    poly_vars.identity_args(self.engine()),
                    parameter_types,
                    return_type,
                    effect_row,
                    captures,
                    self.engine(),
                ),
            )
        };
        self.insert_expression(kind, span, ty)
    }
}
