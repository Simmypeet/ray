use std::fmt::{self, Display};

use qbice::{Decode, Encode, Identifiable, Query, StableHash, storage::intern::Interned};
use rayc_qbice::TrackedEngine;
use rayc_symbol::{
    GlobalSymbolID,
    core_item::{CoreItem, get_core_item},
    name::get_qualified_name,
};

use crate::{
    fold::{TyFoldable, TyFolder},
    poly_var::{build_subst_from_args, get_poly_var_map},
    subst::Substitutable,
    ty::{Ty, TyDisplay, application::View as ApplicationView, args::Args},
};

/// A reference to a trait together with its type arguments.
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode, Identifiable,
)]
pub struct TraitRef {
    trait_id: GlobalSymbolID,
    args: Args,
}

impl TraitRef {
    #[must_use]
    pub const fn new(trait_id: GlobalSymbolID, args: Args) -> Self { Self { trait_id, args } }

    #[must_use]
    pub const fn trait_id(&self) -> GlobalSymbolID { self.trait_id }

    #[must_use]
    pub const fn args(&self) -> &Args { &self.args }

    /// Returns the argument when there's exactly one, as for a trait of a
    /// single type.
    #[must_use]
    pub fn single_argument(&self) -> Option<&Interned<Ty>> {
        let mut args = self.args.interned_iter();
        let argument = args.next()?;
        args.next().is_none().then_some(argument)
    }

    /// Whether any argument recursively contains an inference variable.
    #[must_use]
    pub fn contains_inference(&self) -> bool { self.args.contains_inference() }

    /// Returns whether an argument mentions an inference variable that is not
    /// a lifetime; see [`Ty::contains_non_lifetime_inference`].
    #[must_use]
    pub fn contains_non_lifetime_inference(&self) -> bool {
        self.args.iter().any(Ty::contains_non_lifetime_inference)
    }

    /// Whether any argument mentions a polymorphic variable.
    #[must_use]
    pub fn contains_poly_var(&self) -> bool { self.args.iter().any(Ty::contains_poly_var) }

    /// Whether any argument recursively contains an error type.
    #[must_use]
    pub fn contains_error(&self) -> bool { self.args.contains_error() }

    /// Renders the trait reference as written in source, with the qualified
    /// name of the trait, such as `main.Show[List[int32]]`.
    pub async fn display<'x>(&'x self, engine: &TrackedEngine) -> TraitRefDisplay<'x> {
        let name = engine.get_qualified_name(self.trait_id).await;
        let mut args = Vec::with_capacity(self.args.len());
        for arg in self.args.iter() {
            args.push(arg.display(engine).await);
        }

        TraitRefDisplay { name, args }
    }
}

/// A trait reference with the names it mentions, ready to be formatted.
#[derive(Debug)]
pub struct TraitRefDisplay<'x> {
    name: String,
    args: Vec<TyDisplay<'x>>,
}

impl Display for TraitRefDisplay<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}[", self.name)?;
        for (index, arg) in self.args.iter().enumerate() {
            if index > 0 {
                f.write_str(", ")?;
            }
            write!(f, "{arg}")?;
        }
        f.write_str("]")
    }
}

/// Retrieves the trait reference represented by an instance symbol. The value
/// is absent when the trait reference cannot be resolved.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode, Query,
)]
#[value(Option<TraitRef>)]
#[extend(by_val, name = get_instance_trait_ref)]
pub struct InstanceTraitRefKey {
    /// A `SymbolKind::Instance` symbol.
    pub symbol_id: GlobalSymbolID,
}

/// Retrieves the trait reference of an instance symbol, normalized by the
/// instance's own given equalities. The instance's givens depend on
/// [`InstanceTraitRefKey`], so the normalized head is a query of its own.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode, Query,
)]
#[value(Option<TraitRef>)]
#[extend(by_val, name = get_normalized_instance_trait_ref)]
pub struct NormalizedInstanceTraitRefKey {
    /// A `SymbolKind::Instance` symbol.
    pub symbol_id: GlobalSymbolID,
}

