use std::path::Path;

use qbice::storage::intern::Interned;
use rayc_qbice::TrackedEngine;
use rayc_source_file::SourceElement;
use rayc_symbol::{
    GlobalSymbolID,
    accessibility::{Accessibility, DeclaredAccessibility},
    symbol_kind::SymbolKind,
};
use rayc_syntax::{
    Passable,
    access_modifier::AccessModifier,
    attribute::Attribute,
    def::{Def, DefSignature, ParameterEntry, ParameterList},
    effect::{Effect, OperationSignature},
    r#enum::{Enum, Variant},
    extern_def::ExternDef,
    implementation::Implementation,
    instance::{Instance, InstanceAssociatedType, InstanceMember},
    marker::{Marker, MarkerImplementation},
    module::{Module, ModuleMember},
    r#struct::Struct,
    r#trait::{Trait, TraitAssociatedType, TraitMember},
    r#type::Type,
};

use crate::{
    diagnostic::{
        Diagnostic, InvalidAccessModifier, InvalidAccessModifierKind, InvalidAttribute,
        InvalidAttributeKind, InvalidDefDeclaration, InvalidDefDeclarationKind,
        InvalidEffectOperationDeclaration,
    },
    table::{Infos, MemberBuilder, Table, TableKey},
};

impl MemberBuilder {
    /// Returns the declared accessibility of a member declared with the
    /// given access modifier.
    const fn declared_accessibility(
        &self,
        access_modifier: Option<&AccessModifier>,
    ) -> DeclaredAccessibility {
        DeclaredAccessibility::Declared(self.accessibility(access_modifier))
    }
}

impl Table {
    /// Reports a `self` parameter that is not first, and a shorthand `self`
    /// parameter outside a method of an `impl`.
    fn report_self_parameters(&mut self, parameters: Option<&ParameterList>, in_impl: bool) {
        for (index, entry) in parameters.into_iter().flat_map(ParameterList::entries).enumerate() {
            let kind = if entry.as_self_parameter().is_some() && !in_impl {
                InvalidDefDeclarationKind::MisplacedSelfShorthand
            } else if index > 0 && entry.binds_self() {
                InvalidDefDeclarationKind::SelfNotFirst
            } else {
                continue;
            };
            self.push_diagnostic(Diagnostic::InvalidDefDeclaration(InvalidDefDeclaration::new(
                kind,
                entry.span(),
            )));
        }
    }

    /// Reports the access modifier written on an instance member, which has
    /// the accessibility of the trait member it implements instead.
    fn report_instance_member_access_modifier(&mut self, access_modifier: Option<&AccessModifier>) {
        if let Some(access_modifier) = access_modifier {
            self.push_diagnostic(Diagnostic::InvalidAccessModifier(InvalidAccessModifier::new(
                InvalidAccessModifierKind::InstanceMember,
                access_modifier.span(),
            )));
        }
    }

    async fn register_struct(
        &mut self,
        member_builder: &mut MemberBuilder,
        r#struct: Struct,
        engine: &TrackedEngine,
    ) {
        let Some(ident) = r#struct.name() else {
            return;
        };

