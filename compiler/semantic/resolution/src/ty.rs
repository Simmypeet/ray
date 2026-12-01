//! Type, effect-row, and signature resolution workflows.

use std::ops::Range;

use qbice::storage::intern::Interned;
use rayc_lexical::tree::RelativeSpan;
use rayc_qbice::TrackedEngine;
use rayc_source_file::SourceElement;
use rayc_symbol::{
    GlobalSymbolID, symbol_kind::SymbolKind, syntax::get_type_parameter_list_syntax,
};
use rayc_syntax::{
    effect_row::{EffectRow as EffectRowSyntax, EffectRowOperation, EffectRowTerm},
    path::{Path, PathSegment},
    r#type::{Primitive as PrimitiveSyntax, Type as TypeSyntax},
};
use rayc_type::{
    poly_var::{GlobalPolyVarID, PolyVarMap},
    refined::LifetimeErasable,
    subst::Subst,
    ty::{
        Integer, Mutability, Primitive, Ty, TyKind,
        args::Args,
        effect_row::{EffectLabel, EffectRow2, ErasedLabel, LabelOrType},
        lifetime::Lifetime,
    },
    where_clause::AgreementPredicate,
};

use crate::{
    lifetime::elided_reference_lifetime_span,
    path::{PathResolution, TraitMemberParent},
    resolver::Resolver,
};

#[derive(Debug, Clone)]
pub struct ResolvedParameter {
    pub span: RelativeSpan,
    pub ty: Interned<Ty>,
}

/// The resolved semantic types and polymorphic environment of a function
/// signature.
#[derive(Debug, Clone)]
pub struct SignatureResolution {
    pub parameters: Vec<ResolvedParameter>,
    pub return_type: Interned<Ty>,
}

/// What a path in a row's term position names.
#[derive(Clone)]
enum RowPath {
    Label(Interned<EffectLabel>),
    Row(Interned<Ty>),
}

/// A term of a row as written, with the labels it excludes.
#[derive(Clone)]
struct RowTerm {
    span: RelativeSpan,
    path: RowPath,
    excluded: Vec<ErasedLabel>,
}

impl RowTerm {
    const fn new(span: RelativeSpan, path: RowPath) -> Self {
        Self { span, path, excluded: Vec::new() }
    }

    /// The entry `EffectRow2` normalizes this term from.
    fn into_entry(self) -> (LabelOrType, Vec<ErasedLabel>) {
        let entry = match self.path {
            RowPath::Label(label) => LabelOrType::Label((*label).clone()),
            RowPath::Row(ty) => LabelOrType::Type(ty),
        };
        (entry, self.excluded)
    }
}

/// The runs of terms that a written `+` joins.
struct Join {
    span: RelativeSpan,
    left: Range<usize>,
    right: Range<usize>,
}

impl RowPath {
    /// The row of `kind` this path stands for on its own.
    async fn into_row(self, kind: TyKind, engine: &TrackedEngine) -> Interned<Ty> {
        match (self, kind) {
            (Self::Row(ty), _) => ty,
            (Self::Label(label), TyKind::EffectRow2) => {
                EffectRow2::new_effect_row(
                    [(LabelOrType::Label((*label).clone()), Vec::new())],
                    engine,
                )
                .await
            }
            (Self::Label(label), TyKind::EffectRow) => Ty::new_effect_row([label], None, engine),
            (Self::Label(_), TyKind::Star | TyKind::Instance | TyKind::Lifetime) => {
                unreachable!("{kind:?} is not an effect row kind")
            }
        }
    }
}

