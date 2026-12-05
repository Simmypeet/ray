use derive_more::From;
use qbice::{Decode, Encode, Identifiable, StableHash, storage::intern::Interned};
use rayc_diagnostic::{ByteIndex, Codable, Explain, Explanation, Highlight, Report};
use rayc_lexical::tree::RelativeSpan;
use rayc_qbice::TrackedEngine;
use rayc_resolution::{environment::Environment, resolver::Resolver};
use rayc_semantic_element::struct_body::{Field, Key, StructBody};
use rayc_source_file::SourceElement;
use rayc_symbol::{
    accessibility::Accessibility, parent::get_closest_module_id, source_map::to_absolute_span,
    syntax::get_struct_body_syntax,
};
use rayc_syntax::{Passable, access_modifier::AccessModifier};
use rayc_type::{poly_var::get_enclosing_poly_var_maps, ty::Ty};

use crate::{
    build::{Build, Output},
    register_build,
};

#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    StableHash,
    Encode,
    Decode,
    Identifiable,
    Codable,
)]
pub struct DuplicateField {
    name: Interned<str>,
    original_span: RelativeSpan,
    duplicate_span: RelativeSpan,
}

impl Explain for DuplicateField {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        Explanation::builder()
            .message(format!("duplicate struct field `{}`", &*self.name))
            .primary_highlight(
                Highlight::builder()
                    .span(engine.to_absolute_span(&self.duplicate_span).await)
                    .message("this field is duplicated")
                    .build(),
            )
            .related(vec![
                Highlight::builder()
                    .span(engine.to_absolute_span(&self.original_span).await)
                    .message("the original field is here")
                    .build(),
            ])
            .build()
    }
}

#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    StableHash,
    Encode,
    Decode,
    Identifiable,
    From,
    Report,
)]
pub enum Diagnostic {
    Resolution(rayc_resolution::Diagnostic),
    DuplicateField(DuplicateField),
}

impl Build for Key {
    type Diagnostic = Diagnostic;

    async fn execute(engine: &TrackedEngine, &Self { symbol_id }: &Self) -> Output<Self> {
        let syntax = engine.get_struct_body_syntax(symbol_id).await;
        let poly_vars = engine.get_enclosing_poly_var_maps(symbol_id).await;
        let mut diagnostics = Vec::<Diagnostic>::new();
        let mut obligations = Vec::new();
        let env = Environment::builder()
            .engine(engine)
            .poly_var_stack(&poly_vars)
            .site(symbol_id)
            .build();
        let mut resolver = Resolver::builder()
            .handler(&mut diagnostics)
            .obligation_handler(&mut obligations)
            .build();
        let mut body = StructBody::new();

        // Like in Rust, a field without an access modifier is accessible only
        // within the module declaring its struct.
        let module_id =
            symbol_id.target_id.make_global(engine.get_closest_module_id(symbol_id).await);
        let field_accessibility = |access_modifier: Option<AccessModifier>| match access_modifier {
            Some(AccessModifier::Public(_)) => Accessibility::Public,
            None => Accessibility::Scoped(module_id),
        };

        let mut duplicates = Vec::new();
        if let Some(syntax) = syntax {
            for field_syntax in syntax.fields() {
                // A `pass` stands for no field, as in an empty struct body.
                let Passable::Ast(field_syntax) = field_syntax else {
                    continue;
                };
                let Some(name) = field_syntax.name() else {
                    continue;
                };
                let ty = if let Some(ty) = field_syntax.r#type() {
                    resolver.resolve_type(&env, &ty).await
                } else {
                    Ty::new_star_error(engine)
                };
                let field = Field::builder()
                    .name(name.kind.0.clone())
                    .span(name.span())
                    .ty(ty)
                    .accessibility(field_accessibility(field_syntax.access_modifier()))
                    .build();

                if let Err((duplicate, original_id)) = body.insert(field) {
                    duplicates.push(Diagnostic::DuplicateField(DuplicateField {
                        name: duplicate.name().clone(),
                        original_span: body[original_id].span(),
                        duplicate_span: duplicate.span(),
                    }));
                }
            }
        }

        diagnostics.extend(duplicates);
        Output::new_with(engine.intern(body), diagnostics, obligations, engine)
    }
}

register_build!(Key);
