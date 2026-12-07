//! The smart constructor, which builds a row in normal form.

use std::collections::{BTreeMap, BTreeSet, btree_map};

use qbice::storage::intern::Interned;
use rayc_qbice::TrackedEngine;

use super::{EffectAtom, EffectRow2, ErasedGenerator, Family, Generator, Guard, LabelOrType};
use crate::{
    refined::LifetimeErasable,
    ty::{
        Ty,
        application::View,
        effect_row::{Comparison, ErasedLabel},
    },
};

impl Family {
    fn new(
        representative: Generator,
        guards: BTreeSet<BTreeSet<ErasedLabel>>,
        engine: &TrackedEngine,
    ) -> Interned<Self> {
        let guards =
            guards.into_iter().map(|exclusions| Guard { exclusions: engine.intern(exclusions) });
        engine.intern(Self { representative, guards: guards.collect() })
    }

    fn guard_sets(&self) -> impl Iterator<Item = &BTreeSet<ErasedLabel>> {
        self.guards.iter().map(|guard| &*guard.exclusions)
    }
}

/// A family while the row is being built.
pub(super) struct Draft {
    representative: Generator,
    guards: BTreeSet<BTreeSet<ErasedLabel>>,
}

impl Draft {
    fn thaw(family: &Family) -> Self {
        Self {
            representative: family.representative.clone(),
            guards: family.guard_sets().cloned().collect(),
        }
    }

    /// Adds the entries of `family`, which has the same shape.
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

