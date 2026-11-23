use std::collections::{BTreeMap, BTreeSet, btree_map};

use qbice::{Decode, Encode, Identifiable, StableHash, storage::intern::Interned};
use rayc_qbice::TrackedEngine;

use crate::{
    fold::{TyFoldable, TyFolder},
    ty::{
        Ty,
        application::View,
        effect_row::{EffectLabel, compare::LabelComparison},
        inference::Inference,
        inspect::LifetimeErasable,
    },
};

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

/// A normalized effect row: a sum of terms `(x - K)`, where `x` is a
/// [`Base`] and `K` the labels the term excludes.
///
/// The terms are grouped into [`Family`]s by their lifetime-erased base. The
/// row `(a - A - B) + (a - C - D) + (i.Aef['x] - X) + (i.Aef['y] - Y - Z)`
/// has two families: `a` with the guards `{A, B}` and `{C, D}`, and
/// `i.Aef['_]` with the guards `{X}` and `{Y, Z}`.
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode, Identifiable,
)]
pub struct EffectRow2 {
    /// Keyed by the lifetime-erased [`Base`] of each family.
    families: Interned<BTreeMap<Base, Family>>,
}

/// The terms of a row that share one lifetime-erased [`Base`].
///
/// Stands for the union of `representative - guard` over its guards.
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode, Identifiable,
)]
pub struct Family {
    /// The base, with lifetimes, that stands for every term of the family:
    /// the smallest of their bases.
    representative: Base,

    /// One guard per term. Never empty, and no guard is a subset of another.
    guards: BTreeSet<Guard>,
}

impl Family {
    #[must_use]
    pub const fn representative(&self) -> &Base { &self.representative }

    #[must_use]
    pub fn guards(&self) -> impl ExactSizeIterator<Item = &Guard> { self.guards.iter() }
}

/// The lifetime-erased labels that one term of a row excludes.
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode, Identifiable,
)]
pub struct Guard {
    labels: Interned<BTreeSet<EffectLabel>>,
}

impl Guard {
    #[must_use]
    pub fn labels(&self) -> &BTreeSet<EffectLabel> { &self.labels }
}

/// A family while the row is being built.
struct Draft {
    representative: Base,
    guards: BTreeSet<BTreeSet<EffectLabel>>,
}

impl EffectRow2 {
    /// A smart constructor.
    pub async fn new_effect_row(
        entries: impl IntoIterator<Item = (LabelOrType, Vec<EffectLabel>)>,
        engine: &TrackedEngine,
    ) -> Interned<Ty> {
        let mut drafts = BTreeMap::new();
        let no_labels = BTreeSet::new();

        for (entry, excluded) in entries {
            match entry {
                LabelOrType::Label(label) => {
                    Self::add_term(&mut drafts, Base::Label(label), &no_labels, excluded, engine)
                        .await;
                }

                LabelOrType::Type(ty) => match &*ty {
                    Ty::EffectRow2(row) => {
                        for family in row.families.values() {
                            for guard in &family.guards {
                                Self::add_term(
                                    &mut drafts,
                                    family.representative.clone(),
                                    &guard.labels,
                                    excluded.clone(),
                                    engine,
                                )
                                .await;
                            }
                        }
                    }

                    Ty::Application(app) if app.is_instance_associated() => {
                        let base = Base::Atom(EffectAtom(ty.clone()));
                        Self::add_term(&mut drafts, base, &no_labels, excluded, engine).await;
                    }

                    Ty::PolyVar(_) | Ty::Inference(_) => {
                        let base = Base::Atom(EffectAtom(ty.clone()));
                        Self::add_term(&mut drafts, base, &no_labels, excluded, engine).await;
                    }

                    _ => panic!(
                        "must be either polyvar, inference, instance application, or effect row, \
                         found {ty:?}"
                    ),
                },
            }
        }

        let mut families = BTreeMap::new();
        for (key, draft) in drafts {
            let guards = Self::prune(&draft.guards);
            let guards = Self::join(guards, engine).await;

            families.insert(key, Family {
                representative: draft.representative,
                guards: guards
                    .into_iter()
                    .map(|labels| Guard { labels: engine.intern(labels) })
                    .collect(),
            });
        }

        if let Some(atom) = Self::lone_unguarded_atom(&families) {
            return atom.0.clone();
        }

        engine.intern(Ty::EffectRow2(Self { families: engine.intern(families) }))
    }

