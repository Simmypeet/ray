use rayc_qbice::TrackedEngine;
use rayc_source_file::SourceElement;
use rayc_symbol::GlobalSymbolID;
use rayc_syntax::def::ParameterEntry;
use rayc_type::{signature::get_return_type, ty::Mutability};
use rayc_typed_ast::name_binding::{NameBinding, PatternBinding, Source};

use crate::tast_builder::{Position, TAstBuilder};

impl TAstBuilder {
    #[must_use]
    pub async fn build(engine: &TrackedEngine, def_id: GlobalSymbolID) -> Self {
        let mut builder = Self::new(engine.clone(), def_id).await;

        builder.build_parameter_pattern().await;
        builder.build_body().await;

        builder
    }

    async fn build_parameter_pattern(&mut self) {
        let parameter_name_binding_group = self.parameter_name_binding_group();
        let parameter_map = self.parameter_map_of_current_function().await;

        if let Some(parameter_syn) = self.parameter_list_syntax_of_current_function().await {
            for ((param_id, parameter), syn) in
                parameter_map.iter().zip(parameter_syn.value_parameters())
            {
                let source = Source::Parameter(param_id);
                match syn {
                    ParameterEntry::Parameter(syn) => {
                        let Some(pat) = syn.pattern() else {
                            continue;
                        };
                        self.insert_name_binding_to_group_from_irrefutable_pattern(
                            parameter_name_binding_group,
                            &pat,
                            parameter.ty(),
                            source,
                            syn.r#type().map_or_else(|| pat.span(), |x| x.span()),
                        )
                        .await;
                    }
                    ParameterEntry::SelfParameter(syn) => {
                        let Some(name) = syn.self_name() else { continue };
                        let name_binding = NameBinding::builder()
                            .ty(parameter.ty().clone())
                            .span(name.span())
                            .name(name.kind.0)
                            .pattern_binding(PatternBinding::new_canonical(source))
                            .mutability(Mutability::Immutable)
                            .declared_in(self.current_typed_function_id())
                            .build();

                        self.insert_name_binding_to_group(
                            parameter_name_binding_group,
                            name_binding,
                        );
                    }
                    ParameterEntry::Ellipsis(_) => {}
                }
            }
        }
    }

    async fn build_body(&mut self) {
        let Some(body_syn) = self.def_body_syntax_of_current_function().await else {
            return;
        };
        let return_type = self.engine().get_return_type(self.current_def_id()).await;
        self.bind_function_body(&body_syn, Position::of_body_returning(&return_type)).await;
    }
}
