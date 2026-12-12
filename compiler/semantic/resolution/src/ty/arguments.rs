//! The type and given arguments of a path segment.

use itertools::Itertools as _;
use qbice::storage::intern::Interned;
use rayc_lexical::tree::RelativeSpan;
use rayc_source_file::SourceElement;
use rayc_symbol::{GlobalSymbolID, syntax::get_type_parameter_list_syntax};
use rayc_syntax::{
    Identifier,
    path::{NameWithArguments, Path, PathArguments},
};
use rayc_type::{
    poly_var::{GlobalPolyVarID, PolyVar, PolyVarID, PolyVarMap},
    subst::Subst,
    ty::{Ty, TyKind, args::Args},
};

use crate::{environment::Environment, path::PathResolution, resolver::Resolver};

/// The given parameters of a symbol and the dictionaries written for them.
struct GivenSlots<'a> {
    parameters: Option<&'a PolyVarMap>,

    /// How many leading givens are written in source, and so positional.
    explicit_count: usize,
    supplied: Vec<Option<(Path, RelativeSpan)>>,
}

impl<'a> GivenSlots<'a> {
    fn new(parameters: Option<&'a PolyVarMap>) -> Self {
        let explicit_count = parameters
            .into_iter()
            .flat_map(PolyVarMap::givens)
            .filter(|(_, parameter)| parameter.is_source())
            .count();
        let supplied = vec![None; parameters.map_or(0, PolyVarMap::given_len)];
        Self { parameters, explicit_count, supplied }
    }

    /// Returns the slot of the given parameter `name`.
    fn index_of(&self, name: &str) -> Option<usize> {
        // anonymous and generated givens have no name to find
        let id = self.parameters?.find_by_name(name)?;

        self.parameters
            .into_iter()
            .flat_map(PolyVarMap::givens)
            .position(|(parameter_id, _)| parameter_id == id)
    }

    /// Pairs each given parameter with the dictionary written for it.
    fn into_matches(self) -> impl Iterator<Item = ((PolyVarID, &'a PolyVar), Option<Path>)> {
        self.parameters
            .into_iter()
            .flat_map(PolyVarMap::givens)
            .zip(self.supplied.into_iter().map(|supplied| supplied.map(|(path, _)| path)))
    }
}

impl Environment<'_> {
    /// Returns how many of the leading type parameters of `symbol_id` explicit
    /// type arguments instantiate, or `None` when they are always inferred.
    async fn explicit_type_parameter_count(
        &self,
        symbol_id: GlobalSymbolID,
        parameters: Option<&PolyVarMap>,
    ) -> Option<usize> {
        if !self.symbol_kind(symbol_id).await.has_optional_type_parameter_list() {
            return Some(parameters.map_or(0, PolyVarMap::type_prameters_len));
        }

        if !self
            .engine()
            .get_type_parameter_list_syntax(symbol_id)
            .await
            .is_some_and(|list| list.declares_type_parameters())
        {
            return None;
        }

        Some(
            parameters
                .into_iter()
                .flat_map(PolyVarMap::type_parameters)
                .take_while(|(_, parameter)| parameter.is_source())
                .count(),
        )
    }
}

