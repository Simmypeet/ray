use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet, btree_map},
    pin::Pin,
};

use qbice::{Decode, Encode, Identifiable, StableHash, storage::intern::Interned};
use rayc_qbice::TrackedEngine;

use crate::{
    fold::{TyFoldable, TyFolder},
    refined::{LifetimeErasable, LifetimeErased, MaybeConcrete, Refined},
    ty::{
        Ty,
        application::View,
        effect_row::{EffectLabel, ErasedLabel, compare::LabelComparison},
        inference::Inference,
    },
};

pub mod agree;
pub mod cover;

/// An opaque effect row atom, which we can't look inside what's in it
/// currently.
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode, Identifiable,
)]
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

/// Either a known concrete label or an opaque effect row atom, which can have
/// several labels or none at all.
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode, Identifiable,
)]
pub enum Base {
    Label(EffectLabel),
    Atom(EffectAtom),
}

impl TyFoldable for Base {
    async fn fold_with(&self, folder: &mut impl TyFolder, engine: &TrackedEngine) -> Option<Self> {
        match self {
            Self::Label(label) => label.fold_with(folder, engine).await.map(Self::Label),
            Self::Atom(atom) => {
                atom.0.fold_with(folder, engine).await.map(EffectAtom).map(Self::Atom)
            }
        }
    }
}

impl Base {
    pub fn internred_iter(&self) -> impl Iterator<Item = &Interned<Ty>> {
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

impl Base {
    #[must_use]
    pub async fn has_same_shape(&self, other: &Self, engine: &TrackedEngine) -> bool {
        match (self, other) {
            (Self::Label(l), Self::Label(r)) => {
                if l.effect_symbol_id != r.effect_symbol_id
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
}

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
}

/// A normalized effect row, with its terms grouped into [`Family`]s.
///
/// PERF: This is a very elaborate representation of an effect row, which I'm
/// pretty sure that it can be very heavy to construct and modify. If the
/// benchmark shows that this is a bottleneck, we can consider optimizing it.
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode, Identifiable,
)]
pub struct EffectRow2 {
    families: Interned<BTreeMap<ErasedBase, Interned<Family>>>,
}

/// A [`Base`] with its lifetimes erased, which keys its family.
pub type ErasedBase = Refined<Base, (LifetimeErased, MaybeConcrete)>;

/// The terms of a row that share one lifetime-erased [`Base`].
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode, Identifiable,
)]
pub struct Family {
    /// The smallest base among the terms.
    representative: Base,

    /// One guard per term.
    guards: BTreeSet<Guard>,
}

impl Family {
    #[must_use]
    pub const fn representative(&self) -> &Base { &self.representative }

    #[must_use]
    pub fn guards(&self) -> impl ExactSizeIterator<Item = &Guard> { self.guards.iter() }
}

/// The lifetime-erased labels a term excludes.
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode, Identifiable,
)]
pub struct Guard {
    labels: Interned<BTreeSet<ErasedLabel>>,
}

impl Guard {
    #[must_use]
    pub fn labels(&self) -> &BTreeSet<ErasedLabel> { &self.labels }
}

/// Breaks the async recursion cycle that overflows the `Send` check.
type Erased<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// A family while the row is being built.
struct Draft {
    representative: Base,
    guards: BTreeSet<BTreeSet<ErasedLabel>>,
}

/// What folding one [`Family`] did to it.
enum FamilyFold {
    Unchanged,

    /// Only the representative's lifetimes changed.
    LifetimesOnly(Base),

    /// The family needs normalizing again.
    Dirty {
        entry: LabelOrType,
        guards: Vec<FoldedGuard>,
    },
}

/// A guard after a fold. Labels the fold left alone stay decided.
struct FoldedGuard {
    decided: BTreeSet<ErasedLabel>,
    undecided: Vec<ErasedLabel>,
}

