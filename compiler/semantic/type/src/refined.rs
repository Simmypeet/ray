//! Values that carry a proof of a property in their type.

use std::{marker::PhantomData, ops::Deref};

use qbice::{Decode, Encode, Identifiable, StableHash, storage::intern::Interned};
use rayc_qbice::TrackedEngine;
use rayc_symbol::GlobalSymbolID;

use crate::{
    fold::{TyFoldable, TyFolder},
    poly_var::{GlobalPolyVarID, get_poly_var_map},
    subst::{Subst, Var},
    ty::{Ty, lifetime::Lifetime},
};

/// A `T` with one marker per property it is known to have.
///
/// Only the operation that establishes a property builds its witness.
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode, Identifiable)]
pub struct Refined<T, LtErasure = MaybeLifetimeErased, Concreteness = MaybeConcrete>(
    T,
    PhantomData<LtErasure>,
    PhantomData<Concreteness>,
);

impl<T: Clone, LtErasure, Concreteness> Clone for Refined<T, LtErasure, Concreteness> {
    fn clone(&self) -> Self { Self(self.0.clone(), PhantomData, PhantomData) }
}

impl<T: Copy, LtErasure, Concreteness> Copy for Refined<T, LtErasure, Concreteness> {}

macro_rules! markers {
    ($($(#[$attr:meta])* $name:ident;)*) => {$(
        $(#[$attr])*
        #[derive(
            Debug,
            Clone,
            Copy,
            PartialEq,
            Eq,
            PartialOrd,
            Ord,
            Hash,
            StableHash,
            Encode,
            Decode,
            Identifiable,
        )]
        pub struct $name;
    )*};
}

markers! {
    /// Every lifetime in the value is [`Lifetime::Erased`].
    LifetimeErased;

    /// The value may have lifetimes other than [`Lifetime::Erased`].
    MaybeLifetimeErased;

    /// The value has no variables of any kind or unreduced projections.
    Concrete;

    /// The value may have variables or unreduced projections.
    MaybeConcrete;
}

/// A property that every part of a value with it also has.
///
/// Holds only while each `TyFoldable` impl visits every type it can reach.
pub trait Hereditary: sealed::Sealed {}

mod sealed {
    pub trait Sealed {}
}

impl sealed::Sealed for LifetimeErased {}
impl sealed::Sealed for MaybeLifetimeErased {}
impl sealed::Sealed for Concrete {}
impl sealed::Sealed for MaybeConcrete {}

impl Hereditary for LifetimeErased {}
impl Hereditary for MaybeLifetimeErased {}
impl Hereditary for Concrete {}
impl Hereditary for MaybeConcrete {}

impl<T> Refined<T> {
    /// Wraps `value` with no property known.
    #[must_use]
    pub const fn new(value: T) -> Self { Self(value, PhantomData, PhantomData) }
}

impl<T, LtErasure, Concreteness> Refined<T, LtErasure, Concreteness> {
    #[must_use]
    pub fn into_inner(self) -> T { self.0 }

    /// Borrows the value, keeping its properties.
    #[must_use]
    pub const fn by_ref(&self) -> Refined<&T, LtErasure, Concreteness> {
        Refined(&self.0, PhantomData, PhantomData)
    }
}

impl<'a, T: ?Sized, LtErasure: Hereditary, Concreteness: Hereditary>
    Refined<&'a T, LtErasure, Concreteness>
{
    /// Narrows to the part `pick` returns.
    ///
    /// Being generic over `'x`, `pick` can only return a part of its argument
    /// (or something it leaks).
    pub fn project<U: ?Sized>(
        self,
        pick: impl for<'x> FnOnce(&'x T) -> &'x U,
    ) -> Refined<&'a U, LtErasure, Concreteness> {
        Refined(pick(self.0), PhantomData, PhantomData)
    }
}

impl<T: ?Sized + 'static, LtErasure: Hereditary, Concreteness: Hereditary>
    Refined<&T, LtErasure, Concreteness>
{
    /// Runs `scope` with a [`WitnessAndVal`] that refines the parts of this
    /// value.
    pub fn with_witness<R>(
        self,
        scope: impl for<'x> FnOnce(WitnessAndVal<'x, T, LtErasure, Concreteness>) -> R,
    ) -> R {
        scope(WitnessAndVal::new(self))
    }

    /// Like [`Self::with_witness`], with an async `scope`.
    pub async fn with_witness_async<R>(
        self,
        scope: impl for<'x> AsyncFnOnce(WitnessAndVal<'x, T, LtErasure, Concreteness>) -> R,
    ) -> R {
        scope(WitnessAndVal::new(self)).await
    }
}