impl Resolver<'_> {
    pub(crate) fn infer_type_arguments(
        &mut self,
        env: &Environment<'_>,
        identifier: &rayc_syntax::Identifier,
        expected: impl Iterator<Item = TyKind>,
    ) -> Vec<Interned<Ty>> {
        let mut inferred = Vec::new();
        let mut errored = false;

        let mut expected_len = 0;

        for kind in expected {
            expected_len += 1;

            let ty = self.new_inference_type(kind, identifier.span()).unwrap_or_else(|| {
                errored = true;
                env.new_error_type(kind)
            });

            inferred.push(ty);
        }

        if errored {
            self.report_type_inference_not_allowed(identifier, expected_len);
        }

        inferred
    }

    async fn resolve_explicit_type_arguments(
        &mut self,
        env: &Environment<'_>,
        arguments: &PathArguments,
        expected: impl Iterator<Item = TyKind>,
    ) -> Vec<Interned<Ty>> {
        let mut resolved = Vec::new();

        let mut expected_len = 0;
        let mut provided = 0;

        for i in expected.zip_longest(arguments.type_arguments()) {
            match i {
                itertools::EitherOrBoth::Both(expected, argument) => {
                    let ty = Box::pin(self.resolve_type_term(env, &argument, expected)).await;
                    resolved.push(ty);

                    expected_len += 1;
                    provided += 1;
                }

                // user's provided is exhausted
                itertools::EitherOrBoth::Left(expected) => {
                    resolved.push(env.new_error_type(expected));
                    expected_len += 1;
                }

                // still resolved, to report errors inside the excess argument
                itertools::EitherOrBoth::Right(argument) => {
                    Box::pin(self.infer_type_term(env, &argument)).await;
                    provided += 1;
                }
            }
        }

        if provided != expected_len {
            self.report_type_argument_arity_mismatch(arguments.span(), expected_len, provided);
        }

        assert_eq!(resolved.len(), expected_len);
        resolved
    }

    async fn resolve_given_dictionary(
        &mut self,
        env: &Environment<'_>,
        path: &Path,
    ) -> Interned<Ty> {
        let Ok(resolution) = self.resolve_path(env, path).await else {
            return env.new_error_type(TyKind::Instance);
        };

        match resolution {
            PathResolution::SelfInstance(instance) => {
                env.engine().intern(Ty::SelfInstance(instance))
            }
            PathResolution::Instance(instance) => {
                env.new_instance_type(instance.symbol_id(), instance.args().clone())
            }
            PathResolution::PolyVar(poly_var_id) => {
                let ty = env.new_poly_var_type_from_id(poly_var_id);
                let actual = env.type_kind(&ty).await;
                if actual == TyKind::Instance {
                    ty
                } else {
                    self.report_type_kind_mismatch(path.span(), TyKind::Instance, actual);
                    env.new_error_type(TyKind::Instance)
                }
            }
            resolution => {
                if let Some(actual) = resolution.symbol_kind() {
                    self.report_expected_instance(path.span(), actual);
                }
                env.new_error_type(TyKind::Instance)
            }
        }
    }

    /// Resolves the given arguments `name` supplies, inferring the omitted
    /// ones.
    async fn resolve_given_arguments(
        &mut self,
        env: &Environment<'_>,
        name: &NameWithArguments,
        symbol_id: GlobalSymbolID,
        parameters: Option<&PolyVarMap>,
        subst: &mut Subst,
    ) -> Vec<Interned<Ty>> {
        let mut slots = GivenSlots::new(parameters);
        self.match_given_arguments(name, &mut slots);

        // in parameter order, as a requirement may mention earlier givens
        let mut arguments = Vec::new();
        for ((parameter_id, parameter), dictionary) in slots.into_matches() {
            let value =
                self.resolve_given_argument(env, parameter, dictionary, subst, name.span()).await;
            let id = GlobalPolyVarID::new(symbol_id, parameter_id);
            env.compose_subst(subst, &Subst::new_singleton(id, value.clone())).await;
            arguments.push(value);
        }
        arguments
    }

    /// Fills `slots` with the given arguments `name` supplies.
    fn match_given_arguments(&mut self, name: &NameWithArguments, slots: &mut GivenSlots<'_>) {
        let Some(arguments) = name.supplied_given_arguments() else { return };
        let mut next_positional = 0;
        let mut saw_named = false;

        for argument in arguments.given_arguments() {
            let Some(dictionary) = argument.dictionary() else { continue };

            if let Some(argument_name) = argument.name() {
                saw_named = true;
                if let Some(name) = argument_name.name() {
                    self.supply_named_given(slots, &name, dictionary);
                }
            } else {
                if saw_named {
                    self.report_positional_given_argument_after_named(argument.span());
                }
                self.supply_positional_given(slots, next_positional, dictionary, argument.span());
                next_positional += 1;
            }
        }
    }

    fn supply_named_given(
        &mut self,
        slots: &mut GivenSlots<'_>,
        name: &Identifier,
        dictionary: Path,
    ) {
        let Some(index) = slots.index_of(&name.kind.0) else {
            self.report_given_argument_not_found(name.kind.0.clone(), name.span);
            return;
        };
        if let Some((_, original_span)) = &slots.supplied[index] {
            self.report_duplicate_given_argument(name.kind.0.clone(), *original_span, name.span);
            return;
        }
        slots.supplied[index] = Some((dictionary, name.span));
    }

    fn supply_positional_given(
        &mut self,
        slots: &mut GivenSlots<'_>,
        index: usize,
        dictionary: Path,
        span: RelativeSpan,
    ) {
        if index < slots.explicit_count {
            slots.supplied[index] = Some((dictionary, span));
        } else {
            self.report_too_many_given_arguments(span, slots.explicit_count);
        }
    }

    /// Resolves the dictionary written for `parameter`, or infers one when
    /// none is.
    async fn resolve_given_argument(
        &mut self,
        env: &Environment<'_>,
        parameter: &PolyVar,
        dictionary: Option<Path>,
        subst: &Subst,
        span: RelativeSpan,
    ) -> Interned<Ty> {
        let requirement =
            parameter.trait_ref().expect("a given parameter must have an instance requirement");
        let expected = env.apply_subst_to_trait_ref(requirement, subst).await;

        let Some(dictionary) = dictionary else {
            return self.new_instance_inference_type(env, &expected, span).unwrap_or_else(|| {
                self.report_missing_given_argument(parameter.name().clone(), span);
                env.new_error_type(TyKind::Instance)
            });
        };

        let instance = Box::pin(self.resolve_given_dictionary(env, &dictionary)).await;
        self.require_instance_trait_ref(instance.clone(), expected, dictionary.span());
        instance
    }

    /// Resolves the arguments `name` gives `symbol_id`, inferring the ones
    /// it omits.
    pub(crate) async fn resolve_arguments(
        &mut self,
        env: &Environment<'_>,
        symbol_id: GlobalSymbolID,
        name: &NameWithArguments,
        mut subst: Subst,
    ) -> Args {
        let parameters = env.argument_parameters(symbol_id).await;
        let parameters = parameters.as_deref();
        let mut type_kinds = parameters
            .into_iter()
            .flat_map(PolyVarMap::type_parameters)
            .map(|(_, parameter)| parameter.kind());

        // Resolve the explicit type arguments and infer the rest.
        let explicit_count = env.explicit_type_parameter_count(symbol_id, parameters).await;
        let explicit_arguments = name.arguments().filter(|_| name.has_explicit_type_arguments());

        let mut resolved = match (explicit_count, explicit_arguments) {
            (Some(explicit_count), Some(arguments)) => {
                let mut resolved = self
                    .resolve_explicit_type_arguments(
                        env,
                        arguments,
                        type_kinds.by_ref().take(explicit_count),
                    )
                    .await;
                resolved.extend(self.infer_type_arguments(env, name.identifier(), type_kinds));
                resolved
            }

            (Some(_), None) => self.infer_type_arguments(env, name.identifier(), type_kinds),

            (None, explicit_arguments) => {
                if let Some(arguments) = explicit_arguments {
                    self.report_explicit_type_arguments_not_allowed(arguments.span());
                }
                self.infer_type_arguments(env, name.identifier(), type_kinds)
            }
        };

        // Given arguments are checked against requirements that mention the
        // type arguments just resolved.
        let own_subst = parameters
            .into_iter()
            .flat_map(PolyVarMap::type_parameters)
            .zip(&resolved)
            .map(|((parameter_id, _), argument)| {
                (GlobalPolyVarID::new(symbol_id, parameter_id), argument.clone())
            })
            .collect();
        env.compose_subst(&mut subst, &own_subst).await;
        resolved.extend(
            self.resolve_given_arguments(env, name, symbol_id, parameters, &mut subst).await,
        );
        env.new_args(resolved)
    }
}
