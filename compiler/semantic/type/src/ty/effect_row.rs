//! Effect rows, in the normal form the smart constructor builds.
//!
//! # Terminology
//!
//! This is the vocabulary of the effect system. We'll use the
//! row `(e - {Yield[t], IO}) + (e - {Yield[u]})` as an example.
//!
//! - **label**: A label is an effect symbol with its arguments supplied. In the
//!   above example, `Yield[t]` and `IO` are labels.
//! - **atom**: It represents an opaque effect row. In the above example, `e` is
//!   an atom. It is impossible to know the contents of an atom, only once it's
//!   substituted with a concrete effect row can we know what it has.
//! - **entry**: a single row can contain multiple **entries**. In the above
//!   example, there are two entries: `(e - {Yield[t], IO})` and `(e -
//!   {Yield[u]})`. Each entry consists of a (**generator** - **guard**).
//! - **generator**: is a part of an **entry** that represents what it has. It's
//!   defined as an enum that can either be a **label** or an **atom**.
//! - **guard**: is a set of **exclusion**s. It represents what an **entry**
//!   doesn't have. In the above example, the first entry has a guard of
//!   `{Yield[t], IO}` and the second entry has a guard of `{Yield[u]}`.
//! - **exclusion**: is an individual lifetime-erased label in a **guard**.
//! - **shape**: when we erase the lifetimes of a **generator** or a **label**,
//!   we get its **shape**.
//!
//! However, our system currently doesn't represent an effect row as a
//! flat list of **entries**. Let's use a new example to illustrate this.
//! Consider the effect row:
//!
//! `(Log[&'h bool] - {Log[t]}) + (Log[&'static bool] - Log[u])`
//!
//! - **family**: a **family** groups together **entries** that have the same
//!   **generator shape**. In the above example, despite two `Log[...] - ...`
//!   entries having different lifetimes in its generator, they have the same
//!   **generator shape** of `Log[&bool]`. Therefore, they belong to the same
//!   **family**.
//! - **representative**: in a single **family** there is a single
//!   **representative** **generator** picked from one of the **entries**. That
//!   particular **representative** stands for the **generator** of each
//!   **entry**.

use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
};

use qbice::{Decode, Encode, Identifiable, StableHash, storage::intern::Interned};
use rayc_qbice::TrackedEngine;
use ref_cast::RefCast;

use crate::{
    constraint::ty_relate::TyRelate,
    refined::{LifetimeErased, MaybeConcrete, Refined},
    ty::{Ty, application::View, inference::Inference},
    variance::Variance,
};

mod agree;
mod compare;
mod cover;
mod fold;
mod guard;
mod label;
mod normalize;

pub use agree::{AgreementFact, AgreementFacts};
pub use compare::Comparison;
pub use cover::Coverage;
pub use guard::Guard;
pub use label::{EffectLabel, ErasedLabel};

/// A generator we can't look inside: a row variable, an inference variable,
/// or a projection. It may hold several labels or none.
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
    RefCast,
)]
#[repr(transparent)]
pub struct EffectAtom(Interned<Ty>);

impl EffectAtom {
    #[must_use]
    pub fn into_ty(self) -> Interned<Ty> { self.0 }

    #[must_use]
    pub const fn as_ty(&self) -> &Interned<Ty> { &self.0 }
}

impl EffectAtom {
    #[must_use]
    pub fn get_atom_state(&self) -> AtomState {
        match self.0.as_ref() {
            Ty::Inference(_) => AtomState::Flexible,
            Ty::PolyVar(_) => AtomState::Rigid,
            Ty::Application(app) => match app.view() {
                View::InstanceAssociated(_) => {
                    if self.0.contains_non_lifetime_inference() {
                        AtomState::Stuck
                    } else {
                        AtomState::Rigid
                    }
                }
                View::Error => AtomState::Rigid,
                _ => panic!(
                    "must be either polyvar, inference, or instance application, found {:?}",
                    self.0
                ),
            },
            _ => panic!(
                "must be either polyvar, inference, or instance application, found {:?}",
                self.0
            ),
        }
    }
}

/// The part of an entry before its guard: a label or an atom.
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode, Identifiable,
)]
pub enum Generator {
    Label(EffectLabel),
    Atom(EffectAtom),
}