impl Resolver<'_> {
    fn infer_type_arguments(
        &mut self,
        identifier: &rayc_syntax::Identifier,
        expected: &[TyKind],
    ) -> Vec<Interned<Ty>> {
        if expected.is_empty() {
            return Vec::new();
        }

        let mut inferred = Vec::with_capacity(expected.len());
        for kind in expected {
            // Type inference ignores lifetimes, so an omitted lifetime in a
            // body is erased instead of inferred.
            if *kind == TyKind::Lifetime && self.infers() {
                inferred.push(Ty::new_lifetime(Lifetime::Erased, self.engine()));
                continue;
            }

            let Some(ty) = self.new_inference_type(*kind, identifier.span()) else {
                self.report_type_inference_not_allowed(identifier, expected.len());
                return expected.iter().map(|kind| self.new_error_type(*kind)).collect();
            };
            inferred.push(ty);
        }

        inferred
    }

    async fn resolve_explicit_type_arguments(
        &mut self,
        path: &PathSegment,
        expected: &[TyKind],
    ) -> Vec<Interned<Ty>> {
        let span = path
            .arguments()
            .map(|arguments| arguments.span())
            .expect("type arguments should be present");

        let mut resolved = Vec::new();

        if let Some(arguments) = path.arguments() {
            for (index, argument) in arguments.type_arguments().enumerate() {
                let ty = if let Some(expected_kind) = expected.get(index) {
                    Box::pin(self.resolve_type_term(&argument, *expected_kind)).await
                } else {
                    Box::pin(self.infer_type_term(&argument)).await
                };

                resolved.push(ty);
            }
        }

        if resolved.len() != expected.len() {
            self.report_type_argument_arity_mismatch(span, expected.len(), resolved.len());
        }

        resolved.truncate(expected.len());
        resolved.extend(expected[resolved.len()..].iter().map(|kind| self.new_error_type(*kind)));
        resolved
    }

    async fn resolve_given_dictionary(&mut self, path: &Path) -> Interned<Ty> {
        let Ok(resolution) = self.resolve_path(path).await else {
            return self.new_error_type(TyKind::Instance);
        };

        match resolution {
            PathResolution::SelfInstance(instance) => {
                self.engine().intern(Ty::SelfInstance(instance))
            }
            PathResolution::Instance(instance) => {
                self.new_instance_type(instance.symbol_id(), instance.args().clone())
            }
            PathResolution::PolyVar(poly_var_id) => {
                let ty = self.new_poly_var_type_from_id(poly_var_id);
                let actual = self.type_kind(&ty).await;
                if actual == TyKind::Instance {
                    ty
                } else {
                    self.report_type_kind_mismatch(path.span(), TyKind::Instance, actual);
                    self.new_error_type(TyKind::Instance)
                }
            }
            resolution => {
                if let Some(actual) = resolution.symbol_kind() {
                    self.report_expected_instance(path.span(), actual);
                }
                self.new_error_type(TyKind::Instance)
            }
        }
    }

    async fn resolve_given_arguments(
        &mut self,
        path: &PathSegment,
        symbol_id: GlobalSymbolID,
        parameters: Option<&PolyVarMap>,
        type_parameter_count: usize,
        subst: &mut Subst,
    ) -> Vec<Interned<Ty>> {
        let given_parameter_count =
            parameters.map_or(0, |parameters| parameters.len() - type_parameter_count);
        let explicit_given_count = parameters
            .into_iter()
            .flat_map(PolyVarMap::iter)
            .skip(type_parameter_count)
            .filter(|(_, parameter)| parameter.is_source())
            .count();
        let mut supplied = vec![None; given_parameter_count];
        let mut positional_index = 0;
        let mut saw_named = false;

        if let Some(arguments) = path.supplied_given_arguments() {
            for argument in arguments.given_arguments() {
                let Some(dictionary) = argument.dictionary() else { continue };

                if let Some(argument_name) = argument.name() {
                    saw_named = true;
                    let Some(name) = argument_name.name() else { continue };
                    // Anonymous and generated dictionaries bypass the name
                    // index, so only named given parameters are found.
                    let Some(index) = parameters.and_then(|parameters| {
                        let id = parameters.find_by_name(&name.kind.0)?;
                        parameters
                            .iter()
                            .skip(type_parameter_count)
                            .position(|(parameter_id, _)| parameter_id == id)
                    }) else {
                        self.report_given_argument_not_found(name.kind.0.clone(), name.span());
                        continue;
                    };
                    if let Some((_, original_span)) = &supplied[index] {
                        self.report_duplicate_given_argument(
                            name.kind.0.clone(),
                            *original_span,
                            name.span(),
                        );
                        continue;
                    }
                    supplied[index] = Some((dictionary, name.span()));
                    continue;
                }

                if saw_named {
                    self.report_positional_given_argument_after_named(argument.span());
                }

                if positional_index < explicit_given_count {
                    supplied[positional_index] = Some((dictionary, argument.span()));
                } else {
                    self.report_too_many_given_arguments(argument.span(), explicit_given_count);
                }
                positional_index += 1;
            }
        }

        let mut arguments = Vec::with_capacity(given_parameter_count);
        // Resolve the supplied syntax and create missing inferences in parameter order.
        // Each binding may occur in the requirement of a later given parameter.
        for (supplied, (parameter_id, parameter)) in supplied
            .into_iter()
            .zip(parameters.into_iter().flat_map(PolyVarMap::iter).skip(type_parameter_count))
        {
            let expected_trait_ref = self
                .apply_subst_to_trait_ref(
                    parameter
                        .trait_ref()
                        .expect("a given parameter must have an instance requirement"),
                    subst,
                )
                .await;
            let value = if let Some((dictionary, _)) = supplied {
                let instance = Box::pin(self.resolve_given_dictionary(&dictionary)).await;
                self.require_instance_trait_ref(
                    instance.clone(),
                    expected_trait_ref,
                    dictionary.span(),
                );
                instance
            } else {
                self.new_instance_inference_type(&expected_trait_ref, path.span()).unwrap_or_else(
                    || {
                        self.report_missing_given_argument(parameter.name().clone(), path.span());
                        self.new_error_type(TyKind::Instance)
                    },
                )
            };

            self.compose_subst(
                subst,
                &Subst::new_singleton(GlobalPolyVarID::new(symbol_id, parameter_id), value.clone()),
            )
            .await;
            arguments.push(value);
        }
        arguments
    }

    /// Returns how many of the leading type parameters of `symbol_id` explicit
    /// type arguments instantiate, or `None` when they are always inferred.
    ///
    /// A definition that declares a type-parameter list accepts arguments for
    /// exactly the parameters it declares. They precede its generated ones,
    /// such as fresh elided lifetimes and callable types, which are always
    /// inferred. A definition without one accepts none, as its parameter
    /// types introduce its type parameters. Any other symbol accepts arguments
    /// for all `type_parameter_count` type parameters.
    async fn explicit_type_parameter_count(
        &self,
        symbol_id: GlobalSymbolID,
        parameters: Option<&PolyVarMap>,
        type_parameter_count: usize,
    ) -> Option<usize> {
        if !self.symbol_kind(symbol_id).await.has_optional_type_parameter_list() {
            return Some(type_parameter_count);
        }
        self.engine().get_type_parameter_list_syntax(symbol_id).await?;

        Some(
            parameters
                .into_iter()
                .flat_map(PolyVarMap::iter)
                .take(type_parameter_count)
                .take_while(|(_, parameter)| parameter.is_source())
                .count(),
        )
    }

    pub(crate) async fn resolve_arguments(
        &mut self,
        symbol_id: GlobalSymbolID,
        path: &PathSegment,
        identifier: &rayc_syntax::Identifier,
        parameters: Option<&PolyVarMap>,
        mut subst: Subst,
    ) -> Args {
        // Type, effect and lifetime parameters precede dictionaries.
        let type_parameter_count = parameters
            .into_iter()
            .flat_map(PolyVarMap::iter)
            .take_while(|(_, parameter)| parameter.kind() != TyKind::Instance)
            .count();
        let type_kinds = parameters
            .into_iter()
            .flat_map(PolyVarMap::iter)
            .take(type_parameter_count)
            .map(|(_, parameter)| parameter.kind())
            .collect::<Vec<_>>();

        // Resolve the explicit type arguments and infer the rest.
        let explicit_count =
            self.explicit_type_parameter_count(symbol_id, parameters, type_parameter_count).await;
        let has_explicit_type_arguments = path.has_explicit_type_arguments();

        let mut resolved = match explicit_count {
            Some(explicit_count) if has_explicit_type_arguments => {
                let (explicit, generated) = type_kinds.split_at(explicit_count);
                let mut resolved = self.resolve_explicit_type_arguments(path, explicit).await;
                resolved.extend(self.infer_type_arguments(identifier, generated));
                resolved
            }
            Some(_) => self.infer_type_arguments(identifier, &type_kinds),
            None => {
                if has_explicit_type_arguments
                    && let Some(span) = path.arguments().map(|arguments| arguments.span())
                {
                    self.report_explicit_type_arguments_not_allowed(span);
                }
                self.infer_type_arguments(identifier, &type_kinds)
            }
        };

        // Given arguments are checked against requirements that mention the
        // type arguments just resolved.
        let own_subst = parameters
            .into_iter()
            .flat_map(PolyVarMap::iter)
            .take(type_parameter_count)
            .zip(&resolved)
            .map(|((parameter_id, _), argument)| {
                (GlobalPolyVarID::new(symbol_id, parameter_id), argument.clone())
            })
            .collect();
        self.compose_subst(&mut subst, &own_subst).await;
        resolved.extend(
            self.resolve_given_arguments(
                path,
                symbol_id,
                parameters,
                type_parameter_count,
                &mut subst,
            )
            .await,
        );
        self.new_args(resolved)
    }
}

