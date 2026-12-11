//! Resolution of written types.

mod arguments;
mod effect_row;

use qbice::storage::intern::Interned;
use rayc_lexical::tree::RelativeSpan;
use rayc_source_file::SourceElement;
use rayc_symbol::symbol_kind::SymbolKind;
use rayc_syntax::{
    def::SelfParameter,
    path::Path,
    r#type::{Primitive as PrimitiveSyntax, Type as TypeSyntax},
};
use rayc_type::ty::{Integer, Mutability, Primitive, Ty, TyKind};

use crate::{
    environment::Environment,
    lifetime::{elided_reference_lifetime_span, elided_self_lifetime_span},
    path::{PathResolution, TraitMemberParent},
    resolver::Resolver,
};

impl Environment<'_> {
    fn poly_var_path_type(&self, path: &Path) -> Option<Interned<Ty>> {
        let identifier = path.bare_identifier()?;
        let id = self.search_poly_var(&identifier.kind.0)?;
        Some(self.new_poly_var_type_from_id(id))
    }
}

impl Resolver<'_> {
    /// Resolves one type against this resolver's polymorphic environment.
    #[must_use]
    pub async fn resolve_type(
        &mut self,
        env: &Environment<'_>,
        syntax: &TypeSyntax,
    ) -> Interned<Ty> {
        self.resolve_type_term(env, syntax, TyKind::Star).await
    }

    /// Resolves a type term and validates its kind, including polymorphic
    /// variables and associated projections. Recovery errors have
    /// `expected_kind` too.
    pub async fn resolve_type_term(
        &mut self,
        env: &Environment<'_>,
        syntax: &TypeSyntax,
        expected_kind: TyKind,
    ) -> Interned<Ty> {
        if expected_kind.is_effect_row()
            && let TypeSyntax::Path(path) = syntax
        {
            let row_path = Box::pin(self.resolve_row_path(env, path, expected_kind)).await;
            return row_path.into_row(expected_kind, env.engine()).await;
        }

        let ty = Box::pin(self.synthesize_type_term(env, syntax, expected_kind)).await;
        self.check_type_kind(env, ty, syntax.span(), expected_kind).await
    }

    /// Resolves a term whose result kind is not yet known, as on the left of a
    /// where equality. Nested components still satisfy their required kinds.
    pub async fn infer_type_term(
        &mut self,
        env: &Environment<'_>,
        syntax: &TypeSyntax,
    ) -> Interned<Ty> {
        Box::pin(self.synthesize_type_term(env, syntax, TyKind::Star)).await
    }

    async fn check_type_kind(
        &mut self,
        env: &Environment<'_>,
        ty: Interned<Ty>,
        span: RelativeSpan,
        expected: TyKind,
    ) -> Interned<Ty> {
        // Preserve the required kind during recovery without duplicating a
        // resolution error.
        if ty.is_error() {
            return env.new_error_type(expected);
        }
        let actual = env.type_kind(&ty).await;
        if actual == expected {
            ty
        } else {
            self.report_type_kind_mismatch(span, expected, actual);
            env.new_error_type(expected)
        }
    }

    // Shared synthesis preserves the actual result kind until the checking
    // boundary.
    async fn synthesize_type_term(
        &mut self,
        env: &Environment<'_>,
        syntax: &TypeSyntax,
        recovery_kind: TyKind,
    ) -> Interned<Ty> {
        match syntax {
            TypeSyntax::EffectRow(row) => Box::pin(self.resolve_effect_row(env, row)).await,
            TypeSyntax::Never(_) => Ty::new_never(env.engine()),
            TypeSyntax::Primitive(primitive) => {
                let primitive = match primitive {
                    PrimitiveSyntax::Int8(_) => Primitive::Integer(Integer::Int8),
                    PrimitiveSyntax::Int16(_) => Primitive::Integer(Integer::Int16),
                    PrimitiveSyntax::Int32(_) => Primitive::Integer(Integer::Int32),
                    PrimitiveSyntax::Int64(_) => Primitive::Integer(Integer::Int64),
                    PrimitiveSyntax::Isize(_) => Primitive::Integer(Integer::Isize),
                    PrimitiveSyntax::Uint8(_) => Primitive::Integer(Integer::Uint8),
                    PrimitiveSyntax::Uint16(_) => Primitive::Integer(Integer::Uint16),
                    PrimitiveSyntax::Uint32(_) => Primitive::Integer(Integer::Uint32),
                    PrimitiveSyntax::Uint64(_) => Primitive::Integer(Integer::Uint64),
                    PrimitiveSyntax::Usize(_) => Primitive::Integer(Integer::Usize),
                    PrimitiveSyntax::Bool(_) => Primitive::Bool,
                    PrimitiveSyntax::Float32(_) => Primitive::Float32,
                    PrimitiveSyntax::CInt(_) => Primitive::Integer(Integer::CInt),
                    PrimitiveSyntax::CStr(_) => Primitive::CStr,
                };
                env.new_primitive_type(primitive)
            }
            TypeSyntax::Pointer(ptr) => {
                let pointee = if let Some(pointed_type) = ptr.pointed_type() {
                    Box::pin(self.resolve_type(env, &pointed_type)).await
                } else {
                    env.new_error_type(TyKind::Star)
                };
                let mutability = if ptr.mut_keyword().is_some() {
                    Mutability::Mutable
                } else {
                    Mutability::Immutable
                };
                env.new_pointer_type(pointee, mutability)
            }
            TypeSyntax::Reference(reference) => {
                let lifetime = if let Some(lifetime) = reference.explicit_lifetime() {
                    self.resolve_lifetime(env, &lifetime).await
                } else {
                    self.elided_lifetime(env, elided_reference_lifetime_span(reference)).await
                };
                let pointee = if let Some(pointed_type) = reference.pointed_type() {
                    Box::pin(self.resolve_type(env, &pointed_type)).await
                } else {
                    env.new_error_type(TyKind::Star)
                };
                let mutability = if reference.mut_keyword().is_some() {
                    Mutability::Mutable
                } else {
                    Mutability::Immutable
                };
                self.require_reference_wf(pointee.clone(), lifetime.clone(), reference.span());
                Ty::new_reference(lifetime, pointee, mutability, env.engine())
            }
            TypeSyntax::Lifetime(lifetime) => self.resolve_lifetime(env, lifetime).await,
            TypeSyntax::Tuple(tuple) => {
                let mut arguments = Vec::new();
                for element in tuple.elements() {
                    arguments.push(Box::pin(self.resolve_type(env, &element)).await);
                }
                env.new_tuple_type(arguments)
            }
            TypeSyntax::Path(path) => self.synthesize_type_path(env, path, recovery_kind).await,
        }
    }

    /// Resolves the type of a shorthand `self` parameter, which takes
    /// `self_ty` by value or borrows it as written.
    pub async fn resolve_self_parameter_type(
        &mut self,
        env: &Environment<'_>,
        parameter: &SelfParameter,
        self_ty: Interned<Ty>,
    ) -> Interned<Ty> {
        let Some(reference) = parameter.reference() else { return self_ty };
        let lifetime = if let Some(lifetime) = reference.explicit_lifetime() {
            self.resolve_lifetime(env, &lifetime).await
        } else {
            self.elided_lifetime(env, elided_self_lifetime_span(&reference)).await
        };
        let mutability = if reference.mut_keyword().is_some() {
            Mutability::Mutable
        } else {
            Mutability::Immutable
        };
        self.require_reference_wf(self_ty.clone(), lifetime.clone(), reference.span());
        Ty::new_reference(lifetime, self_ty, mutability, env.engine())
    }

    async fn synthesize_type_path(
        &mut self,
        env: &Environment<'_>,
        path: &Path,
        recovery_kind: TyKind,
    ) -> Interned<Ty> {
        if let Some(ty) = env.poly_var_path_type(path) {
            return ty;
        }

        if path.is_elided() {
            return self.new_inference_type(recovery_kind, path.span()).unwrap_or_else(|| {
                self.report_elided_type_is_not_allowed(path.span());
                env.new_error_type(recovery_kind)
            });
        }

        let Ok(resolution) = Box::pin(self.resolve_path(env, path)).await else {
            return env.new_error_type(recovery_kind);
        };
        self.type_of_path_resolution(env, path, &resolution, recovery_kind).await
    }

    async fn type_of_path_resolution(
        &mut self,
        env: &Environment<'_>,
        path: &Path,
        resolution: &PathResolution,
        recovery_kind: TyKind,
    ) -> Interned<Ty> {
        let projection = match resolution {
            PathResolution::Struct(struct_) => {
                return env.new_struct_type(struct_.symbol_id(), struct_.args().clone());
            }
            PathResolution::Enum(enum_) => {
                return env.new_enum_type(enum_.symbol_id(), enum_.args().clone());
            }
            PathResolution::TraitMember(member)
                if resolution.symbol_kind() == Some(SymbolKind::TraitType) =>
            {
                match member.parent() {
                    TraitMemberParent::This(instance) => Some((
                        member.symbol_id(),
                        env.engine().intern(Ty::SelfInstance(*instance)),
                        member.args().clone(),
                    )),
                    TraitMemberParent::Named(_) => {
                        self.report_named_trait_type_projection(path.span());
                        return env.new_error_type(recovery_kind);
                    }
                }
            }
            PathResolution::UnresolvedInstanceMember(member)
                if resolution.symbol_kind() == Some(SymbolKind::TraitType) =>
            {
                Some((
                    member.trait_member_id(),
                    Ty::new_poly_var(member.instance(), env.engine()),
                    member.args().clone(),
                ))
            }
            PathResolution::ResolvedInstanceMember(member)
                if resolution.symbol_kind() == Some(SymbolKind::InstanceType) =>
            {
                use rayc_type::instance_member::get_instance_member;
                let Some(correspondence) =
                    env.engine().get_instance_member(member.symbol_id()).await
                else {
                    self.report_missing_trait_type_declaration(path.span());
                    return env.new_error_type(recovery_kind);
                };
                if env.symbol_kind(correspondence.trait_member_id()).await != SymbolKind::TraitType
                {
                    self.report_missing_trait_type_declaration(path.span());
                    return env.new_error_type(recovery_kind);
                }
                Some((
                    correspondence.trait_member_id(),
                    member.instance().clone(),
                    member.args().clone(),
                ))
            }
            PathResolution::Def(_)
            | PathResolution::ExternDef(_)
            | PathResolution::Module(_)
            | PathResolution::Effect(_)
            | PathResolution::Trait(_)
            | PathResolution::Instance(_)
            | PathResolution::Marker(_)
            | PathResolution::Variant(_)
            | PathResolution::PolyVar(_)
            | PathResolution::SelfInstance(_)
            | PathResolution::TraitMember(_)
            | PathResolution::ResolvedInstanceMember(_)
            | PathResolution::UnresolvedInstanceMember(_)
            | PathResolution::EffectOperation(_)
            | PathResolution::ImplMember(_) => None,
        };
        if let Some((id, dictionary, args)) = projection {
            Ty::new_instance_associated(id, dictionary, args.interned_iter().cloned(), env.engine())
                .await
        } else {
            self.report_expected_value_type(path.span());
            env.new_error_type(recovery_kind)
        }
    }
}