impl Generator {
    #[must_use]
    pub fn as_inference_variable(&self) -> Option<Inference> {
        let Self::Atom(atom) = self else { return None };
        atom.as_ty().as_inference().copied()
    }

    pub fn interned_iter(&self) -> impl Iterator<Item = &Interned<Ty>> {
        let (label, atom) = match self {
            Self::Label(label) => (Some(label), None),
            Self::Atom(atom) => (None, Some(atom)),
        };

        label
            .into_iter()
            .flat_map(|label| label.arguments().interned_iter())
            .chain(atom.into_iter().map(|x| &x.0))
    }

    pub fn iter(&self) -> impl Iterator<Item = &Ty> {
        let (label, atom) = match self {
            Self::Label(label) => (Some(label), None),
            Self::Atom(atom) => (None, Some(atom)),
        };

        label
            .into_iter()
            .flat_map(|label| label.arguments().iter())
            .chain(atom.into_iter().map(|x| &*x.0))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Matching<'x> {
    Label(&'x EffectLabel, &'x EffectLabel),
    Atom(&'x EffectAtom, &'x EffectAtom),
}

impl Generator {
    #[must_use]
    pub async fn has_same_shape(&self, other: &Self, engine: &TrackedEngine) -> bool {
        match (self, other) {
            (Self::Label(l), Self::Label(r)) => {
                if l.effect_symbol_id() != r.effect_symbol_id()
                    || l.arguments().len() != r.arguments().len()
                {
                    return false;
                }

                for (l_arg, r_arg) in
                    l.arguments().interned_iter().zip(r.arguments().interned_iter())
                {
                    if Ty::corresponding_lifetimes(l_arg, r_arg, engine).await.is_none() {
                        return false;
                    }
                }

                true
            }

            (Self::Atom(l), Self::Atom(r)) => {
                Ty::corresponding_lifetimes(&l.0, &r.0, engine).await.is_some()
            }

            _ => false,
        }
    }

    /// Each type of the generator with the variance of its position within
    /// an `ambient` one.
    pub async fn types_with_ambient_variance(
        &self,
        ambient: Variance,
        engine: &TrackedEngine,
    ) -> impl Iterator<Item = (&Interned<Ty>, Variance)> {
        let (label, atom) = match self {
            Self::Label(label) => (Some(label), None),
            Self::Atom(atom) => (None, Some(atom)),
        };

        let arguments = match label {
            Some(label) => Some(label.arguments_with_ambient_variance(ambient, engine).await),
            None => None,
        };

        arguments.into_iter().flatten().chain(atom.map(|atom| (&atom.0, ambient)))
    }

    /// Relates each type of this generator to the one at its position in
    /// `greater`, or `None` if their shapes differ.
    pub async fn relations_to(
        &self,
        greater: &Self,
        variance: Variance,
        engine: &TrackedEngine,
    ) -> Option<Vec<TyRelate>> {
        if !self.has_same_shape(greater, engine).await {
            return None;
        }

        let lessers = self.types_with_ambient_variance(variance, engine).await;
        Some(
            lessers
                .zip(greater.interned_iter())
                .map(|((lesser, variance), greater)| {
                    TyRelate::new(lesser.clone(), greater.clone(), variance)
                })
                .collect(),
        )
    }
}

/// A term as written: a label, or a type that is an atom or a row to splice.
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode, Identifiable,
)]
pub enum LabelOrType {
    Label(EffectLabel),
    Type(Interned<Ty>),
}

impl LabelOrType {
    #[must_use]
    pub const fn as_label(&self) -> Option<&EffectLabel> {
        match self {
            Self::Label(label) => Some(label),
            Self::Type(_) => None,
        }
    }

    #[must_use]
    pub fn contains_non_lifetime_inference(&self) -> bool {
        match self {
            Self::Label(label) => label.contains_non_lifetime_inference(),
            Self::Type(ty) => ty.contains_non_lifetime_inference(),
        }
    }
}

/// A normalized effect row, with its entries grouped into [`Family`]s.
///
/// PERF: This is a very elaborate representation of an effect row, which I'm
/// pretty sure that it can be very heavy to construct and modify. If the
/// benchmark shows that this is a bottleneck, we can consider optimizing it.
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode, Identifiable,
)]
pub struct EffectRow {
    families: Interned<BTreeMap<ErasedGenerator, Interned<Family>>>,
}