impl EffectRow2 {
    /// A smart constructor.
    pub async fn new_effect_row(
        entries: impl IntoIterator<Item = (LabelOrType, Vec<ErasedLabel>)>,
        engine: &TrackedEngine,
    ) -> Interned<Ty> {
        let mut drafts = BTreeMap::new();
        let no_labels = BTreeSet::new();

        for (entry, excluded) in entries {
            Self::add_entry(&mut drafts, entry, &no_labels, excluded, engine).await;
        }

        Self::finish(BTreeMap::new(), drafts, engine).await
    }

    /// Adds the term `(entry - decided - excluded)`, splicing `entry` if it's
    /// a row.
    async fn add_entry(
        drafts: &mut BTreeMap<ErasedBase, Draft>,
        entry: LabelOrType,
        decided: &BTreeSet<ErasedLabel>,
        excluded: Vec<ErasedLabel>,
        engine: &TrackedEngine,
    ) {
        match entry {
            LabelOrType::Label(label) => {
                Self::add_term(drafts, Base::Label(label), decided, excluded, engine).await;
            }

            LabelOrType::Type(ty) => match &*ty {
                Ty::EffectRow2(row) => {
                    for family in row.families.values() {
                        for guard in &family.guards {
                            // decided against the outer entry, not this family
                            let excluded =
                                decided.iter().chain(excluded.iter()).cloned().collect::<Vec<_>>();

                            Self::add_term(
                                drafts,
                                family.representative.clone(),
                                &guard.labels,
                                excluded,
                                engine,
                            )
                            .await;
                        }
                    }
                }

                // an error is an atom, so that it isn't reported again
                Ty::Application(app)
                    if app.is_instance_associated() || matches!(app.view(), View::Error) =>
                {
                    let base = Base::Atom(EffectAtom(ty.clone()));
                    Self::add_term(drafts, base, decided, excluded, engine).await;
                }

                Ty::PolyVar(_) | Ty::Inference(_) => {
                    let base = Base::Atom(EffectAtom(ty.clone()));
                    Self::add_term(drafts, base, decided, excluded, engine).await;
                }

                _ => panic!(
                    "must be either polyvar, inference, instance application, or effect row, \
                     found {ty:?}"
                ),
            },
        }
    }

    /// Normalizes `drafts`, merging in `families` with the same key, and
    /// builds the row.
    async fn finish(
        mut families: BTreeMap<ErasedBase, Interned<Family>>,
        drafts: BTreeMap<ErasedBase, Draft>,
        engine: &TrackedEngine,
    ) -> Interned<Ty> {
        for (key, mut draft) in drafts {
            if let Some(family) = families.remove(&key) {
                if family.representative < draft.representative {
                    draft.representative = family.representative.clone();
                }

                draft.guards.extend(family.guards.iter().map(|guard| (*guard.labels).clone()));
            }

            let guards = Self::prune(&draft.guards);
            let guards = Self::join(guards, engine).await;

            families.insert(
                key,
                engine.intern(Family {
                    representative: draft.representative,
                    guards: guards
                        .into_iter()
                        .map(|labels| Guard { labels: engine.intern(labels) })
                        .collect(),
                }),
            );
        }

        if let Some(atom) = Self::lone_unguarded_atom(&families) {
            return atom.0.clone();
        }

        engine.intern(Ty::EffectRow2(Self { families: engine.intern(families) }))
    }

