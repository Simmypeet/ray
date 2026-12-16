use std::collections::HashMap;

use rayc_ir::{
    address::{Address, Local},
    ir_expr::{IRExpr, IRExprKind, load::Load, ref_of::RefOf},
};
use rayc_typed_ast::name_binding::{
    BindingMode, NameBindingGroupID, NameBindingID, PatternProjection,
};

use crate::{builder::Builder, context::LoweringContext};

#[derive(Default)]
pub(super) struct NameBindingMapping {
    variable_ids_by_name_binding_id: HashMap<NameBindingID, Local>,
}

impl Builder {
    pub(super) fn local_name_binding_to_address(&self, name_binding_id: NameBindingID) -> Address {
        let local = self.building_function.name_binding_mapping.variable_ids_by_name_binding_id
            [&name_binding_id];

        Address::new_root(local.into(), &self.engine)
    }

    pub(crate) fn register_name_binding_group(
        &mut self,
        context: &LoweringContext<'_>,
        name_binding_group_id: NameBindingGroupID,
    ) {
        let name_binding_group = context.get_name_binding_group(name_binding_group_id);

        for name_binding_id in name_binding_group.name_bindings_in_order() {
            let name_binding = context.get_name_binding(name_binding_id);
            let local = self.local_source_to_local(name_binding.pattern_binding().scrutinee());

            if name_binding.pattern_binding().is_canonical() {
                self.building_function
                    .name_binding_mapping
                    .variable_ids_by_name_binding_id
                    .insert(name_binding_id, local);
            } else {
                let projections = name_binding.pattern_binding().projections();
                let span = *name_binding.span();
                let ty = name_binding.ty().clone();

                // TODO: project into variant payloads; only a rejected
                // irrefutable pattern binds through one for now
                let expr = if projections.iter().copied().any(PatternProjection::is_variant_payload)
                {
                    IRExpr::new_error(span, ty)
                } else {
                    let address = Address::from_local_and_pattern_projections(
                        local,
                        projections,
                        &self.engine,
                    );
                    let expr = match name_binding.pattern_binding().binding_mode() {
                        BindingMode::Value => IRExprKind::Load(Load::new(address)),
                        BindingMode::Reference(_) => IRExprKind::RefOf(RefOf::new(address)),
                    };
                    IRExpr::new(expr, span, ty)
                };
                let expr_id = self.emit_expression(expr);

                let new_variable =
                    self.create_variable_in_scope(name_binding.ty().clone(), *name_binding.span());
                self.emit_store(
                    Address::new_variable(new_variable, &self.engine),
                    expr_id,
                    *name_binding.span(),
                );
                self.building_function
                    .name_binding_mapping
                    .variable_ids_by_name_binding_id
                    .insert(name_binding_id, Local::Variable(new_variable));
            }
        }
    }
}