/// The shape of a [`Generator`]: its lifetimes erased. It keys a family.
pub type ErasedGenerator = Refined<Generator, (LifetimeErased, MaybeConcrete)>;

/// The entries of a row whose generators have one shape.
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode, Identifiable,
)]
pub struct Family {
    /// The smallest generator among the entries (by using `Ord`)
    representative: Generator,

    /// One guard per entry.
    guards: BTreeSet<Interned<Guard>>,
}

impl Family {
    #[must_use]
    pub const fn representative(&self) -> &Generator { &self.representative }

    #[must_use]
    pub fn guards(&self) -> impl ExactSizeIterator<Item = &Guard> {
        self.guards.iter().map(|guard| &**guard)
    }
}

impl EffectRow {
    /// The empty row `{}`.
    pub(in crate::ty) fn empty(engine: &TrackedEngine) -> Self {
        Self { families: engine.intern(BTreeMap::new()) }
    }

    /// Pairs up the representatives of two rows equal up to lifetimes.
    #[must_use]
    pub fn matchings<'x>(&'x self, other: &'x Self) -> Option<impl Iterator<Item = Matching<'x>>> {
        if self.families.len() != other.families.len()
            || self.families.iter().zip(other.families.iter()).any(
                |((left_key, left), (right_key, right))| {
                    left_key != right_key || left.guards != right.guards
                },
            )
        {
            return None;
        }

        Some(self.families.values().zip(other.families.values()).map(|(left, right)| {
            match (&left.representative, &right.representative) {
                (Generator::Label(left), Generator::Label(right)) => Matching::Label(left, right),
                (Generator::Atom(left), Generator::Atom(right)) => Matching::Atom(left, right),
                _ => unreachable!("families with the same key have the same kind of generator"),
            }
        }))
    }

    /// The families of the row, by their lifetime-erased generator.
    #[must_use]
    pub fn families(&self) -> impl ExactSizeIterator<Item = (&ErasedGenerator, &Family)> {
        self.families.iter().map(|(key, family)| (key, &**family))
    }

    /// The entries of the row as `(representative, guard)` pairs.
    pub fn entries(&self) -> impl Iterator<Item = (&Generator, &Guard)> {
        self.families.values().flat_map(|family| {
            family.guards.iter().map(move |guard| (&family.representative, &**guard))
        })
    }

    pub fn interned_iter(&self) -> impl Iterator<Item = &Interned<Ty>> {
        self.families.values().flat_map(|family| {
            family.representative.interned_iter().chain(
                family
                    .guards
                    .iter()
                    .flat_map(|guard| guard.exclusions())
                    .flat_map(|label| label.arguments().interned_iter()),
            )
        })
    }

    pub fn iter(&self) -> impl Iterator<Item = &Ty> {
        self.families.values().flat_map(|family| {
            family.representative.iter().chain(
                family
                    .guards
                    .iter()
                    .flat_map(|guard| guard.exclusions())
                    .flat_map(|label| label.arguments().iter()),
            )
        })
    }

    #[must_use]
    pub fn has_inference_variable(&self, ty: &Inference) -> bool {
        self.interned_iter().any(|x| x.has_inference_variable(ty))
    }

    #[must_use]
    pub fn is_empty(&self) -> bool { self.families.is_empty() }
}

impl Generator {
    #[must_use]
    pub const fn as_label(&self) -> Option<&EffectLabel> {
        match self {
            Self::Label(label) => Some(label),
            Self::Atom(_) => None,
        }
    }

    #[must_use]
    pub const fn as_atom(&self) -> Option<&EffectAtom> {
        match self {
            Self::Label(_) => None,
            Self::Atom(atom) => Some(atom),
        }
    }