    /// Adds the term `(base - decided - excluded)` to its family.
    fn add_term<'a>(
        drafts: &'a mut BTreeMap<ErasedBase, Draft>,
        base: Base,
        decided: &'a BTreeSet<ErasedLabel>,
        excluded: Vec<ErasedLabel>,
        engine: &'a TrackedEngine,
    ) -> Erased<'a, ()> {
        Box::pin(async move {
            let Some(guard) = Self::decide_guard(&base, decided, excluded, engine).await else {
                return;
            };

            match drafts.entry(key_of(&base, engine).await) {
                btree_map::Entry::Vacant(vacant) => {
                    vacant.insert(Draft { representative: base, guards: BTreeSet::from([guard]) });
                }

                btree_map::Entry::Occupied(occupied) => {
                    let draft = occupied.into_mut();

                    // smallest, so the result doesn't depend on input order
                    if base < draft.representative {
                        draft.representative = base;
                    }

                    draft.guards.insert(guard);
                }
            }
        })
    }

    /// Decides `excluded` against `base`. Returns `None` if the term is empty.
    async fn decide_guard(
        base: &Base,
        decided: &BTreeSet<ErasedLabel>,
        excluded: Vec<ErasedLabel>,
        engine: &TrackedEngine,
    ) -> Option<BTreeSet<ErasedLabel>> {
        let mut guard = decided.clone();

        for label in excluded {
            if guard.contains(&label) {
                continue;
            }

            // an atom's guard can't be decided
            if let Base::Label(base) = base {
                match base.compare(&label, engine).await {
                    // this guard doesn't do anything
                    LabelComparison::Apart => continue,

                    // the label is excluded by itself, the term is empty
                    LabelComparison::Same => return None,

                    // have to keep the excluded label
                    LabelComparison::Blocked | LabelComparison::WaitForInference => {}
                }
            }

            guard.insert(label);
        }

        Some(guard)
    }

    /// Drops every guard that contains another guard: `(a - K) + a = a`.
    fn prune(guards: &BTreeSet<BTreeSet<ErasedLabel>>) -> BTreeSet<BTreeSet<ErasedLabel>> {
        guards
            .iter()
            .filter(|guard| !guards.iter().any(|other| other != *guard && other.is_subset(guard)))
            .cloned()
            .collect()
    }

    /// Joins a family's guards into their common labels, when that is exact.
    async fn join(
        guards: BTreeSet<BTreeSet<ErasedLabel>>,
        engine: &TrackedEngine,
    ) -> BTreeSet<BTreeSet<ErasedLabel>> {
        if guards.len() < 2 {
            return guards;
        }

        let common = Self::common_guard(&guards);

        // - In a single family, there may be several guards, each with several excluded
        //   labels.
        // - Like: `[[a, b, ...], [c, d, ...], [e, f,...], ...]` (common guard labels
        //   are excluded)
        // - We'd like to see that, if we pick one label from each guard, is there a
        //   combination of labels picked from each guard, that are all compatible with
        //   each other (i.e. not apart).
        // - If so, that family `may_coincide`, and we cannot join it.

        // this scenario should show why we need this elaborate `may_coincide`
        // function
        //
        // suppose we have a row `(a - Yield[t]) + (a - Yield[int32])`,
        // the common excluded labels of both entries is simply `[]`. Naively,
        // we could join into a simple `a` entry, which could be wrong
        // depending on what `t` will be instantiated to. If `t` is instantiated
        // to `int32`, then the common excluded labels of both entries is
        // `[Yield[int32]]`, and thus, the joined row would be `(a -
        // Yield[int32])`.
        //
        // The `may_coincide` function is there to prevent this kind of scenario
        let outside = guards
            .iter()
            .map(|guard| guard.difference(&common).collect::<Vec<_>>())
            .collect::<Vec<_>>();

        if Self::may_coincide(&outside, &mut Vec::new(), engine).await {
            guards
        } else {
            BTreeSet::from([common])
        }
    }

    // NOTE: This function has exponential complexity in the worst case. From
    // what I can tell, this is multicolored-clique problem, which is
    // NP-complete.
    async fn may_coincide<'x>(
        rest: &[Vec<&'x ErasedLabel>],
        picked: &mut Vec<&'x ErasedLabel>,
        engine: &TrackedEngine,
    ) -> bool {
        let Some((candidates, rest)) = rest.split_first() else {
            return true;
        };

        'candidates: for &candidate in candidates {
            for &other in picked.iter() {
                if candidate.compare(other, engine).await == LabelComparison::Apart {
                    continue 'candidates;
                }
            }

            picked.push(candidate);
            let found = Box::pin(Self::may_coincide(rest, picked, engine)).await;
            picked.pop();

            if found {
                return true;
            }
        }

        false
    }

    /// The labels that every guard excludes.
    fn common_guard(guards: &BTreeSet<BTreeSet<ErasedLabel>>) -> BTreeSet<ErasedLabel> {
        let Some(shortest) = guards.iter().min_by_key(|guard| guard.len()) else {
            return BTreeSet::new();
        };

        shortest
            .iter()
            .filter(|label| guards.iter().all(|guard| guard.contains(label)))
            .cloned()
            .collect()
    }

    /// Returns the atom if the row is a single unguarded atom.
    fn lone_unguarded_atom(
        families: &BTreeMap<ErasedBase, Interned<Family>>,
    ) -> Option<&EffectAtom> {
        let mut families = families.values();
        let (Some(family), None) = (families.next(), families.next()) else {
            return None;
        };

        let Base::Atom(atom) = &family.representative else {
            return None;
        };

        let mut guards = family.guards.iter();
        match (guards.next(), guards.next()) {
            (Some(guard), None) if guard.labels.is_empty() => Some(atom),
            _ => None,
        }
    }

    /// Folds the row, normalizing only the families the fold affects.
    pub(crate) async fn fold_with(
        &self,
        folder: &mut impl TyFolder,
        engine: &TrackedEngine,
    ) -> Option<Interned<Ty>> {
        let mut changed = false;
        let mut families = BTreeMap::new();
        let mut drafts = BTreeMap::new();

        for (key, family) in self.families.iter() {
            match Self::fold_family(key, family, folder, engine).await {
                FamilyFold::Unchanged => {
                    families.insert(key.clone(), family.clone());
                }

                FamilyFold::LifetimesOnly(representative) => {
                    changed = true;
                    families.insert(
                        key.clone(),
                        engine.intern(Family { representative, guards: family.guards.clone() }),
                    );
                }

                FamilyFold::Dirty { entry, guards } => {
                    changed = true;
                    for FoldedGuard { decided, undecided } in guards {
                        Self::add_entry(&mut drafts, entry.clone(), &decided, undecided, engine)
                            .await;
                    }
                }
            }
        }

        if !changed {
            return None;
        }

        Some(Self::finish(families, drafts, engine).await)
    }

    async fn fold_family(
        key: &ErasedBase,
        family: &Family,
        folder: &mut impl TyFolder,
        engine: &TrackedEngine,
    ) -> FamilyFold {
        let new_representative = family.representative.fold_with(folder, engine).await;

        let mut labels_changed = false;
        let mut guards = Vec::with_capacity(family.guards.len());
        for guard in &family.guards {
            let mut new_guard = FoldedGuard { decided: BTreeSet::new(), undecided: Vec::new() };

            for label in guard.labels.iter() {
                match label.fold_with(folder, engine).await {
                    Some(new_label) => {
                        new_guard.undecided.push(erase_label(new_label, engine).await);
                    }
                    None => {
                        new_guard.decided.insert(label.clone());
                    }
                }
            }

            labels_changed |= !new_guard.undecided.is_empty();
            guards.push(new_guard);
        }

        let Some(representative) = new_representative else {
            if !labels_changed {
                return FamilyFold::Unchanged;
            }

            let entry = family.representative.clone().into_label_or_type();
            return FamilyFold::Dirty { entry, guards };
        };

        // decisions ignore lifetimes, so the same key keeps them
        if key_of(&representative, engine).await == *key {
            if !labels_changed {
                return FamilyFold::LifetimesOnly(representative);
            }

            return FamilyFold::Dirty { entry: representative.into_label_or_type(), guards };
        }

        // rekeyed: decide every label again
        let guards = guards
            .into_iter()
            .map(|guard| FoldedGuard {
                decided: BTreeSet::new(),
                undecided: guard.decided.into_iter().chain(guard.undecided).collect(),
            })
            .collect();

        FamilyFold::Dirty { entry: representative.into_label_or_type(), guards }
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
                (Base::Label(left), Base::Label(right)) => Matching::Label(left, right),
                (Base::Atom(left), Base::Atom(right)) => Matching::Atom(left, right),
                _ => unreachable!("families with the same key have the same kind of base"),
            }
        }))
    }

    /// The families of the row, by their lifetime-erased base.
    #[must_use]
    pub fn families(&self) -> impl ExactSizeIterator<Item = (&ErasedBase, &Family)> {
        self.families.iter().map(|(key, family)| (key, &**family))
    }

    /// The terms of the row as `(representative, guard)` pairs.
    pub fn terms(&self) -> impl Iterator<Item = (&Base, &BTreeSet<ErasedLabel>)> {
        self.families.values().flat_map(|family| {
            family.guards.iter().map(move |guard| (&family.representative, guard.labels()))
        })
    }

    pub fn interned_iter(&self) -> impl Iterator<Item = &Interned<Ty>> {
        self.families.values().flat_map(|family| {
            family.representative.internred_iter().chain(
                family
                    .guards
                    .iter()
                    .flat_map(|guard| guard.labels.iter())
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
                    .flat_map(|guard| guard.labels.iter())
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

/// Erases a label a fold changed.
fn erase_label(label: EffectLabel, engine: &TrackedEngine) -> Erased<'_, ErasedLabel> {
    Box::pin(Refined::new(label).erase_lifetimes(engine))
}

/// The key of `base`'s family.
fn key_of<'a>(base: &'a Base, engine: &'a TrackedEngine) -> Erased<'a, ErasedBase> {
    Box::pin(base.erase_lifetime(engine))
}

impl Base {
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

/// One term of a row. Owned parts let cover build terms that aren't in a row.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct EntryView<'a> {
    base: Cow<'a, Base>,
    guard: Cow<'a, BTreeSet<ErasedLabel>>,
}

/// A term held on its own, outside any row.
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode, Identifiable,
)]
pub struct Entry {
    base: Base,
    guard: BTreeSet<ErasedLabel>,
}

impl Entry {
    #[must_use]
    pub const fn view(&self) -> EntryView<'_> {
        EntryView { base: Cow::Borrowed(&self.base), guard: Cow::Borrowed(&self.guard) }
    }
}