/// Why a type has no known trait reference as an instance.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum InstanceTraitRefError {
    /// The type is an inference variable, which may still be solved to an
    /// instance.
    Inference,

    /// The type is not an instance.
    NotInstance,

    /// The type is an instance whose trait reference cannot be resolved,
    /// which is recovery from an invalid instance declaration.
    Unresolved,
}

impl Ty {
    /// Returns the trait reference that this instance implements.
    pub async fn instance_trait_ref(
        &self,
        engine: &TrackedEngine,
    ) -> Result<TraitRef, InstanceTraitRefError> {
        let core_trait_ref = async |item, arg: &Interned<Self>| {
            TraitRef::new(engine.get_core_item(item).await, Args::new([arg.clone()], engine))
        };

        match self {
            Self::Inference(_) => Err(InstanceTraitRefError::Inference),
            Self::SelfInstance(instance) => Ok(instance.trait_ref(engine).await),
            Self::PolyVar(id) => engine
                .get_poly_var_map(id.parent_id())
                .await
                .trait_ref_of(id.id())
                .cloned()
                .ok_or(InstanceTraitRefError::Unresolved),
            Self::Application(application) => match application.view() {
                ApplicationView::DefInstance(closure) => {
                    Ok(core_trait_ref(CoreItem::DefTrait, closure).await)
                }
                ApplicationView::Instance(instance) => {
                    let head = engine
                        .get_instance_trait_ref(instance.symbol_id())
                        .await
                        .ok_or(InstanceTraitRefError::Unresolved)?;
                    let subst =
                        engine.build_subst_from_args(instance.symbol_id(), instance.args()).await;
                    Ok(head.apply_subst_or_clone(&subst, engine).await)
                }
                ApplicationView::NoOpDropInstance(no_op) => {
                    Ok(core_trait_ref(CoreItem::DropTrait, no_op).await)
                }
                ApplicationView::TupleDropInstance(instance) => {
                    Ok(core_trait_ref(CoreItem::DropTrait, instance.tuple()).await)
                }
                ApplicationView::ClosureDropInstance(instance) => {
                    Ok(core_trait_ref(CoreItem::DropTrait, instance.closure()).await)
                }
                ApplicationView::GeneratedAdtDropInstance(instance) => {
                    Ok(core_trait_ref(CoreItem::DropTrait, instance.nominal()).await)
                }
                ApplicationView::CoroutineInstance(coroutine) => {
                    Ok(core_trait_ref(CoreItem::CoroutineTrait, coroutine).await)
                }
                ApplicationView::ContinuationDefInstance(instance) => {
                    Ok(core_trait_ref(CoreItem::DefTrait, instance.continuation()).await)
                }
                ApplicationView::CoroutineDropInstance(instance) => {
                    Ok(core_trait_ref(CoreItem::DropTrait, instance.coroutine()).await)
                }
                ApplicationView::DefCoroutine(_)
                | ApplicationView::TraitDefCoroutine(_)
                | ApplicationView::ClosureCoroutine(_)
                | ApplicationView::Primitive(_)
                | ApplicationView::Tuple(_)
                | ApplicationView::Pointer(_)
                | ApplicationView::Reference(_)
                | ApplicationView::Struct(_)
                | ApplicationView::Enum(_)
                | ApplicationView::InstanceAssociated(_)
                | ApplicationView::Closure(_)
                | ApplicationView::Error => Err(InstanceTraitRefError::NotInstance),
            },
            Self::EffectRow2(_) | Self::EffectRow(_) | Self::Lifetime(_) => {
                Err(InstanceTraitRefError::NotInstance)
            }
        }
    }
}

impl TyFoldable for TraitRef {
    async fn fold_with(
        &self,
        folder: &mut impl TyFolder,
        engine: &rayc_qbice::TrackedEngine,
    ) -> Option<Self> {
        self.args.fold_with(folder, engine).await.map(|args| Self::new(self.trait_id, args))
    }
}
