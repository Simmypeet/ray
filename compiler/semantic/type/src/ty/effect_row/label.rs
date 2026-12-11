use qbice::{Decode, Encode, Identifiable, StableHash, storage::intern::Interned};
use rayc_qbice::TrackedEngine;
use rayc_symbol::GlobalSymbolID;

use crate::{
    fold::{TyFoldable, TyFolder},
    poly_var::{GlobalPolyVarID, get_poly_var_map},
    refined::{LifetimeErased, MaybeConcrete, Refined},
    subst::{Subst, Substitutable},
    ty::{Ty, args::Args},
    variance::{Variance, VarianceMap, get_variance},
};

#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode, Identifiable,
)]
pub struct EffectLabel {
    effect_symbol_id: GlobalSymbolID,
    args: Args,
}

/// An [`EffectLabel`] with its lifetimes erased.
pub type ErasedLabel = Refined<EffectLabel, (LifetimeErased, MaybeConcrete)>;

impl TyFoldable for Interned<EffectLabel> {
    async fn fold_with(&self, folder: &mut impl TyFolder, engine: &TrackedEngine) -> Option<Self> {
        self.args.fold_with(folder, engine).await.map(|args| {
            engine.intern(EffectLabel { effect_symbol_id: self.effect_symbol_id, args })
        })
    }
}

impl TyFoldable for EffectLabel {
    async fn fold_with(&self, folder: &mut impl TyFolder, engine: &TrackedEngine) -> Option<Self> {
        self.args
            .fold_with(folder, engine)
            .await
            .map(|args| Self { effect_symbol_id: self.effect_symbol_id, args })
    }
}

impl EffectLabel {
    #[must_use]
    pub const fn new(effect_symbol_id: GlobalSymbolID, args: Args) -> Self {
        Self { effect_symbol_id, args }
    }

    #[must_use]
    pub fn contains_error(&self) -> bool { self.args.contains_error() }

    /// Returns the label of the effect `effect_symbol_id` instantiated with
    /// `substitution`.
    pub async fn instantiated(
        effect_symbol_id: GlobalSymbolID,
        substitution: &Subst,
        engine: &TrackedEngine,
    ) -> Interned<Self> {
        // The effect applied to its own parameters.
        let parameters = engine.get_poly_var_map(effect_symbol_id).await;
        let arguments = Args::new(
            parameters.iter().map(|(parameter_id, _)| {
                Ty::new_poly_var(GlobalPolyVarID::new(effect_symbol_id, parameter_id), engine)
            }),
            engine,
        );
        let label = engine.intern(Self::new(effect_symbol_id, arguments));

        label.apply_subst_or_clone(substitution, engine).await
    }

    #[must_use]
    pub const fn effect_symbol_id(&self) -> GlobalSymbolID { self.effect_symbol_id }

    #[must_use]
    pub const fn arguments(&self) -> &Args { &self.args }

    #[must_use]
    pub fn has_arguments(&self) -> bool { !self.args.is_empty() }

    /// Returns whether the label is closed and has no place for a lifetime,
    /// so two labels of its instance always agree.
    #[must_use]
    pub fn is_plain(&self) -> bool { self.args.iter().all(Ty::is_plain) }

    /// Returns each argument with the variance of its position.
    pub fn arguments_with_variance<'a>(
        &'a self,
        effect_variances: &'a VarianceMap,
    ) -> impl Iterator<Item = (&'a Interned<Ty>, Variance)> {
        self.args
            .interned_iter()
            .enumerate()
            .map(move |(index, arg)| (arg, effect_variances.get_by_index(index)))
    }

    /// Returns each argument's variance within an `ambient` position, querying
    /// the effect's variances only when they can matter.
    pub async fn arguments_with_ambient_variance(
        &self,
        ambient: Variance,
        engine: &TrackedEngine,
    ) -> impl Iterator<Item = (&Interned<Ty>, Variance)> {
        let effect_variances = match ambient {
            Variance::Covariant | Variance::Contravariant => {
                Some(engine.get_variance(self.effect_symbol_id).await)
            }
            Variance::Invariant | Variance::Bivariant => None,
        };

        self.args.interned_iter().enumerate().map(move |(index, arg)| {
            let variance = effect_variances
                .as_ref()
                .map_or(ambient, |variances| ambient.xform(variances.get_by_index(index)));
            (arg, variance)
        })
    }

    #[must_use]
    pub fn contains_non_lifetime_inference(&self) -> bool {
        self.args.interned_iter().any(|arg| arg.contains_non_lifetime_inference())
    }

    #[must_use]
    pub fn structural_match<'a>(
        &'a self,
        other: &'a Self,
    ) -> Option<impl Iterator<Item = (&'a Interned<Ty>, &'a Interned<Ty>)>> {
        (self.effect_symbol_id == other.effect_symbol_id)
            .then(|| self.args.structural_match(&other.args))
            .flatten()
    }
}