impl EntryView<'_> {
    #[must_use]
    pub fn into_entry(self) -> Entry {
        Entry { base: self.base.into_owned(), guard: self.guard.into_owned() }
    }
}

impl EffectRow2 {
    pub fn view(&self) -> impl Iterator<Item = EntryView<'_>> + Clone {
        self.families.values().flat_map(|fam| {
            fam.guards.iter().map(move |guard| EntryView {
                base: Cow::Borrowed(&fam.representative),
                guard: Cow::Borrowed(&guard.labels),
            })
        })
    }

    /// The entries of the row `ty`, which may be a lone atom.
    pub fn view_of(ty: &Interned<Ty>) -> impl Iterator<Item = EntryView<'_>> + Clone {
        let (row, atom) = match &**ty {
            Ty::EffectRow2(row) => (Some(row), None),
            Ty::PolyVar(_) | Ty::Inference(_) | Ty::Application(_) => (None, Some(ty)),
            Ty::EffectRow(_) | Ty::SelfInstance(_) | Ty::Lifetime(_) => {
                panic!("must be an effect row or an atom, found {ty:?}")
            }
        };

        row.into_iter().flat_map(Self::view).chain(atom.map(|ty| EntryView {
            base: Cow::Owned(Base::Atom(EffectAtom(ty.clone()))),
            guard: Cow::Owned(BTreeSet::new()),
        }))
    }
}

#[cfg(test)]
mod test;
