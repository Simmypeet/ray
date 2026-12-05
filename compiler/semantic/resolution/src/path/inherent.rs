//! Members of the inherent implementations of a type, `Vector.new`.

use qbice::storage::intern::Interned;
use rayc_semantic_element::implementation::{get_implementation, get_inherent_impls};
use rayc_symbol::{GlobalSymbolID, member::get_member_by_name, parent::get_parent_global};
use rayc_syntax::path::NameWithArguments;
use rayc_type::{
    subst::{Subst, Substitutable},
    ty::{Ty, args::Args},
};

use super::{PathResolution, substitution};
use crate::{WfCheck, environment::Environment, resolver::Resolver};

/// A definition of an inherent implementation, used as a member of a type.
#[derive(Debug, Clone)]
pub struct ImplMember {
    impl_id: GlobalSymbolID,
    impl_args: Args,
    symbol_id: GlobalSymbolID,
    args: Args,
}

impl ImplMember {
    #[must_use]
    pub const fn impl_id(&self) -> GlobalSymbolID { self.impl_id }

    #[must_use]
    pub const fn symbol_id(&self) -> GlobalSymbolID { self.symbol_id }

    /// Builds the substitution for the implementation and the definition.
    pub async fn substitution(&self, engine: &rayc_qbice::TrackedEngine) -> Subst {
        let mut subst = substitution(self.impl_id, &self.impl_args, engine).await;
        subst.compose(&substitution(self.symbol_id, &self.args, engine).await, engine).await;
        subst
    }
}

impl Resolver<'_> {
    /// Instantiates the inherent member `symbol_id` used through `self_ty`,
    /// whose arguments the implementation's self type must determine.
    pub async fn resolve_impl_member(
        &mut self,
        env: &Environment<'_>,
        self_ty: Interned<Ty>,
        symbol_id: GlobalSymbolID,
        name: &NameWithArguments,
    ) -> ImplMember {
        let impl_id = env
            .engine()
            .get_parent_global(symbol_id)
            .await
            .expect("an impl def should have its implementation as parent");

        // the self type determines every argument, the given ones too
        let impl_parameters = env.argument_parameters(impl_id).await;
        let kinds = impl_parameters
            .iter()
            .flat_map(|parameters| parameters.iter().map(|(_, parameter)| parameter.kind()));

        let impl_args = self.infer_type_arguments(env, name.identifier(), kinds);
        let impl_args = env.new_args(impl_args);

        let inherited = substitution(impl_id, &impl_args, env.engine()).await;
        let implementation = env.engine().get_implementation(impl_id).await;
        let impl_self_ty =
            implementation.self_ty().apply_subst_or_clone(&inherited, env.engine()).await;

        self.require_impl_self_type(self_ty, impl_self_ty, name.identifier().span);

        let args = self.resolve_arguments(env, symbol_id, name, inherited).await;
        let member = ImplMember { impl_id, impl_args, symbol_id, args };

        let subst = member.substitution(env.engine()).await;
        self.require_wf_check(WfCheck::new(impl_id, subst.clone(), name.span()));
        self.require_wf_check(WfCheck::new(symbol_id, subst, name.span()));

        member
    }
}

impl Environment<'_> {
    /// Returns the type `resolution` names, if it is a struct or an enum.
    pub(super) fn adt_type(&self, resolution: &PathResolution) -> Option<Interned<Ty>> {
        match resolution {
            PathResolution::Struct(struct_) => {
                Some(self.new_struct_type(struct_.symbol_id(), struct_.args().clone()))
            }
            PathResolution::Enum(enum_) => {
                Some(self.new_enum_type(enum_.symbol_id(), enum_.args().clone()))
            }
            PathResolution::Def(_)
            | PathResolution::ExternDef(_)
            | PathResolution::Module(_)
            | PathResolution::Effect(_)
            | PathResolution::Trait(_)
            | PathResolution::Marker(_)
            | PathResolution::Variant(_)
            | PathResolution::Instance(_)
            | PathResolution::PolyVar(_)
            | PathResolution::SelfInstance(_)
            | PathResolution::TraitMember(_)
            | PathResolution::ResolvedInstanceMember(_)
            | PathResolution::UnresolvedInstanceMember(_)
            | PathResolution::EffectOperation(_)
            | PathResolution::ImplMember(_) => None,
        }
    }
}

/// Finds the member `name` declared by an inherent implementation of
/// `adt_id`, the first one when several declare it.
pub async fn find_inherent_member(
    engine: &rayc_qbice::TrackedEngine,
    adt_id: GlobalSymbolID,
    name: &str,
) -> Option<GlobalSymbolID> {
    for impl_id in engine.get_inherent_impls(adt_id).await.iter().copied() {
        if let Some(member_id) = engine.get_member_by_name(impl_id, name).await {
            return Some(member_id);
        }
    }

    None
}
