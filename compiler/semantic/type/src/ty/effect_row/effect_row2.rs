use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet, btree_map},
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

    fn new(
        representative: Base,
        guards: BTreeSet<BTreeSet<ErasedLabel>>,
        engine: &TrackedEngine,
    ) -> Interned<Self> {
        let guards = guards.into_iter().map(|labels| Guard { labels: engine.intern(labels) });
        engine.intern(Self { representative, guards: guards.collect() })
    }

    fn guard_sets(&self) -> impl Iterator<Item = &BTreeSet<ErasedLabel>> {
        self.guards.iter().map(|guard| &*guard.labels)
    }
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

/// A family while the row is being built.
struct Draft {
    representative: Base,
    guards: BTreeSet<BTreeSet<ErasedLabel>>,
}

impl Draft {
    fn thaw(family: &Family) -> Self {
        Self {
            representative: family.representative.clone(),
            guards: family.guard_sets().cloned().collect(),
        }
    }

    /// Adds the terms of `family`, which has the same key.
    fn merge(&mut self, family: &Family) {
        // smallest, so the result doesn't depend on input order
        if family.representative < self.representative {
            self.representative = family.representative.clone();
        }

        self.guards.extend(family.guard_sets().cloned());
    }

    async fn normalize(&mut self, engine: &TrackedEngine) {
        self.guards = EffectRow2::join(EffectRow2::prune(&self.guards), engine).await;
    }

    /// Drops the labels of `present` from every guard.
    fn absorb(&mut self, present: &BTreeSet<ErasedLabel>) {
        self.guards = std::mem::take(&mut self.guards)
            .into_iter()
            .map(|mut guard| {
                guard.retain(|label| !present.contains(label));
                guard
            })
            .collect();
    }
}

/// A family in `finish`, interned until something changes it.
enum Slot {
    Frozen(Interned<Family>),
    Drafting(Draft),
}

impl Slot {
    fn representative(&self) -> &Base {
        match self {
            Self::Frozen(family) => &family.representative,
            Self::Drafting(draft) => &draft.representative,
        }
    }

    fn guard_sets(&self) -> impl Iterator<Item = &BTreeSet<ErasedLabel>> {
        let (frozen, drafting) = match self {
            Self::Frozen(family) => (Some(family), None),
            Self::Drafting(draft) => (None, Some(draft)),
        };

        frozen
            .into_iter()
            .flat_map(|family| family.guard_sets())
            .chain(drafting.into_iter().flat_map(|draft| draft.guards.iter()))
    }

    /// Whether some term of the family excludes nothing.
    fn has_unguarded_term(&self) -> bool { self.guard_sets().any(BTreeSet::is_empty) }

    fn excludes_any(&self, labels: &BTreeSet<ErasedLabel>) -> bool {
        self.guard_sets().any(|guard| !guard.is_disjoint(labels))
    }

    fn thaw(&mut self) -> &mut Draft {
        if let Self::Frozen(family) = self {
            *self = Self::Drafting(Draft::thaw(family));
        }

        match self {
            Self::Drafting(draft) => draft,
            Self::Frozen(_) => unreachable!("thawed above"),
        }
    }

    fn freeze(self, engine: &TrackedEngine) -> Interned<Family> {
        match self {
            Self::Frozen(family) => family,
            Self::Drafting(draft) => Family::new(draft.representative, draft.guards, engine),
        }
    }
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
        let mut slots = BTreeMap::new();

        for (key, mut draft) in drafts {
            if let Some(family) = families.remove(&key) {
                draft.merge(&family);
            }

            draft.normalize(engine).await;
            slots.insert(key, Slot::Drafting(draft));
        }

        // over every family: a fold leaves untouched ones out of `drafts`
        slots.extend(families.into_iter().map(|(key, family)| (key, Slot::Frozen(family))));

        Self::absorb_present_labels(&mut slots, engine).await;

        if let Some(atom) = Self::lone_unguarded_atom(&slots) {
            return atom.0.clone();
        }

        let families = slots.into_iter().map(|(key, slot)| (key, slot.freeze(engine))).collect();
        engine.intern(Ty::EffectRow2(Self { families: engine.intern(families) }))
    }

    /// Adds the term `(base - decided - excluded)` to its family.
    async fn add_term<'a>(
        drafts: &'a mut BTreeMap<ErasedBase, Draft>,
        base: Base,
        decided: &'a BTreeSet<ErasedLabel>,
        excluded: Vec<ErasedLabel>,
        engine: &'a TrackedEngine,
    ) {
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

    /// Normalizes `(e - L) + L` into `e + L`, which keeps the row's agreement
    /// obligations only once agreement ignores guards.
    async fn absorb_present_labels(slots: &mut BTreeMap<ErasedBase, Slot>, engine: &TrackedEngine) {
        let mut present = BTreeSet::new();

        // absorbing may unguard a label, which is then absorbed in turn
        loop {
            let before = present.len();
            present.extend(slots.iter().filter_map(|(key, slot)| Self::present_label(key, slot)));

            if present.len() == before {
                return;
            }

            for slot in slots.values_mut() {
                if slot.excludes_any(&present) {
                    let draft = slot.thaw();
                    draft.absorb(&present);
                    draft.normalize(engine).await;
                }
            }
        }
    }

    /// The label of a label family that has it outright.
    fn present_label(key: &ErasedBase, slot: &Slot) -> Option<ErasedLabel> {
        // a guarded label may still vanish, e.g. `Yield[?t] - Yield[i32]`
        if !slot.has_unguarded_term() {
            return None;
        }

        key.by_ref().with_witness(|witness| {
            let (base, witness) = witness.into_parts();
            base.into_inner().as_label().map(|label| witness.part(label).cloned())
        })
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
    fn lone_unguarded_atom(slots: &BTreeMap<ErasedBase, Slot>) -> Option<&EffectAtom> {
        let mut slots = slots.values();
        let (Some(slot), None) = (slots.next(), slots.next()) else {
            return None;
        };

        let Base::Atom(atom) = slot.representative() else {
            return None;
        };

        let mut guards = slot.guard_sets();
        match (guards.next(), guards.next()) {
            (Some(guard), None) if guard.is_empty() => Some(atom),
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

            FamilyFold::Dirty { entry: representative.into_label_or_type(), guards }
        } else {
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
fn erase_label(
    label: EffectLabel,
    engine: &TrackedEngine,
) -> impl Future<Output = ErasedLabel> + Send + '_ {
    Refined::new(label).erase_lifetimes(engine)
}

/// The key of `base`'s family.
fn key_of<'a>(
    base: &'a Base,
    engine: &'a TrackedEngine,
) -> impl Future<Output = ErasedBase> + Send + 'a {
    base.erase_lifetime(engine)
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