        let linear = self.register_linear_attributes(r#struct.attributes());

        self.insert_symbol(
            member_builder,
            Infos::builder()
                .symbol_kind(SymbolKind::Struct)
                .definition_span(r#struct.span())
                .accessibility(
                    member_builder.declared_accessibility(r#struct.access_modifier().as_ref()),
                )
                .name(ident.kind.0.clone())
                .span(ident.span)
                .type_parameters(r#struct.type_parameters())
                .given_parameter_list(r#struct.given_parameter_list())
                .where_clause(r#struct.where_clause())
                .struct_body(r#struct.body())
                .linear_type(linear)
                .build(),
            engine,
        )
        .await;
    }

    async fn register_enum(
        &mut self,
        member_builder: &mut MemberBuilder,
        r#enum: Enum,
        engine: &TrackedEngine,
    ) {
        let Some(signature) = r#enum.signature() else {
            return;
        };
        let Some(ident) = signature.name() else {
            return;
        };

        let linear = self.register_linear_attributes(r#enum.attributes());
        let name = ident.kind.0.clone();
        let accessibility =
            member_builder.declared_accessibility(r#enum.access_modifier().as_ref());
        let enum_id = self
            .insert_symbol(
                member_builder,
                Infos::builder()
                    .symbol_kind(SymbolKind::Enum)
                    .definition_span(r#enum.span())
                    .accessibility(accessibility)
                    .name(name.clone())
                    .span(ident.span)
                    .type_parameters(signature.type_parameters())
                    .given_parameter_list(signature.given_parameter_list())
                    .where_clause(signature.where_clause())
                    .linear_type(linear)
                    .build(),
                engine,
            )
            .await;

        // a variant is accessible wherever its enum is; the variants are
        // recorded in declaration order, which their members do not keep
        let mut variants = member_builder.child(enum_id, name);
        let mut variant_ids = Vec::new();
        if let Some(body) = r#enum.body() {
            for variant in body.variants().filter_map(Passable::into_option) {
                let variant_id =
                    self.register_variant(&mut variants, variant, accessibility, engine).await;
                variant_ids.extend(variant_id.map(|variant_id| variant_id.id));
            }
        }

        self.insert_symbol_members(enum_id.id, variants, engine);
        self.insert_enum_variants(enum_id.id, variant_ids, engine);
    }

    async fn register_variant(
        &mut self,
        member_builder: &mut MemberBuilder,
        variant: Variant,
        accessibility: DeclaredAccessibility,
        engine: &TrackedEngine,
    ) -> Option<GlobalSymbolID> {
        let ident = variant.name()?;

        let variant_id = self
            .insert_symbol(
                member_builder,
                Infos::builder()
                    .symbol_kind(SymbolKind::Variant)
                    .definition_span(variant.span())
                    .accessibility(accessibility)
                    .name(ident.kind.0.clone())
                    .span(ident.span)
                    .variant_payload(variant.payload().and_then(|payload| payload.r#type()))
                    .build(),
                engine,
            )
            .await;
        Some(variant_id)
    }

    /// Interprets the attributes written above a struct or an enum and
    /// returns whether the type is declared `@linear`. Unknown and repeated
    /// attributes are reported and otherwise ignored.
    fn register_linear_attributes(&mut self, attributes: impl Iterator<Item = Attribute>) -> bool {
        let mut linear = false;

        for attribute in attributes {
            let Some(name) = attribute.name() else { continue };

            match name.kind.0.as_ref() {
                "linear" if linear => {
                    self.push_diagnostic(Diagnostic::InvalidAttribute(InvalidAttribute::new(
                        InvalidAttributeKind::Duplicated,
                        name.kind.0.clone(),
                        attribute.span(),
                    )));
                }
                "linear" => linear = true,
                _ => {
                    self.push_diagnostic(Diagnostic::InvalidAttribute(InvalidAttribute::new(
                        InvalidAttributeKind::Unknown,
                        name.kind.0.clone(),
                        attribute.span(),
                    )));
                }
            }
        }

        linear
    }

    async fn register_marker(
        &mut self,
        member_builder: &mut MemberBuilder,
        marker: Marker,
        engine: &TrackedEngine,
    ) {
        let Some(ident) = marker.name() else {
            return;
        };

        self.insert_symbol(
            member_builder,
            Infos::builder()
                .symbol_kind(SymbolKind::Marker)
                .definition_span(marker.span())
                .accessibility(
                    member_builder.declared_accessibility(marker.access_modifier().as_ref()),
                )
                .name(ident.kind.0.clone())
                .span(ident.span)
                .build(),
            engine,
        )
        .await;
    }

    async fn register_marker_implementation(
        &mut self,
        member_builder: &mut MemberBuilder,
        implementation: MarkerImplementation,
        engine: &TrackedEngine,
    ) {
        if let Some(access_modifier) = implementation.access_modifier() {
            self.push_diagnostic(Diagnostic::InvalidAccessModifier(InvalidAccessModifier::new(
                InvalidAccessModifierKind::MarkerImplementation,
                access_modifier.span(),
            )));
        }

        self.insert_unnamed_symbol(
            member_builder,
            Infos::builder()
                .symbol_kind(SymbolKind::MarkerImplementation)
                .definition_span(implementation.span())
                .accessibility(DeclaredAccessibility::Declared(Accessibility::Public))
                .name(engine.intern_unsized("[marker implementation]"))
                .span(implementation.span())
                .type_parameters(implementation.type_parameters())
                .given_parameter_list(implementation.given_parameter_list())
                .where_clause(implementation.where_clause())
                .negative_marker_implementation(implementation.negation().is_some())
                .marker_implementation_marker(implementation.marker())
                .marker_implementation_type(implementation.implementor())
                .build(),
            engine,
        )
        .await;
    }

    pub(crate) async fn register_def(
        &mut self,
        member_builder: &mut MemberBuilder,
        def: Def,
        engine: &TrackedEngine,
    ) {
        let Some(signature) = def.signature() else {
            return;
        };
        let Some(ident) = signature.name() else {
            return;
        };
        let parameters = signature.parameter_list();
        self.report_self_parameters(parameters.as_ref(), false);
        let ellipsis = parameters.as_ref().and_then(ParameterList::ellipsis);

        // Ordinary definitions cannot declare variadic parameters.
        if let Some(ellipsis) = ellipsis {
            self.push_diagnostic(Diagnostic::InvalidDefDeclaration(InvalidDefDeclaration::new(
                InvalidDefDeclarationKind::NonExternVariadic,
                ellipsis.span(),
            )));
        }

        self.insert_symbol(
            member_builder,
            Infos::builder()
                .symbol_kind(SymbolKind::Def)
                .definition_span(def.span())
                .accessibility(
                    member_builder.declared_accessibility(signature.access_modifier().as_ref()),
                )
                .name(ident.kind.0.clone())
                .span(ident.span)
                .type_parameters(signature.type_parameters())
                .parameter_list(parameters)
                .given_parameter_list(signature.given_parameter_list())
                .where_clause(signature.where_clause())
                .return_type(signature.return_type())
                .effect_row(signature.effect_row())
                .def_body(def.block())
                .variadic(false)
                .build(),
            engine,
        )
        .await;
    }

    async fn register_extern_def(
        &mut self,
        member_builder: &mut MemberBuilder,
        def: ExternDef,
        engine: &TrackedEngine,
    ) {
        let Some(ident) = def.name() else {
            return;
        };
        let parameters = def.parameter_list();
        self.report_self_parameters(parameters.as_ref(), false);

        // Extern definitions allow a single variadic marker at the end.
        let entries =
            parameters.as_ref().map(|parameters| parameters.entries().collect::<Vec<_>>());
        let variadic_index = entries.as_ref().and_then(|entries| {
            entries.iter().position(|entry| matches!(entry, ParameterEntry::Ellipsis(_)))
        });
        let variadic = variadic_index.is_some();
        let misplaced_variadic = variadic_index.is_some_and(|index| {
            entries.as_ref().is_some_and(|entries| index + 1 != entries.len())
        });

        if misplaced_variadic {
            self.push_diagnostic(Diagnostic::InvalidDefDeclaration(InvalidDefDeclaration::new(
                InvalidDefDeclarationKind::VariadicNotLast,
                def.span(),
            )));
        }

        self.insert_symbol(
            member_builder,
            Infos::builder()
                .symbol_kind(SymbolKind::ExternDef)
                .definition_span(def.span())
                .accessibility(
                    member_builder.declared_accessibility(def.access_modifier().as_ref()),
                )
                .name(ident.kind.0.clone())
                .span(ident.span)
                .parameter_list(parameters)
                .return_type(def.return_type())
                .variadic(variadic)
                .build(),
            engine,
        )
        .await;
    }

    async fn register_effect_operation(
        &mut self,
        member_builder: &mut MemberBuilder,
        operation: OperationSignature,
        accessibility: DeclaredAccessibility,
        engine: &TrackedEngine,
    ) {
        let Some(ident) = operation.name() else {
            return;
        };
        let parameters = operation.parameter_list();
        self.report_self_parameters(parameters.as_ref(), false);
        let return_type = operation.return_type();
        let ellipsis = parameters.as_ref().and_then(ParameterList::ellipsis);
        if let Some(ellipsis) = ellipsis {
            self.push_diagnostic(Diagnostic::InvalidEffectOperationDeclaration(
                InvalidEffectOperationDeclaration::new(ellipsis.span()),
            ));
        }

        self.insert_symbol(
            member_builder,
            Infos::builder()
                .symbol_kind(SymbolKind::EffectOperation)
                .definition_span(operation.span())
                .accessibility(accessibility)
                .name(ident.kind.0.clone())
                .span(ident.span)
                .parameter_list(parameters)
                .return_type(return_type)
                .build(),
            engine,
        )
        .await;
    }

    async fn register_effect(
        &mut self,
        member_builder: &mut MemberBuilder,
        effect: Effect,
        engine: &TrackedEngine,
    ) {
        let Some(ident) = effect.name() else {
            return;
        };
        let name = ident.kind.0.clone();
        let accessibility =
            member_builder.declared_accessibility(effect.access_modifier().as_ref());
        let effect_id = self
            .insert_symbol(
                member_builder,
                Infos::builder()
                    .symbol_kind(SymbolKind::Effect)
                    .definition_span(effect.span())
                    .accessibility(accessibility)
                    .name(name.clone())
                    .span(ident.span)
                    .type_parameters(effect.type_parameters())
                    .given_parameter_list(effect.given_parameter_list())
                    .where_clause(effect.where_clause())
                    .build(),
                engine,
            )
            .await;

        // an operation is accessible wherever its effect is
        let mut effect_members = member_builder.child(effect_id, name);
        if let Some(body) = effect.body() {
            for operation in body.operation_signatures().filter_map(Passable::into_option) {
                self.register_effect_operation(
                    &mut effect_members,
                    operation.clone(),
                    accessibility,
                    engine,
                )
                .await;
            }
        }

        self.insert_symbol_members(effect_id.id, effect_members, engine);
    }

    async fn register_trait_def(
        &mut self,
        member_builder: &mut MemberBuilder,
        signature: DefSignature,
        engine: &TrackedEngine,
    ) {
        let Some(ident) = signature.name() else {
            return;
        };
        let parameters = signature.parameter_list();
        self.report_self_parameters(parameters.as_ref(), false);
        let ellipsis = parameters.as_ref().and_then(ParameterList::ellipsis);
        if let Some(ellipsis) = ellipsis {
            self.push_diagnostic(Diagnostic::InvalidDefDeclaration(InvalidDefDeclaration::new(
                InvalidDefDeclarationKind::NonExternVariadic,
                ellipsis.span(),
            )));
        }

        self.insert_symbol(
            member_builder,
            Infos::builder()
                .symbol_kind(SymbolKind::TraitDef)
                .definition_span(signature.span())
                .accessibility(
                    member_builder.declared_accessibility(signature.access_modifier().as_ref()),
                )
                .name(ident.kind.0.clone())
                .span(ident.span)
                .type_parameters(signature.type_parameters())
                .parameter_list(parameters)
                .given_parameter_list(signature.given_parameter_list())
                .where_clause(signature.where_clause())
                .return_type(signature.return_type())
                .effect_row(signature.effect_row())
                .build(),
            engine,
        )
        .await;
    }

    async fn register_instance_type(
        &mut self,
        member_builder: &mut MemberBuilder,
        ty: InstanceAssociatedType,
        engine: &TrackedEngine,
    ) {
        let Some(ident) = ty.name() else {
            return;
        };
        self.report_instance_member_access_modifier(ty.access_modifier().as_ref());

        self.insert_symbol(
            member_builder,
            Infos::builder()
                .symbol_kind(SymbolKind::InstanceType)
                .definition_span(ty.span())
                .accessibility(DeclaredAccessibility::InheritedFromTraitMember)
                .name(ident.kind.0.clone())
                .span(ident.span)
                .type_parameters(ty.type_parameters())
                .kind_ascription(ty.kind_ascription())
                .given_parameter_list(ty.given_parameter_list())
                .where_clause(ty.where_clause())
                .type_definition(ty.r#type())
                .build(),
            engine,
        )
        .await;
    }

    async fn register_trait_type(
        &mut self,
        member_builder: &mut MemberBuilder,
        ty: TraitAssociatedType,
        engine: &TrackedEngine,
    ) {
        let Some(ident) = ty.name() else {
            return;
        };

        self.insert_symbol(
            member_builder,
            Infos::builder()
                .symbol_kind(SymbolKind::TraitType)
                .definition_span(ty.span())
                .accessibility(member_builder.declared_accessibility(ty.access_modifier().as_ref()))
                .name(ident.kind.0.clone())
                .span(ident.span)
                .type_parameters(ty.type_parameters())
                .kind_ascription(ty.kind_ascription())
                .given_parameter_list(ty.given_parameter_list())
                .where_clause(ty.where_clause())
                .build(),
            engine,
        )
        .await;
    }

    async fn register_trait(
        &mut self,
        member_builder: &mut MemberBuilder,
        r#trait: Trait,
        engine: &TrackedEngine,
    ) {
        let Some(ident) = r#trait.name() else {
            return;
        };
        let name = ident.kind.0.clone();
        let trait_id = self
            .insert_symbol(
                member_builder,
                Infos::builder()
                    .symbol_kind(SymbolKind::Trait)
                    .definition_span(r#trait.span())
                    .accessibility(
                        member_builder.declared_accessibility(r#trait.access_modifier().as_ref()),
                    )
                    .name(name.clone())
                    .span(ident.span)
                    .type_parameters(r#trait.type_parameters())
                    .given_parameter_list(r#trait.given_parameter_list())
                    .where_clause(r#trait.where_clause())
                    .build(),
                engine,
            )
            .await;

        let mut trait_members = member_builder.child(trait_id, name);
        if let Some(body) = r#trait.body() {
            for definition in body.definitions().filter_map(Passable::into_option) {
                match definition {
                    TraitMember::Definition(signature) => {
                        self.register_trait_def(&mut trait_members, signature.clone(), engine)
                            .await;
                    }
                    TraitMember::AssociatedType(ty) => {
                        self.register_trait_type(&mut trait_members, ty.clone(), engine).await;
                    }
                }
            }
        }

        self.insert_symbol_members(trait_id.id, trait_members, engine);
    }

    async fn register_impl(
        &mut self,
        member_builder: &mut MemberBuilder,
        implementation: Implementation,
        engine: &TrackedEngine,
    ) {
        // named after its type, for display
        let type_name = implementation
            .self_type()
            .and_then(Type::into_path)
            .and_then(|path| path.segments().last())
            .and_then(|segment| segment.identifier())
            .map(|identifier| identifier.kind.0);
        let name: Interned<str> =
            type_name.unwrap_or_else(|| engine.intern_unsized("[impl]".to_owned()));
        let impl_id = self
            .insert_unnamed_symbol(
                member_builder,
                Infos::builder()
                    .symbol_kind(SymbolKind::Impl)
                    .definition_span(implementation.span())
                    .accessibility(DeclaredAccessibility::Declared(Accessibility::Public))
                    .name(name.clone())
                    .span(implementation.span())
                    .type_parameters(implementation.type_parameters())
                    .given_parameter_list(implementation.given_parameter_list())
                    .where_clause(implementation.where_clause())
                    .impl_type(implementation.self_type())
                    .build(),
                engine,
            )
            .await;

        let mut impl_members = member_builder.child(impl_id, name);
        if let Some(body) = implementation.body() {
            for def in body.definitions().filter_map(Passable::into_option) {
                self.register_impl_def(&mut impl_members, def, engine).await;
            }
        }

        self.insert_symbol_members(impl_id.id, impl_members, engine);
    }

    async fn register_impl_def(
        &mut self,
        member_builder: &mut MemberBuilder,
        def: Def,
        engine: &TrackedEngine,
    ) {
        let Some(signature) = def.signature() else {
            return;
        };
        let Some(ident) = signature.name() else {
            return;
        };
        let parameters = signature.parameter_list();
        self.report_self_parameters(parameters.as_ref(), true);
        let ellipsis = parameters.as_ref().and_then(ParameterList::ellipsis);
        if let Some(ellipsis) = ellipsis {
            self.push_diagnostic(Diagnostic::InvalidDefDeclaration(InvalidDefDeclaration::new(
                InvalidDefDeclarationKind::NonExternVariadic,
                ellipsis.span(),
            )));
        }

        self.insert_symbol(
            member_builder,
            Infos::builder()
                .symbol_kind(SymbolKind::ImplDef)
                .definition_span(def.span())
                .accessibility(
                    member_builder.declared_accessibility(signature.access_modifier().as_ref()),
                )
                .name(ident.kind.0.clone())
                .span(ident.span)
                .type_parameters(signature.type_parameters())
                .parameter_list(parameters)
                .given_parameter_list(signature.given_parameter_list())
                .where_clause(signature.where_clause())
                .return_type(signature.return_type())
                .effect_row(signature.effect_row())
                .def_body(def.block())
                .variadic(false)
                .build(),
            engine,
        )
        .await;
    }

    async fn register_instance(
        &mut self,
        member_builder: &mut MemberBuilder,
        instance: Instance,
        engine: &TrackedEngine,
    ) {
        let Some(ident) = instance.name() else {
            return;
        };
        let name = ident.kind.0.clone();
        let instance_id = self
            .insert_symbol(
                member_builder,
                Infos::builder()
                    .symbol_kind(SymbolKind::Instance)
                    .definition_span(instance.span())
                    .accessibility(
                        member_builder.declared_accessibility(instance.access_modifier().as_ref()),
                    )
                    .name(name.clone())
                    .span(ident.span)
                    .type_parameters(instance.type_parameters())
                    .given_parameter_list(instance.given_parameter_list())
                    .where_clause(instance.where_clause())
                    .instance_trait(instance.trait_reference())
                    .build(),
                engine,
            )
            .await;

        let mut instance_members = member_builder.child(instance_id, name);
        if let Some(body) = instance.body() {
            for instance_def in body.definitions().filter_map(Passable::into_option) {
                match instance_def {
                    InstanceMember::Definition(definition) => {
                        self.register_instance_def(
                            &mut instance_members,
                            definition.clone(),
                            engine,
                        )
                        .await;
                    }
                    InstanceMember::AssociatedType(ty) => {
                        self.register_instance_type(&mut instance_members, ty.clone(), engine)
                            .await;
                    }
                }
            }
        }

        self.insert_symbol_members(instance_id.id, instance_members, engine);
    }

    async fn register_instance_def(
        &mut self,
        member_builder: &mut MemberBuilder,
        def: Def,
        engine: &TrackedEngine,
    ) {
        let Some(signature) = def.signature() else {
            return;
        };
        let Some(ident) = signature.name() else {
            return;
        };
        self.report_instance_member_access_modifier(signature.access_modifier().as_ref());
        let parameters = signature.parameter_list();
        self.report_self_parameters(parameters.as_ref(), false);
        let ellipsis = parameters.as_ref().and_then(ParameterList::ellipsis);
        if let Some(ellipsis) = ellipsis {
            self.push_diagnostic(Diagnostic::InvalidDefDeclaration(InvalidDefDeclaration::new(
                InvalidDefDeclarationKind::NonExternVariadic,
                ellipsis.span(),
            )));
        }

        self.insert_symbol(
            member_builder,
            Infos::builder()
                .symbol_kind(SymbolKind::InstanceDef)
                .definition_span(def.span())
                .accessibility(DeclaredAccessibility::InheritedFromTraitMember)
                .name(ident.kind.0.clone())
                .span(ident.span)
                .type_parameters(signature.type_parameters())
                .parameter_list(parameters)
                .given_parameter_list(signature.given_parameter_list())
                .where_clause(signature.where_clause())
                .return_type(signature.return_type())
                .effect_row(signature.effect_row())
                .def_body(def.block())
                .build(),
            engine,
        )
        .await;
    }

    /// Registers a submodule declared in the module of `member_builder`, whose
    /// directory is `directory`.
    ///
    /// Like in Rust, every module owns a directory named after it inside its
    /// parent's directory, and the root module owns the directory of the root
    /// file. A file module `name` declared in a module owning the directory
    /// `dir` defines its members in `dir/name.ray`.
    async fn register_module(
        &mut self,
        member_builder: &mut MemberBuilder,
        module: Module,
        directory: &Path,
        engine: &TrackedEngine,
    ) {
        let Some(ident) = module.name() else {
            return;
        };
        let name = ident.kind.0.clone();
        let body = module.body();
        let accessibility = member_builder.accessibility(module.access_modifier().as_ref());

        // a file module is only declared here: its information is stored in
        // the table of its own file, alongside its members. A redefined file
        // module would share the file of the original one, so it is kept here
        // instead, with no members.
        if body.is_none() && !member_builder.has_member(&name) {
            let module_id = member_builder.declare(name.clone(), ident.span, engine).await;
            let table_key = TableKey::new_file_module(
                member_builder,
                module_id.id,
                &name,
                ident.span,
                accessibility,
                directory,
                engine,
            );

            self.push_next_table(engine.intern(table_key));
            return;
        }

        let module_id = self
            .insert_symbol(
                member_builder,
                Infos::builder()
                    .symbol_kind(SymbolKind::Module)
                    .definition_span(module.span())
                    .accessibility(DeclaredAccessibility::Declared(accessibility))
                    .name(name.clone())
                    .span(ident.span)
                    .build(),
                engine,
            )
            .await;

        // an inline module defines its members and imports in its body
        let mut module_members = member_builder.child_module(module_id, name.clone());
        let mut imports = Vec::new();
        if let Some(body) = body {
            Box::pin(self.register_module_members(
                &mut module_members,
                body.members(),
                &directory.join(name.as_ref()),
                engine,
            ))
            .await;

            imports.extend(body.imports());
        }

        self.insert_symbol_members(module_id.id, module_members, engine);
        self.insert_symbol_imports(module_id.id, imports, engine);
    }

    /// Registers the members of a module whose directory is `directory`.
    pub(crate) async fn register_module_members(
        &mut self,
        member_builder: &mut MemberBuilder,
        members: impl Iterator<Item = Passable<ModuleMember>>,
        directory: &Path,
        engine: &TrackedEngine,
    ) {
        for member in members {
            let Passable::Ast(member) = member else {
                continue;
            };

            match member {
                ModuleMember::Def(def) => {
                    self.register_def(member_builder, def.clone(), engine).await;
                }
                ModuleMember::ExternDef(def) => {
                    self.register_extern_def(member_builder, def.clone(), engine).await;
                }
                ModuleMember::Effect(effect) => {
                    self.register_effect(member_builder, effect.clone(), engine).await;
                }
                ModuleMember::Trait(r#trait) => {
                    self.register_trait(member_builder, r#trait.clone(), engine).await;
                }
                ModuleMember::Instance(instance) => {
                    self.register_instance(member_builder, instance.clone(), engine).await;
                }
                ModuleMember::Struct(r#struct) => {
                    self.register_struct(member_builder, r#struct.clone(), engine).await;
                }
                ModuleMember::Enum(r#enum) => {
                    self.register_enum(member_builder, r#enum.clone(), engine).await;
                }
                ModuleMember::Marker(marker) => {
                    self.register_marker(member_builder, marker.clone(), engine).await;
                }
                ModuleMember::MarkerImplementation(implementation) => {
                    self.register_marker_implementation(
                        member_builder,
                        implementation.clone(),
                        engine,
                    )
                    .await;
                }
                ModuleMember::Implementation(implementation) => {
                    self.register_impl(member_builder, implementation.clone(), engine).await;
                }
                ModuleMember::Module(module) => {
                    self.register_module(member_builder, module.clone(), directory, engine).await;
                }
            }
        }
    }
}