    /// Adds the term `(base - decided - excluded)` to its family.
    ///
    /// The labels of `decided` must already be decided against `base` and
    /// lifetime-erased, as the guards of a constructed row are.
    //
    // The future is type-erased: comparing labels and erasing lifetimes can
    // fold a nested row, which constructs a row again. Without the erasure, the
    // `Send` check of every caller recurses through that cycle and overflows.
    async fn add_term(
        drafts: &mut BTreeMap<Base, Draft>,
        base: Base,
        decided: &BTreeSet<EffectLabel>,
        excluded: Vec<EffectLabel>,
        engine: &TrackedEngine,
    ) {
        Box::pin(async move {
            let Some(guard) = Self::decide_guard(&base, decided, excluded, engine).await else {
                return;
            };

            match drafts.entry(base.erase_lifetime(engine).await) {
                btree_map::Entry::Vacant(vacant) => {
                    vacant.insert(Draft { representative: base, guards: BTreeSet::from([guard]) });
                }

                btree_map::Entry::Occupied(occupied) => {
                    let draft = occupied.into_mut();

                    // pick the smallest so that the result doesn't depend on
                    // the order the terms were written in
                    if base < draft.representative {
                        draft.representative = base;
                    }

                    draft.guards.insert(guard);
                }
            }
        })
        .await;
    }

    /// Decides the labels `excluded` against `base` and adds them, lifetime
    /// erased, to `decided`. Returns `None` when the term stands for nothing.
    async fn decide_guard(
        base: &Base,
        decided: &BTreeSet<EffectLabel>,
        excluded: Vec<EffectLabel>,
        engine: &TrackedEngine,
    ) -> Option<BTreeSet<EffectLabel>> {
        let mut guard = decided.clone();

        for label in excluded {
            let label = label.erase_lifetime(engine).await;
            if guard.contains(&label) {
                continue;
            }

            // an atom may hold any label, so its guard can't be decided yet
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
    fn prune(guards: &BTreeSet<BTreeSet<EffectLabel>>) -> BTreeSet<BTreeSet<EffectLabel>> {
        guards
            .iter()
            .filter(|guard| !guards.iter().any(|other| other != *guard && other.is_subset(guard)))
            .cloned()
            .collect()
    }

    /// Joins the guards of one family into one, when that is exact.
    ///
    /// `(x - K₁) + … + (x - Kₙ)` lacks exactly the labels that every `Kᵢ`
    /// excludes. With `C` the labels that are in every `Kᵢ`, the sum is
    /// `x - C` under every substitution when no label outside `C` can be in
    /// all the guards at once.
    ///
    /// The whole family is joined or none of it: which pair was joined first
    /// would otherwise decide the result, and it would not be one normal form.
    async fn join(
        guards: BTreeSet<BTreeSet<EffectLabel>>,
        engine: &TrackedEngine,
    ) -> BTreeSet<BTreeSet<EffectLabel>> {
        if guards.len() < 2 {
            return guards;
        }

        let common = Self::common_guard(&guards);

        // - In a single family, there may be several guards, each with several
        //   excluded labels.
        // - Like: `[[a, b, ...], [c, d, ...], [e, f,...], ...]` (common guard
        //   labels are excluded)
        // - We'd like to see that, if we pick one label from each guard, is
        //   there a combination of labels picked from each guard, that are all
        //   compatible with each other (i.e. not apart).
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

    // // NOTE: This function has exponential complexity in the worst case. From
    // what I can tell, this is multicolored-clique problem, which is
    // NP-complete.
    async fn may_coincide<'x>(
        rest: &[Vec<&'x EffectLabel>],
        picked: &mut Vec<&'x EffectLabel>,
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
    fn common_guard(guards: &BTreeSet<BTreeSet<EffectLabel>>) -> BTreeSet<EffectLabel> {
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
    fn lone_unguarded_atom(families: &BTreeMap<Base, Family>) -> Option<&EffectAtom> {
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

    pub(crate) async fn fold_with(
        &self,
        folder: &mut impl TyFolder,
        engine: &TrackedEngine,
    ) -> Option<Interned<Ty>> {
        let mut changed = false;
        let mut terms = Vec::new();

        for family in self.families.values() {
            let representative =
                fold_noting_change(&family.representative, &mut changed, folder, engine).await;

            for guard in &family.guards {
                let mut labels = Vec::with_capacity(guard.labels.len());

                for label in guard.labels.iter() {
                    labels.push(fold_noting_change(label, &mut changed, folder, engine).await);
                }

                terms.push((representative.clone().into_label_or_type(), labels));
            }
        }

        if !changed {
            return None;
        }

        Some(Self::new_effect_row(terms, engine).await)
    }

    /// Pairs up the representatives of two rows that are the same up to
    /// lifetimes, or returns `None` when they aren't.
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
    pub fn families(&self) -> impl ExactSizeIterator<Item = (&Base, &Family)> {
        self.families.iter()
    }

    /// The terms of the row as `(representative, guard)` pairs.
    pub fn terms(&self) -> impl Iterator<Item = (&Base, &BTreeSet<EffectLabel>)> {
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

/// Folds `value`, setting `changed` when the fold changes it.
async fn fold_noting_change<T: TyFoldable + Clone>(
    value: &T,
    changed: &mut bool,
    folder: &mut impl TyFolder,
    engine: &TrackedEngine,
) -> T {
    let new_value = value.fold_with(folder, engine).await;
    *changed |= new_value.is_some();
    new_value.unwrap_or_else(|| value.clone())
}

impl Base {
    fn into_label_or_type(self) -> LabelOrType {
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

#[cfg(test)]
mod test;
