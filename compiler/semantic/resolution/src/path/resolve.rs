//! Resolves a path segment by segment, from the site the path is written at.

use rayc_lexical::tree::RelativeSpan;
use rayc_semantic_element::implementation::ImplHead;
use rayc_source_file::SourceElement;
use rayc_symbol::{GlobalSymbolID, symbol_kind::SymbolKind};
use rayc_syntax::path::{NameWithArguments, Path, PathRoot, PathSegment};
use rayc_type::{
    accessibility::is_symbol_accessible_from,
    subst::Subst,
    trait_ref::TraitRef,
    ty::{Ty, TyKind, args::Args, self_instance::SelfInstance},
};

use super::{
    Def, Effect, EffectOperation, Enum, ExternDef, Instance, Module, PathResolution,
    PathResolutionError, ResolvedInstanceMember, Struct, TraitMember, TraitMemberParent,
    UnresolvedInstanceMember, Variant, find_inherent_member,
};
use crate::{WfCheck, environment::Environment, resolver::Resolver};

/// What the segment after a resolved one is looked up in.
struct Scope {
    symbol_id: GlobalSymbolID,

    /// The substitution a member inherits from the scope.
    inherited: Subst,
}

impl Resolver<'_> {
    /// Resolves a path and requires its final symbol to be a trait.
    pub async fn resolve_trait_path(
        &mut self,
        env: &Environment<'_>,
        path: &Path,
    ) -> Result<TraitRef, PathResolutionError> {
        let resolution = self.resolve_path(env, path).await?;

        match resolution {
            PathResolution::Trait(trait_ref) => Ok(trait_ref),
            resolution => {
                if let Some(actual) = resolution.symbol_kind() {
                    self.report_expected_trait(path.span(), actual);
                }
                Err(PathResolutionError::UnexpectedSymbolKind)
            }
        }
    }

    /// Resolves a path and requires its final symbol to be a marker.
    pub async fn resolve_marker_path(
        &mut self,
        env: &Environment<'_>,
        path: &Path,
    ) -> Result<GlobalSymbolID, PathResolutionError> {
        let resolution = self.resolve_path(env, path).await?;

        match resolution {
            PathResolution::Marker(marker_id) => Ok(marker_id),
            resolution => {
                if let Some(actual) = resolution.symbol_kind() {
                    self.report_expected_marker(path.span(), actual);
                }
                Err(PathResolutionError::UnexpectedSymbolKind)
            }
        }
    }

    /// Resolves a path and requires its final symbol to be an effect.
    pub async fn resolve_effect_path(
        &mut self,
        env: &Environment<'_>,
        path: &Path,
    ) -> Result<Effect, PathResolutionError> {
        let resolution = self.resolve_path(env, path).await?;

        match resolution {
            PathResolution::Effect(effect) => Ok(effect),
            resolution => {
                if let Some(actual) = resolution.symbol_kind() {
                    self.report_expected_effect(path.span(), actual);
                }
                Err(PathResolutionError::UnexpectedSymbolKind)
            }
        }
    }

    /// Resolves a path to a strongly typed semantic result.
    pub async fn resolve_path(
        &mut self,
        env: &Environment<'_>,
        path: &Path,
    ) -> Result<PathResolution, PathResolutionError> {
        let mut resolution = match path.root() {
            Some(PathRoot::Segment(first)) => self.resolve_path_segment(env, &first, None).await?,
            Some(PathRoot::This(keyword)) => {
                let Some(instance) = env.self_instance().await else {
                    self.report_invalid_this_path(keyword.span());
                    return Err(PathResolutionError::UnexpectedSymbolKind);
                };
                PathResolution::SelfInstance(instance)
            }
            Some(root @ (PathRoot::Target(_) | PathRoot::Super(_))) => {
                let Some(module_id) = env.find_module_path_root(&root).await else {
                    self.report_super_path_in_root_module(root.span());
                    return Err(PathResolutionError::SymbolNotFound);
                };
                PathResolution::Module(Module::new(module_id))
            }
            None => return Err(PathResolutionError::MissingIdentifier),
        };

        // Once a segment is reported as inaccessible, its members are not
        // reported again.
        let mut accessible = match path.root() {
            Some(PathRoot::Segment(first)) => {
                self.check_accessibility(env, &resolution, &first).await
            }
            Some(PathRoot::This(_) | PathRoot::Target(_) | PathRoot::Super(_)) | None => true,
        };
        for part in path.rest() {
            // the parser reported the `.` without a segment
            let Some(segment) = part.segment() else {
                return Err(PathResolutionError::MissingIdentifier);
            };
            resolution = self.resolve_path_segment(env, &segment, Some(resolution)).await?;

            if accessible {
                accessible = self.check_accessibility(env, &resolution, &segment).await;
            }
        }

        Ok(resolution)
    }

    /// Checks that the symbol `segment` resolves to is accessible from the
    /// site, reporting it otherwise.
    async fn check_accessibility(
        &mut self,
        env: &Environment<'_>,
        resolution: &PathResolution,
        segment: &PathSegment,
    ) -> bool {
        // A polymorphic variable or the enclosing trait dictionary is always
        // accessible where it can be named.
        let Some(symbol_id) = resolution.global_id() else { return true };

        if env.engine().is_symbol_accessible_from(symbol_id, env.site()).await {
            return true;
        }

        let span = segment.identifier().map_or_else(|| segment.span(), |x| x.span);
        self.report_inaccessible_symbol(symbol_id, span);
        false
    }

    async fn resolve_path_segment(
        &mut self,
        env: &Environment<'_>,
        segment: &PathSegment,
        previous: Option<PathResolution>,
    ) -> Result<PathResolution, PathResolutionError> {
        let Some(name) = segment.name_with_arguments() else {
            return Err(PathResolutionError::MissingIdentifier);
        };
        let identifier = name.identifier();

        let (symbol_id, inherited) = if let Some(previous) = previous.as_ref() {
            let scope = self.member_scope(env, previous, segment).await?;
            let symbol_id =
                self.find_member(env, previous, scope.symbol_id, &identifier.kind.0).await;
            (symbol_id, scope.inherited)
        } else {
            if let Some(poly_var_id) = env.search_poly_var(&identifier.kind.0) {
                if segment.arguments().is_some() {
                    self.report_explicit_type_arguments_not_allowed(segment.span());
                }
                return Ok(PathResolution::PolyVar(poly_var_id));
            }
            (env.find_path_symbol(None, &identifier.kind.0).await, Subst::new_empty())
        };

        let Some(symbol_id) = symbol_id else {
            self.report_path_segment_not_found(identifier.clone());
            return Err(PathResolutionError::SymbolNotFound);
        };

        let symbol_kind = env.symbol_kind(symbol_id).await;

        if symbol_kind == SymbolKind::ImplDef {
            let self_ty = previous
                .as_ref()
                .and_then(|previous| env.adt_type(previous))
                .expect("ImplDef can only be accsed if have the `previous` is some ADT");
            let member = self.resolve_impl_member(env, self_ty, symbol_id, &name).await;
            Ok(PathResolution::ImplMember(member))
        } else {
            let args = self.resolve_arguments(env, symbol_id, &name, inherited).await;
            let resolution =
                self.resolve_member(env, previous, symbol_kind, symbol_id, args).await?;
            self.emit_predicate_obligations(
                env,
                &resolution,
                symbol_kind,
                symbol_id,
                segment.span(),
            )
            .await;

            Ok(resolution)
        }
    }

    /// Returns the scope the segment after `previous` is looked up in.
    async fn member_scope(
        &mut self,
        env: &Environment<'_>,
        previous: &PathResolution,
        segment: &PathSegment,
    ) -> Result<Scope, PathResolutionError> {
        // an instance variable or `this` has the members of its trait
        let trait_scope = if let PathResolution::PolyVar(id) = previous {
            // read the in-progress map rather than query the declaration being
            // built
            let Some(trait_ref) = env.poly_var_trait_ref(*id).await else {
                self.report_type_kind_mismatch(
                    segment.span(),
                    TyKind::Instance,
                    TyKind::Star, /* REVIEW: shouldn't we trieive the actual poly var kind? */
                );
                return Err(PathResolutionError::UnexpectedSymbolKind);
            };
            Some(PathResolution::Trait(trait_ref))
        } else if let PathResolution::SelfInstance(instance) = previous {
            Some(PathResolution::Trait(instance.trait_ref(env.engine()).await))
        } else {
            None
        };
        let scope = trait_scope.as_ref().unwrap_or(previous);
        let symbol_id = scope.global_id().expect("should have");

        // member requirements may refer to the scope's polymorphic variables
        let mut inherited = scope.substitution(env.engine()).await;
        if let (PathResolution::PolyVar(id), Some(PathResolution::Trait(trait_ref))) =
            (previous, &trait_scope)
        {
            inherited.insert(
                SelfInstance::new(trait_ref.trait_id()),
                Ty::new_poly_var(*id, env.engine()),
            );
        }

        Ok(Scope { symbol_id, inherited })
    }

    /// Finds the member `name` of `scope_id`, which `previous` resolves to.
    async fn find_member(
        &mut self,
        env: &Environment<'_>,
        previous: &PathResolution,
        scope_id: GlobalSymbolID,
        name: &str,
    ) -> Option<GlobalSymbolID> {
        if let Some(symbol_id) = env.find_path_symbol(Some(scope_id), name).await {
            return Some(symbol_id);
        }

        if self.infers() && previous.is_adt() {
            return find_inherent_member(env.engine(), ImplHead::Adt(scope_id), name).await;
        }

        None
    }

    /// Instantiates the definition `symbol_id` for a use at `name`, with the
    /// type arguments it supplies and the rest inferred, and requires its
    /// where clause.
    pub async fn instantiate_def(
        &mut self,
        env: &Environment<'_>,
        symbol_id: GlobalSymbolID,
        name: &NameWithArguments,
    ) -> Def {
        let args = self.resolve_arguments(env, symbol_id, name, Subst::new_empty()).await;
        let def = Def::new(symbol_id, args);

        let subst = def.substitution(env.engine()).await;
        self.require_wf_check(WfCheck::new(symbol_id, subst, name.span()));

        def
    }

    async fn emit_predicate_obligations(
        &mut self,
        env: &Environment<'_>,
        resolution: &PathResolution,
        symbol_kind: SymbolKind,
        symbol_id: GlobalSymbolID,
        span: RelativeSpan,
    ) {
        if !symbol_kind.has_where_clause() {
            return;
        }

        // Defer querying the clause so resolving a declaration can require its
        // own instantiated contract without recursively querying the
        // clause being built.
        let subst = resolution.substitution(env.engine()).await;
        self.require_wf_check(WfCheck::new(symbol_id, subst, span));
    }

    async fn resolve_member(
        &mut self,
        env: &Environment<'_>,
        previous: Option<PathResolution>,
        symbol_kind: SymbolKind,
        symbol_id: GlobalSymbolID,
        args: Args,
    ) -> Result<PathResolution, PathResolutionError> {
        match symbol_kind {
            SymbolKind::Def => Ok(PathResolution::Def(Def::new(symbol_id, args))),
            SymbolKind::ExternDef => Ok(PathResolution::ExternDef(ExternDef::new(symbol_id))),
            SymbolKind::Module => Ok(PathResolution::Module(Module::new(symbol_id))),
            SymbolKind::Effect => Ok(PathResolution::Effect(Effect::new(symbol_id, args))),
            SymbolKind::Trait => Ok(PathResolution::Trait(TraitRef::new(symbol_id, args))),
            SymbolKind::Instance => Ok(PathResolution::Instance(Instance::new(symbol_id, args))),
            SymbolKind::Marker => Ok(PathResolution::Marker(symbol_id)),
            SymbolKind::Struct => Ok(PathResolution::Struct(Struct::new(symbol_id, args))),
            SymbolKind::Enum => Ok(PathResolution::Enum(Enum::new(symbol_id, args))),
            SymbolKind::Variant => {
                let Some(PathResolution::Enum(parent)) = previous else {
                    unreachable!("a variant should be resolved through its parent enum")
                };
                Ok(PathResolution::Variant(Variant::new(parent, symbol_id)))
            }
            SymbolKind::MarkerImplementation | SymbolKind::Impl | SymbolKind::ImplDef => {
                Err(PathResolutionError::UnexpectedSymbolKind)
            }
            SymbolKind::EffectOperation => {
                let Some(PathResolution::Effect(effect)) = previous else {
                    unreachable!("an effect operation should be resolved through its parent effect")
                };
                Ok(PathResolution::EffectOperation(EffectOperation::new(effect, symbol_id)))
            }
            SymbolKind::InstanceDef | SymbolKind::InstanceType => {
                let Some(PathResolution::Instance(instance)) = previous else {
                    return Err(PathResolutionError::UnexpectedSymbolKind);
                };
                let instance = env.new_instance_type(instance.symbol_id(), instance.args().clone());
                Ok(PathResolution::ResolvedInstanceMember(ResolvedInstanceMember::new(
                    instance,
                    symbol_kind,
                    symbol_id,
                    args,
                )))
            }
            SymbolKind::TraitDef | SymbolKind::TraitType => match previous {
                Some(PathResolution::Trait(trait_ref)) => {
                    Ok(PathResolution::TraitMember(TraitMember::new(
                        TraitMemberParent::Named(trait_ref),
                        symbol_kind,
                        symbol_id,
                        args,
                    )))
                }
                Some(PathResolution::SelfInstance(instance)) => {
                    Ok(PathResolution::TraitMember(TraitMember::new(
                        TraitMemberParent::This(instance),
                        symbol_kind,
                        symbol_id,
                        args,
                    )))
                }
                Some(PathResolution::PolyVar(poly_var_id)) => {
                    Ok(PathResolution::UnresolvedInstanceMember(UnresolvedInstanceMember::new(
                        poly_var_id,
                        env.poly_var_trait_ref(poly_var_id)
                            .await
                            .expect("resolved dictionary trait"),
                        symbol_kind,
                        symbol_id,
                        args,
                    )))
                }
                Some(
                    PathResolution::Def(_)
                    | PathResolution::ExternDef(_)
                    | PathResolution::Module(_)
                    | PathResolution::Effect(_)
                    | PathResolution::Instance(_)
                    | PathResolution::Marker(_)
                    | PathResolution::Struct(_)
                    | PathResolution::Enum(_)
                    | PathResolution::Variant(_)
                    | PathResolution::TraitMember(_)
                    | PathResolution::ResolvedInstanceMember(_)
                    | PathResolution::UnresolvedInstanceMember(_)
                    | PathResolution::EffectOperation(_)
                    | PathResolution::ImplMember(_),
                )
                | None => Err(PathResolutionError::UnexpectedSymbolKind),
            },
        }
    }
}