/// A refined value whose borrows of `'x` reach only its own parts.
///
/// The value and the brand share one lifetime, so an async scope's future can
/// still be proven `Send`.
#[derive(Debug)]
pub struct WitnessAndVal<'x, T: ?Sized, LtErasure, Concreteness> {
    value: Refined<&'x T, LtErasure, Concreteness>,
    witness: Witness<'x, LtErasure, Concreteness>,
}

impl<T: ?Sized, LtErasure, Concreteness> Clone for WitnessAndVal<'_, T, LtErasure, Concreteness> {
    fn clone(&self) -> Self { *self }
}

impl<T: ?Sized, LtErasure, Concreteness> Copy for WitnessAndVal<'_, T, LtErasure, Concreteness> {}

impl<'x, T: ?Sized, LtErasure: Hereditary, Concreteness: Hereditary>
    WitnessAndVal<'x, T, LtErasure, Concreteness>
{
    const fn new(value: Refined<&'x T, LtErasure, Concreteness>) -> Self {
        Self { value, witness: Witness::new() }
    }

    #[must_use]
    pub const fn into_parts(
        self,
    ) -> (Refined<&'x T, LtErasure, Concreteness>, Witness<'x, LtErasure, Concreteness>) {
        (self.value, self.witness)
    }
}

/// A refined value whose borrows of `'x` reach only its own parts.
///
/// The value and the brand share one lifetime, so an async scope's future can
/// still be proven `Send`.
#[derive(Debug)]
pub struct Witness<'x, LtErasure, Concreteness> {
    // invariant: a covariant brand could shrink to a local borrow
    brand: PhantomData<fn(&'x ()) -> &'x ()>,
    properties: PhantomData<(LtErasure, Concreteness)>,
}

impl<LtErasure, Concreteness> Clone for Witness<'_, LtErasure, Concreteness> {
    fn clone(&self) -> Self { *self }
}

impl<LtErasure, Concreteness> Copy for Witness<'_, LtErasure, Concreteness> {}

impl<'x, LtErasure: Hereditary, Concreteness: Hereditary> Witness<'x, LtErasure, Concreteness> {
    const fn new() -> Self { Self { brand: PhantomData, properties: PhantomData } }

    #[must_use]
    pub const fn part<U: ?Sized>(self, part: &'x U) -> Refined<&'x U, LtErasure, Concreteness> {
        Refined(part, PhantomData, PhantomData)
    }
}

/// A witness refines nothing made inside or outside its scope.
///
/// ```compile_fail,E0597
/// use rayc_type::refined::Refined;
///
/// Refined::new(1u32).by_ref().with_witness(|witness| {
///     let local = 2u32;
///     let _ = witness.part(&local);
/// });
/// ```
///
/// ```compile_fail,E0597
/// use rayc_type::refined::Refined;
///
/// let outside = 2u32;
/// Refined::new(1u32).by_ref().with_witness(|witness| {
///     let _ = witness.part(&outside);
/// });
/// ```
///
/// ```
/// use rayc_type::refined::Refined;
///
/// Refined::new((1u32, 2u32)).by_ref().with_witness(|witness| {
///     let _ = witness.part(&witness.value().1);
/// });
/// ```
#[cfg(doctest)]
pub struct WitnessBrandIsInvariant;

impl<'a, T, LtErasure: Hereditary, Concreteness: Hereditary>
    Refined<&'a [T], LtErasure, Concreteness>
{
    #[must_use]
    pub fn iter(self) -> impl ExactSizeIterator<Item = Refined<&'a T, LtErasure, Concreteness>> {
        self.0.iter().map(|element| Refined(element, PhantomData, PhantomData))
    }
}

impl<LtErasure: Hereditary, Concreteness: Hereditary>
    Refined<&[Interned<Ty>], LtErasure, Concreteness>
{
    /// Like [`build_subst_from_args`](crate::poly_var::build_subst_from_args),
    /// keeping the properties of the arguments.
    pub async fn build_subst(
        self,
        symbol_id: GlobalSymbolID,
        engine: &TrackedEngine,
    ) -> Refined<Subst, LtErasure, Concreteness> {
        let poly_vars = engine.get_poly_var_map(symbol_id).await;

        poly_vars
            .iter()
            .zip(self.iter())
            .map(|((poly_var_id, _), argument)| {
                (GlobalPolyVarID::new(symbol_id, poly_var_id), argument.cloned())
            })
            .collect()
    }
}