    #[must_use]
    pub fn into_label_or_type(self) -> LabelOrType {
        match self {
            Self::Label(label) => LabelOrType::Label(label),
            Self::Atom(atom) => LabelOrType::Type(atom.0),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
pub enum AtomState {
    Flexible,
    Rigid,
    Stuck,
}

/// One entry of a row. Owned parts let cover build entries that aren't in a
/// row.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct EntryView<'a> {
    generator: Cow<'a, Generator>,
    guard: Cow<'a, Guard>,
}

impl EntryView<'_> {
    #[must_use]
    pub fn contains_error(&self) -> bool {
        self.generator().iter().any(Ty::contains_error)
            || self.guard.exclusions().any(|x| x.contains_error())
    }

    #[must_use]
    pub fn exclusions(&self) -> impl IntoIterator<Item = &ErasedLabel> { self.guard.exclusions() }

    #[must_use]
    pub fn generator(&self) -> &Generator { &self.generator }

    #[must_use]
    pub fn has_exclusion_in_guard(&self, label: &ErasedLabel) -> bool { self.guard.contains(label) }

    pub fn add_exclusion_without_deciding(&mut self, label: ErasedLabel) {
        self.guard.to_mut().insert(label);
    }

    #[must_use]
    pub fn contains_non_lifetime_inference(&self) -> bool {
        self.generator.interned_iter().any(|x| x.contains_non_lifetime_inference())
            || self
                .guard
                .exclusions()
                .any(|x| x.arguments().interned_iter().any(|y| y.contains_non_lifetime_inference()))
    }

    #[must_use]
    pub fn into_owned_entry_view(self) -> EntryView<'static> {
        EntryView {
            generator: Cow::Owned(self.generator.into_owned()),
            guard: Cow::Owned(self.guard.into_owned()),
        }
    }

    #[must_use]
    pub fn into_guard(self) -> Guard { self.guard.into_owned() }

    /// This entry as a term of [`EffectRow::new_effect_row`].
    #[must_use]
    pub fn into_term(self) -> (LabelOrType, Guard) {
        (self.generator.into_owned().into_label_or_type(), self.guard.into_owned())
    }
}

enum LoneAtomOrEffectRow<'a> {
    LoneAtom(Generator),
    EffectRow(&'a EffectRow),
}

impl EffectRow {
    pub fn view(&self) -> impl Iterator<Item = EntryView<'_>> + Clone {
        self.families.values().flat_map(|fam| {
            fam.guards.iter().map(move |guard| EntryView {
                generator: Cow::Borrowed(&fam.representative),
                guard: Cow::Borrowed(guard),
            })
        })
    }

    /// The entries of the row `ty`, which may be a lone atom.
    pub fn view_of(ty: &Interned<Ty>) -> impl Iterator<Item = EntryView<'_>> + Clone {
        let (row, atom) = Self::row_or_atom(ty);

        row.into_iter().flat_map(Self::view).chain(
            atom.map(|atom| EntryView {
                generator: Cow::Owned(atom),
                guard: Cow::Owned(Guard::new()),
            }),
        )
    }

    /// The generators of the row `ty`, one per family; `ty` may be a lone
    /// atom.
    pub fn generators_of(ty: &Interned<Ty>) -> impl Iterator<Item = Cow<'_, Generator>> + Clone {
        let (row, atom) = Self::row_or_atom(ty);

        row.into_iter()
            .flat_map(|row| {
                row.families.values().map(|family| Cow::Borrowed(&family.representative))
            })
            .chain(atom.map(Cow::Owned))
    }

    fn row_or_atom(ty: &Interned<Ty>) -> (Option<&Self>, Option<Generator>) {
        match &**ty {
            Ty::EffectRow(row) => (Some(row), None),
            Ty::PolyVar(_) | Ty::Inference(_) | Ty::Application(_) => {
                (None, Some(Generator::Atom(EffectAtom(ty.clone()))))
            }
            Ty::SelfInstance(_) | Ty::Lifetime(_) => {
                panic!("must be an effect row or an atom, found {ty:?}")
            }
        }
    }

    fn lone_atom_or_row(ty: &Interned<Ty>) -> LoneAtomOrEffectRow<'_> {
        match &**ty {
            Ty::EffectRow(row) => LoneAtomOrEffectRow::EffectRow(row),
            Ty::PolyVar(_) | Ty::Inference(_) | Ty::Application(_) => {
                LoneAtomOrEffectRow::LoneAtom(Generator::Atom(EffectAtom(ty.clone())))
            }
            Ty::SelfInstance(_) | Ty::Lifetime(_) => {
                panic!("must be an effect row or an atom, found {ty:?}")
            }
        }
    }
}

#[cfg(test)]
mod test;