impl Resolver<'_> {
    /// Resolves effect-row syntax relative to this resolver's site.
    #[must_use]
    pub async fn resolve_effect_row(&mut self, syntax: &EffectRowSyntax) -> Interned<Ty> {
        let kind = TyKind::of_effect_rows(self.engine()).await;

        // an incomplete row already has a parser diagnostic
        if syntax.term().is_none() {
            return self.new_error_type(kind);
        }

        let mut terms = Vec::new();
        let mut joins = Vec::new();
        self.collect_row_terms(syntax, kind, &mut terms, &mut joins).await;

        match kind {
            TyKind::EffectRow2 => {
                self.require_agreements(&terms, joins).await;
                let entries = terms.into_iter().map(RowTerm::into_entry);
                EffectRow2::new_effect_row(entries, self.engine()).await
            }
            TyKind::EffectRow => self.new_legacy_effect_row(terms),
            TyKind::Star | TyKind::Instance | TyKind::Lifetime => {
                unreachable!("{kind:?} is not an effect row kind")
            }
        }
    }

    /// Appends the terms of `syntax`, read left to right at one precedence:
    /// `+` appends, and `- L` guards every term before it with `L`.
    async fn collect_row_terms(
        &mut self,
        syntax: &EffectRowSyntax,
        kind: TyKind,
        terms: &mut Vec<RowTerm>,
        joins: &mut Vec<Join>,
    ) {
        let start = terms.len();
        self.collect_row_term(syntax.term(), syntax.span(), kind, terms, joins).await;

        for operation in syntax.operations() {
            match operation {
                EffectRowOperation::Union(union) => {
                    let middle = terms.len();
                    self.collect_row_term(union.term(), union.span(), kind, terms, joins).await;
                    joins.push(Join {
                        span: union.plus().map_or_else(|| union.span(), |plus| plus.span()),
                        left: start..middle,
                        right: middle..terms.len(),
                    });
                }
                EffectRowOperation::Exclusion(exclusion) if kind == TyKind::EffectRow => {
                    self.report_requires_new_effect_system(exclusion.span());
                }
                EffectRowOperation::Exclusion(exclusion) => {
                    let Some(path) = exclusion.label() else { continue };
                    let Some(label) = self.resolve_effect_label(&path).await else { continue };
                    let label = (*label).erase_lifetime(self.engine()).await;
                    for term in &mut terms[start..] {
                        term.excluded.push(label.clone());
                    }
                }
            }
        }
    }

    async fn collect_row_term(
        &mut self,
        term: Option<EffectRowTerm>,
        span: RelativeSpan,
        kind: TyKind,
        terms: &mut Vec<RowTerm>,
        joins: &mut Vec<Join>,
    ) {
        match term {
            Some(EffectRowTerm::Path(path)) => {
                let resolved = self.resolve_row_path(&path, kind).await;
                terms.push(RowTerm::new(path.span(), resolved));
            }
            Some(EffectRowTerm::Parenthesized(parenthesized)) => {
                if let Some(row) = parenthesized.effect_row() {
                    Box::pin(self.collect_row_terms(&row, kind, terms, joins)).await;
                } else {
                    let error = RowPath::Row(self.new_error_type(kind));
                    terms.push(RowTerm::new(parenthesized.span(), error));
                }
            }
            Some(EffectRowTerm::Empty(_)) => {}
            // an incomplete term already has a parser diagnostic
            None => terms.push(RowTerm::new(span, RowPath::Row(self.new_error_type(kind)))),
        }
    }

    /// Requires the agreement of each pair of entries a `+` joins that may
    /// disagree, once every term has its final guard.
    async fn require_agreements(&self, terms: &[RowTerm], joins: Vec<Join>) {
        let mut rows = vec![None; terms.len()];

        for join in joins {
            for left in join.left.clone() {
                for right in join.right.clone() {
                    let left = self.term_row(terms, &mut rows, left).await;
                    let right = self.term_row(terms, &mut rows, right).await;

                    // a bad name inside a row is already reported
                    if left.contains_error() || right.contains_error() {
                        continue;
                    }

                    let joined = AgreementPredicate::new(left, right);
                    for pair in joined.entry_pairs(self.engine()).await {
                        self.require_agreement(pair, join.span);
                    }
                }
            }
        }
    }

    /// The row of `terms[index]` alone, built once.
    async fn term_row(
        &self,
        terms: &[RowTerm],
        rows: &mut [Option<Interned<Ty>>],
        index: usize,
    ) -> Interned<Ty> {
        if let Some(row) = &rows[index] {
            return row.clone();
        }

        let entry = terms[index].clone().into_entry();
        let row = EffectRow2::new_effect_row([entry], self.engine()).await;
        rows[index] = Some(row.clone());
        row
    }

    /// Builds a row of the old effect system, where only the last term may be
    /// opaque.
    fn new_legacy_effect_row(&self, terms: Vec<RowTerm>) -> Interned<Ty> {
        let last = terms.len().checked_sub(1);
        let mut labels = Vec::new();
        let mut tail = None;

        for (index, term) in terms.into_iter().enumerate() {
            match term.path {
                RowPath::Label(label) => labels.push(label),
                RowPath::Row(ty) if Some(index) == last => tail = Some(ty),
                RowPath::Row(ty) => {
                    if !ty.is_error() {
                        self.report_opaque_effect_row_not_last(term.span);
                    }
                }
            }
        }

        Ty::new_effect_row(labels, tail, self.engine())
    }

    /// Resolves the label `path` names; a path that names no effect is
    /// reported.
    async fn resolve_effect_label(&mut self, path: &Path) -> Option<Interned<EffectLabel>> {
        let resolution = self.resolve_effect_path(path).await.ok()?;
        Some(self.new_effect_label(resolution.symbol_id(), resolution.args().clone()))
    }

    /// Resolves one type against this resolver's polymorphic environment.
    #[must_use]
    pub async fn resolve_type(&mut self, syntax: &TypeSyntax) -> Interned<Ty> {
        self.resolve_type_term(syntax, TyKind::Star).await
    }

    /// Resolves a type term and validates its kind, including polymorphic
    /// variables and associated projections. Recovery errors have
    /// `expected_kind` too.
    pub async fn resolve_type_term(
        &mut self,
        syntax: &TypeSyntax,
        expected_kind: TyKind,
    ) -> Interned<Ty> {
        if expected_kind.is_effect_row()
            && let TypeSyntax::Path(path) = syntax
        {
            let row_path = Box::pin(self.resolve_row_path(path, expected_kind)).await;
            return row_path.into_row(expected_kind, self.engine()).await;
        }

        let ty = Box::pin(self.synthesize_type_term(syntax, expected_kind)).await;
        self.check_type_kind(ty, syntax.span(), expected_kind).await
    }

    /// Resolves a term whose result kind is not yet known, as on the left of a
    /// where equality. Nested components still satisfy their required kinds.
    pub async fn infer_type_term(&mut self, syntax: &TypeSyntax) -> Interned<Ty> {
        Box::pin(self.synthesize_type_term(syntax, TyKind::Star)).await
    }

    async fn check_type_kind(
        &self,
        ty: Interned<Ty>,
        span: RelativeSpan,
        expected: TyKind,
    ) -> Interned<Ty> {
        // Preserve the required kind during recovery without duplicating a resolution
        // error.
        if ty.is_error() {
            return self.new_error_type(expected);
        }
        let actual = self.type_kind(&ty).await;
        if actual == expected {
            ty
        } else {
            self.report_type_kind_mismatch(span, expected, actual);
            self.new_error_type(expected)
        }
    }

    // Shared synthesis preserves the actual result kind until the checking
    // boundary.
    async fn synthesize_type_term(
        &mut self,
        syntax: &TypeSyntax,
        recovery_kind: TyKind,
    ) -> Interned<Ty> {
        match syntax {
            TypeSyntax::EffectRow(row) => Box::pin(self.resolve_effect_row(row)).await,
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
                self.new_primitive_type(primitive)
            }
            TypeSyntax::Pointer(ptr) => {
                let pointee = if let Some(pointed_type) = ptr.pointed_type() {
                    Box::pin(self.resolve_type(&pointed_type)).await
                } else {
                    self.new_error_type(TyKind::Star)
                };
                let mutability = if ptr.mut_keyword().is_some() {
                    Mutability::Mutable
                } else {
                    Mutability::Immutable
                };
                self.new_pointer_type(pointee, mutability)
            }
            TypeSyntax::Reference(reference) => {
                let lifetime = if let Some(lifetime) = reference.explicit_lifetime() {
                    self.resolve_lifetime(&lifetime).await
                } else {
                    self.elided_lifetime(elided_reference_lifetime_span(reference)).await
                };
                let pointee = if let Some(pointed_type) = reference.pointed_type() {
                    Box::pin(self.resolve_type(&pointed_type)).await
                } else {
                    self.new_error_type(TyKind::Star)
                };
                let mutability = if reference.mut_keyword().is_some() {
                    Mutability::Mutable
                } else {
                    Mutability::Immutable
                };
                self.require_reference_wf(pointee.clone(), lifetime.clone(), reference.span());
                Ty::new_reference(lifetime, pointee, mutability, self.engine())
            }
            TypeSyntax::Lifetime(lifetime) => self.resolve_lifetime(lifetime).await,
            TypeSyntax::Tuple(tuple) => {
                let mut arguments = Vec::new();
                for element in tuple.elements() {
                    arguments.push(Box::pin(self.resolve_type(&element)).await);
                }
                self.new_tuple_type(arguments)
            }
            TypeSyntax::Path(path) => self.synthesize_type_path(path, recovery_kind).await,
        }
    }

    async fn synthesize_type_path(&mut self, path: &Path, recovery_kind: TyKind) -> Interned<Ty> {
        if let Some(ty) = self.poly_var_path_type(path) {
            return ty;
        }

        let Ok(resolution) = Box::pin(self.resolve_path(path)).await else {
            return self.new_error_type(recovery_kind);
        };
        self.type_of_path_resolution(path, &resolution, recovery_kind).await
    }

    /// Resolves a path in a row's term position, where an effect stands for
    /// its own label.
    async fn resolve_row_path(&mut self, path: &Path, kind: TyKind) -> RowPath {
        let ty = if let Some(ty) = self.poly_var_path_type(path) {
            ty
        } else {
            match Box::pin(self.resolve_path(path)).await {
                Ok(PathResolution::Effect(effect)) => {
                    return RowPath::Label(
                        self.new_effect_label(effect.symbol_id(), effect.args().clone()),
                    );
                }
                Ok(resolution) => self.type_of_path_resolution(path, &resolution, kind).await,
                Err(_) => self.new_error_type(kind),
            }
        };
        RowPath::Row(self.check_type_kind(ty, path.span(), kind).await)
    }

    fn poly_var_path_type(&self, path: &Path) -> Option<Interned<Ty>> {
        let identifier = path.bare_identifier()?;
        let id = self.search_poly_var(&identifier.kind.0)?;
        Some(self.new_poly_var_type_from_id(id))
    }

    async fn type_of_path_resolution(
        &mut self,
        path: &Path,
        resolution: &PathResolution,
        recovery_kind: TyKind,
    ) -> Interned<Ty> {
        let projection = match resolution {
            PathResolution::Struct(struct_) => {
                return self.new_struct_type(struct_.symbol_id(), struct_.args().clone());
            }
            PathResolution::Enum(enum_) => {
                return self.new_enum_type(enum_.symbol_id(), enum_.args().clone());
            }
            PathResolution::TraitMember(member)
                if resolution.symbol_kind() == Some(SymbolKind::TraitType) =>
            {
                match member.parent() {
                    TraitMemberParent::This(instance) => Some((
                        member.symbol_id(),
                        self.engine().intern(Ty::SelfInstance(*instance)),
                        member.args().clone(),
                    )),
                    TraitMemberParent::Named(_) => {
                        self.report_named_trait_type_projection(path.span());
                        return self.new_error_type(recovery_kind);
                    }
                }
            }
            PathResolution::UnresolvedInstanceMember(member)
                if resolution.symbol_kind() == Some(SymbolKind::TraitType) =>
            {
                Some((
                    member.trait_member_id(),
                    Ty::new_poly_var(member.instance(), self.engine()),
                    member.args().clone(),
                ))
            }
            PathResolution::ResolvedInstanceMember(member)
                if resolution.symbol_kind() == Some(SymbolKind::InstanceType) =>
            {
                use rayc_type::instance_member::get_instance_member;
                let Some(correspondence) =
                    self.engine().get_instance_member(member.symbol_id()).await
                else {
                    self.report_missing_trait_type_declaration(path.span());
                    return self.new_error_type(recovery_kind);
                };
                if self.symbol_kind(correspondence.trait_member_id()).await != SymbolKind::TraitType
                {
                    self.report_missing_trait_type_declaration(path.span());
                    return self.new_error_type(recovery_kind);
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
            | PathResolution::EffectOperation(_) => None,
        };
        if let Some((id, dictionary, args)) = projection {
            Ty::new_instance_associated(
                id,
                dictionary,
                args.interned_iter().cloned(),
                self.engine(),
            )
            .await
        } else {
            self.report_expected_value_type(path.span());
            self.new_error_type(recovery_kind)
        }
    }
}