    /// Drops the exclusions in `unguarded` from every guard.
    fn absorb(&mut self, unguarded: &BTreeSet<ErasedLabel>) {
        self.guards = std::mem::take(&mut self.guards)
            .into_iter()
            .map(|mut guard| {
                guard.retain(|label| !unguarded.contains(label));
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
    fn representative(&self) -> &Generator {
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

    /// Whether some entry of the family excludes nothing.
    fn has_unguarded_entry(&self) -> bool { self.guard_sets().any(BTreeSet::is_empty) }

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
impl EffectRow2 {
    /// A smart constructor.
    pub async fn new_effect_row(
        terms: impl IntoIterator<Item = (LabelOrType, Vec<ErasedLabel>)>,
        engine: &TrackedEngine,
    ) -> Interned<Ty> {
        let drafts = Self::drafts_of(terms, engine).await;
        Self::finish(BTreeMap::new(), drafts, engine).await
    }

    /// The row `row + terms`, normalizing again only the families `terms`
    /// touch.
    pub async fn extend(
        row: &Interned<Ty>,
        terms: impl IntoIterator<Item = (LabelOrType, Vec<ErasedLabel>)>,
        engine: &TrackedEngine,
    ) -> Interned<Ty> {
        let mut drafts = Self::drafts_of(terms, engine).await;
        if drafts.is_empty() {
            return row.clone();
        }

        let (row, atom) = Self::row_or_atom(row);
        let families = row.map(|row| (*row.families).clone()).unwrap_or_default();
        if let Some(atom) = atom {
            Self::add_entry(&mut drafts, atom, &BTreeSet::new(), Vec::new(), engine).await;
        }

        Self::finish(families, drafts, engine).await
    }

    async fn drafts_of(
        terms: impl IntoIterator<Item = (LabelOrType, Vec<ErasedLabel>)>,
        engine: &TrackedEngine,
    ) -> BTreeMap<ErasedGenerator, Draft> {
        let mut drafts = BTreeMap::new();
        let no_labels = BTreeSet::new();

        for (term, exclusions) in terms {
            Self::add_term(&mut drafts, term, &no_labels, exclusions, engine).await;
        }

        drafts
    }

    /// Adds the term `(term - decided - exclusions)`, splicing `term` if it's
    /// a row.
    pub(super) async fn add_term(
        drafts: &mut BTreeMap<ErasedGenerator, Draft>,
        term: LabelOrType,
        decided: &BTreeSet<ErasedLabel>,
        exclusions: Vec<ErasedLabel>,
        engine: &TrackedEngine,
    ) {
        match term {
            LabelOrType::Label(label) => {
                Self::add_entry(drafts, Generator::Label(label), decided, exclusions, engine).await;
            }

            LabelOrType::Type(ty) => match &*ty {
                Ty::EffectRow2(row) => {
                    for family in row.families.values() {
                        for guard in &family.guards {
                            // decided against the outer term, not this family
                            let exclusions = decided
                                .iter()
                                .chain(exclusions.iter())
                                .cloned()
                                .collect::<Vec<_>>();

                            Self::add_entry(
                                drafts,
                                family.representative.clone(),
                                &guard.exclusions,
                                exclusions,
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
                    let generator = Generator::Atom(EffectAtom(ty.clone()));
                    Self::add_entry(drafts, generator, decided, exclusions, engine).await;
                }

                Ty::PolyVar(_) | Ty::Inference(_) => {
                    let generator = Generator::Atom(EffectAtom(ty.clone()));
                    Self::add_entry(drafts, generator, decided, exclusions, engine).await;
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
    pub(super) async fn finish(
        mut families: BTreeMap<ErasedGenerator, Interned<Family>>,
        drafts: BTreeMap<ErasedGenerator, Draft>,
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

        Self::absorb_unguarded_labels(&mut slots, engine).await;

        if let Some(atom) = Self::lone_unguarded_atom(&slots) {
            return atom.0.clone();
        }

        let families = slots.into_iter().map(|(key, slot)| (key, slot.freeze(engine))).collect();
        engine.intern(Ty::EffectRow2(Self { families: engine.intern(families) }))
    }

    /// Adds the entry `(generator - decided - exclusions)` to its family.
    async fn add_entry(
        drafts: &mut BTreeMap<ErasedGenerator, Draft>,
        generator: Generator,
        decided: &BTreeSet<ErasedLabel>,
        exclusions: Vec<ErasedLabel>,
        engine: &TrackedEngine,
    ) {
        let Some(guard) = Self::decide_guard(&generator, decided, exclusions, engine).await else {
            return;
        };

        match drafts.entry(key_of(&generator, engine).await) {
            btree_map::Entry::Vacant(vacant) => {
                vacant.insert(Draft { representative: generator, guards: BTreeSet::from([guard]) });
            }

            btree_map::Entry::Occupied(occupied) => {
                let draft = occupied.into_mut();

                // smallest, so the result doesn't depend on input order
                if generator < draft.representative {
                    draft.representative = generator;
                }

                draft.guards.insert(guard);
            }
        }
    }

    /// Decides `exclusions` against `generator`. Returns `None` if the entry is
    /// empty.
    async fn decide_guard(
        generator: &Generator,
        decided: &BTreeSet<ErasedLabel>,
        exclusions: Vec<ErasedLabel>,
        engine: &TrackedEngine,
    ) -> Option<BTreeSet<ErasedLabel>> {
        let mut guard = decided.clone();

        for label in exclusions {
            if guard.contains(&label) {
                continue;
            }

            // an atom's guard can't be decided
            if let Generator::Label(own) = generator {
                match own.compare(&label, engine).await {
                    // this guard doesn't do anything
                    Comparison::Apart => continue,

                    // the label is excluded by itself, the entry is empty
                    Comparison::SameShape => return None,

                    // have to keep the excluded label
                    Comparison::Blocked | Comparison::WaitForInference => {}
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

    /// Normalizes `(e - L) + L` into `e + L`
    async fn absorb_unguarded_labels(
        slots: &mut BTreeMap<ErasedGenerator, Slot>,
        engine: &TrackedEngine,
    ) {
        let mut unguarded = BTreeSet::new();

        // absorbing may unguard a label, which is then absorbed in turn
        loop {
            let before = unguarded.len();
            unguarded
                .extend(slots.iter().filter_map(|(key, slot)| Self::unguarded_label(key, slot)));

            if unguarded.len() == before {
                return;
            }

            for slot in slots.values_mut() {
                if slot.excludes_any(&unguarded) {
                    let draft = slot.thaw();
                    draft.absorb(&unguarded);
                    draft.normalize(engine).await;
                }
            }
        }
    }

    /// The label of a label family that has it outright.
    fn unguarded_label(key: &ErasedGenerator, slot: &Slot) -> Option<ErasedLabel> {
        // a guarded label may still vanish, e.g. `Yield[?t] - Yield[i32]`
        if !slot.has_unguarded_entry() {
            return None;
        }

        key.by_ref().with_witness(|witness| {
            let (generator, witness) = witness.into_parts();
            generator.into_inner().as_label().map(|label| witness.part(label).cloned())
        })
    }

    /// Joins a family's guards into their common exclusions, when that is
    /// exact.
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
                if candidate.compare(other, engine).await == Comparison::Apart {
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

    /// The exclusions every guard has.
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
    fn lone_unguarded_atom(slots: &BTreeMap<ErasedGenerator, Slot>) -> Option<&EffectAtom> {
        let mut slots = slots.values();
        let (Some(slot), None) = (slots.next(), slots.next()) else {
            return None;
        };

        let Generator::Atom(atom) = slot.representative() else {
            return None;
        };

        let mut guards = slot.guard_sets();
        match (guards.next(), guards.next()) {
            (Some(guard), None) if guard.is_empty() => Some(atom),
            _ => None,
        }
    }
}

/// The key of `generator`'s family.
pub(super) fn key_of<'a>(
    generator: &'a Generator,
    engine: &'a TrackedEngine,
) -> impl Future<Output = ErasedGenerator> + Send + 'a {
    generator.erase_lifetime(engine)
}

#[cfg(test)]
mod test;