impl<T: Clone, LtErasure, Concreteness> Refined<&T, LtErasure, Concreteness> {
    #[must_use]
    pub fn cloned(self) -> Refined<T, LtErasure, Concreteness> {
        Refined(self.0.clone(), PhantomData, PhantomData)
    }
}

/// A substitution has the properties that all of its values have.
impl<V: Into<Var>, LtErasure, Concreteness>
    FromIterator<(V, Refined<Interned<Ty>, LtErasure, Concreteness>)>
    for Refined<Subst, LtErasure, Concreteness>
{
    fn from_iter<I: IntoIterator<Item = (V, Refined<Interned<Ty>, LtErasure, Concreteness>)>>(
        iter: I,
    ) -> Self {
        let subst = iter.into_iter().map(|(var, ty)| (var, ty.0)).collect();
        Self(subst, PhantomData, PhantomData)
    }
}

impl<T, LtErasure, Concreteness> Deref for Refined<T, LtErasure, Concreteness> {
    type Target = T;

    fn deref(&self) -> &T { &self.0 }
}

impl<T: TyFoldable, Concreteness> Refined<T, MaybeLifetimeErased, Concreteness> {
    /// Erases every lifetime; an erased lifetime is concrete, so concreteness
    /// is kept.
    pub async fn erase_lifetimes(
        self,
        engine: &TrackedEngine,
    ) -> Refined<T, LifetimeErased, Concreteness> {
        let value = self.0.fold_with(&mut LifetimeEraser, engine).await.unwrap_or(self.0);
        Refined(value, PhantomData, PhantomData)
    }
}

impl<T: TyFoldable, LtErasure> Refined<T, LtErasure, MaybeConcrete> {
    /// Checks that the value is concrete, or gives it back.
    pub async fn into_concrete(
        self,
        engine: &TrackedEngine,
    ) -> Result<Refined<T, LtErasure, Concrete>, Self> {
        let mut checker = ConcretenessChecker { concrete: true };
        let _ = self.0.fold_with(&mut checker, engine).await;

        if checker.concrete { Ok(Refined(self.0, PhantomData, PhantomData)) } else { Err(self) }
    }
}

/// Builds an erased witness for any foldable value.
pub trait LifetimeErasable: TyFoldable {
    #[must_use]
    #[allow(async_fn_in_trait)]
    async fn erase_lifetime(&self, engine: &TrackedEngine) -> Refined<Self, LifetimeErased>
    where
        Self: Clone,
    {
        Refined::new(self.clone()).erase_lifetimes(engine).await
    }
}

impl<T: TyFoldable> LifetimeErasable for T {}

/// The [`TyFolder`] behind [`Refined::erase_lifetimes`].
struct LifetimeEraser;

impl TyFolder for LifetimeEraser {
    async fn fold_ty(&mut self, ty: &Interned<Ty>, engine: &TrackedEngine) -> Option<Interned<Ty>> {
        // An erased lifetime is kept as it is, so that a type with nothing
        // left to erase is not rebuilt.
        if !ty.is_lifetime(engine).await {
            return Ty::super_fold_with(ty, self, engine).await;
        }
        (**ty != Ty::Lifetime(Lifetime::Erased)).then(|| Ty::new_lifetime(Lifetime::Erased, engine))
    }
}

/// The [`TyFolder`] behind [`Refined::into_concrete`], which never replaces.
struct ConcretenessChecker {
    concrete: bool,
}

impl Ty {
    /// Private, so that only [`Refined::into_concrete`] decides concreteness.
    fn is_concrete(&self) -> bool {
        self.recursive_iter().all(|x| match x {
            Self::Application(application) => !application.is_projection(),
            Self::EffectRow(_) | Self::EffectRow2(_) => true,
            Self::Lifetime(lifetime) => !lifetime.is_variable(),

            Self::Inference(_) | Self::PolyVar(_) | Self::SelfInstance(_) => false,
        })
    }
}

impl TyFolder for ConcretenessChecker {
    async fn fold_ty(&mut self, ty: &Interned<Ty>, _: &TrackedEngine) -> Option<Interned<Ty>> {
        // `is_concrete` already looks at every nested type
        self.concrete &= ty.is_concrete();
        None
    }
}
