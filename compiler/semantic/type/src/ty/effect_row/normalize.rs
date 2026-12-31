use std::{collections::BTreeMap, ops::Deref};

use qbice::storage::intern::Interned;
use rayc_qbice::TrackedEngine;

use super::{EffectAtom, EffectRow, ErasedGenerator, Family, Generator, Guard, LabelOrType};
use crate::{
    refined::LifetimeErasable,
    ty::{
        Ty,
        application::View,
        effect_row::{Comparison, ErasedLabel},
    },
};

/// A guard in a [`Draft`], interned already if the old row had it.
enum DraftGuard {
    Old(Interned<Guard>),
    New(Guard),
}

impl Deref for DraftGuard {
    type Target = Guard;

    fn deref(&self) -> &Guard {
        match self {
            Self::Old(guard) => guard,
            Self::New(guard) => guard,
        }
    }
}

/// A family that differs from the old row's; it's gone if it has no guards.
pub(super) struct Draft {
    representative: Generator,

    /// None of them contains another.
    guards: Vec<DraftGuard>,
}

impl Draft {
    pub(super) fn new(
        representative: Generator,
        guards: impl IntoIterator<Item = Interned<Guard>>,
    ) -> Self {
        Self { representative, guards: guards.into_iter().map(DraftGuard::Old).collect() }
    }

    fn thaw(family: &Family) -> Self {
        Self::new(family.representative.clone(), family.guards.iter().cloned())
    }

    /// Adds `guard`, dropping the ones it makes redundant.
    fn add(&mut self, guard: Guard) {
        self.guards.retain(|kept| !guard.is_subset(kept));
        self.guards.push(DraftGuard::New(guard));
    }

    fn freeze(self, engine: &TrackedEngine) -> Interned<Family> {
        let guards = self
            .guards
            .into_iter()
            .map(|guard| match guard {
                DraftGuard::Old(guard) => guard,
                DraftGuard::New(guard) => engine.intern(guard),
            })
            .collect();

        engine.intern(Family { representative: self.representative, guards })
    }
}

/// The entry `(generator - decided - exclusions)` that two others imply.
struct Implied {
    key: ErasedGenerator,

    /// Known to matter to the generator already.
    decided: Guard,
    exclusions: Guard,
}

/// Saturates an old row with new entries.
pub(super) struct Saturator<'a> {
    old: Option<&'a EffectRow>,

    /// The families that changed, which replace the old ones.
    drafts: BTreeMap<ErasedGenerator, Draft>,

    /// New entries to combine with the others.
    ///
    /// Invariant: all other entries are saturated together.
    fresh: Vec<(ErasedGenerator, Guard)>,

    engine: &'a TrackedEngine,
}

impl<'a> Saturator<'a> {
    pub(super) const fn new(old: Option<&'a EffectRow>, engine: &'a TrackedEngine) -> Self {
        Self { old, drafts: BTreeMap::new(), fresh: Vec::new(), engine }
    }

    /// Replaces an old family by `draft`, which may only drop some guards and
    /// change lifetimes.
    pub(super) fn replace_family(&mut self, key: ErasedGenerator, draft: Draft) {
        self.drafts.insert(key, draft);
    }

    fn is_unchanged(&self) -> bool { self.drafts.is_empty() }

    fn old_family(&self, key: &ErasedGenerator) -> Option<&'a Family> {
        self.old.and_then(|old| old.families.get(key)).map(|family| &**family)
    }

    /// The old families that no draft replaces.
    fn old_families(&self) -> impl Iterator<Item = (&'a ErasedGenerator, &'a Interned<Family>)> {
        self.old
            .into_iter()
            .flat_map(|old| old.families.iter())
            .filter(|(key, _)| !self.drafts.contains_key(key))
    }

    fn keys(&self) -> impl Iterator<Item = &ErasedGenerator> {
        self.old_families().map(|(key, _)| key).chain(self.drafts.keys())
    }

    fn guards_of(&self, key: &ErasedGenerator) -> impl Iterator<Item = &Guard> {
        let draft = self.drafts.get(key);
        let old = if draft.is_none() { self.old_family(key) } else { None };

        draft
            .into_iter()
            .flat_map(|draft| draft.guards.iter().map(|guard| &**guard))
            .chain(old.into_iter().flat_map(Family::guards))
    }

    /// Adds the term `(term - decided - exclusions)`, splicing `term` if it's
    /// a row.
    pub(super) async fn add_term(&mut self, term: LabelOrType, decided: &Guard, exclusions: Guard) {
        match term {
            LabelOrType::Label(label) => {
                self.add_entry(Generator::Label(label), decided, exclusions).await;
            }

            LabelOrType::Type(ty) => match &*ty {
                Ty::EffectRow(row) => {
                    // decided against the outer term, not the inner ones
                    let outer = decided
                        .exclusions()
                        .chain(exclusions.exclusions())
                        .cloned()
                        .collect::<Guard>();

                    for (generator, guard) in row.entries() {
                        self.add_entry(generator.clone(), guard, outer.clone()).await;
                    }
                }

                // an error is an atom, so that it isn't reported again
                Ty::Application(app)
                    if app.is_instance_associated() || matches!(app.view(), View::Error) =>
                {
                    let generator = Generator::Atom(EffectAtom(ty.clone()));
                    self.add_entry(generator, decided, exclusions).await;
                }

                Ty::PolyVar(_) | Ty::Inference(_) => {
                    let generator = Generator::Atom(EffectAtom(ty.clone()));
                    self.add_entry(generator, decided, exclusions).await;
                }

                _ => panic!(
                    "must be either polyvar, inference, instance application, or effect row, \
                     found {ty:?}"
                ),
            },
        }
    }

    async fn add_entry(&mut self, generator: Generator, decided: &Guard, exclusions: Guard) {
        let Some(guard) = self.decide_guard(&generator, decided, exclusions).await else {
            return;
        };

        let key = key_of(&generator, self.engine).await;
        self.offer_representative(&key, generator);
        self.insert(key, guard);
    }

    /// Makes `generator` represent its family if it's the smallest, so that
    /// the result doesn't depend on input order.
    fn offer_representative(&mut self, key: &ErasedGenerator, generator: Generator) {
        if let Some(draft) = self.drafts.get_mut(key) {
            if draft.guards.is_empty() || generator < draft.representative {
                draft.representative = generator;
            }
            return;
        }

        let draft = match self.old_family(key) {
            Some(family) if family.representative <= generator => return,
            Some(family) => Draft { representative: generator, ..Draft::thaw(family) },
            None => Draft::new(generator, []),
        };
        self.drafts.insert(key.clone(), draft);
    }

    /// Adds an entry of a family that has a representative, unless another
    /// entry has all of it.
    fn insert(&mut self, key: ErasedGenerator, guard: Guard) {
        if self.guards_of(&key).any(|kept| kept.is_subset(&guard)) {
            return;
        }

        if !self.drafts.contains_key(&key) {
            let family = self.old_family(&key).expect("the family has a representative");
            self.drafts.insert(key.clone(), Draft::thaw(family));
        }

        let draft = self.drafts.get_mut(&key).expect("just inserted");
        draft.add(guard.clone());
        self.fresh.push((key, guard));
    }

    /// Decides `exclusions` against `generator`. Returns `None` if the entry is
    /// empty.
    async fn decide_guard(
        &self,
        generator: &Generator,
        decided: &Guard,
        exclusions: Guard,
    ) -> Option<Guard> {
        let mut guard = decided.clone();

        for label in exclusions {
            if guard.contains(&label) {
                continue;
            }

            // an atom's guard can't be decided
            if let Generator::Label(own) = generator {
                match own.compare(&label, self.engine).await {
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

    // NOTE: exponential in the worst case, as any canonical form is: whether a
    // family's guards may all exclude one label is a clique problem.
    async fn saturate(&mut self) {
        while let Some((key, guard)) = self.fresh.pop() {
            // a smaller guard replaced it since, and is combined instead
            if !self.guards_of(&key).any(|kept| *kept == guard) {
                continue;
            }

            let mut implied = Vec::new();
            self.cut(&key, &guard, &mut implied);
            self.clash(&key, &guard, &mut implied).await;

            for Implied { key, decided, exclusions } in implied {
                if let Some(guard) = self.decide_guard(&key, &decided, exclusions).await {
                    self.insert(key, guard);
                }
            }
        }
    }

    /// `g - L - G` and `L - H` imply `g - G - H`, with the entry as either.
    fn cut(&self, key: &ErasedGenerator, guard: &Guard, implied: &mut Vec<Implied>) {
        let own = key.erased_label();
        if own.is_none() && guard.is_empty() {
            return;
        }

        for other_key in self.keys() {
            let filled = other_key.erased_label().filter(|label| guard.contains(label));

            for other in self.guards_of(other_key) {
                if let Some(label) = &filled {
                    implied.push(Implied {
                        key: key.clone(),
                        decided: guard.without(label).cloned().collect(),
                        exclusions: other.clone(),
                    });
                }

                if let Some(own) = own.as_ref().filter(|own| other.contains(own)) {
                    implied.push(Implied {
                        key: other_key.clone(),
                        decided: other.without(own).cloned().collect(),
                        exclusions: guard.clone(),
                    });
                }
            }
        }
    }

    /// `g - L - G` and `g - K - H` imply `g - G - H` if `L` and `K` are apart.
    async fn clash(&self, key: &ErasedGenerator, guard: &Guard, implied: &mut Vec<Implied>) {
        // 3^n :D This is juicy
        for other in self.guards_of(key) {
            // a label both exclude would stay excluded
            for label in guard.difference(other) {
                for other_label in other.difference(guard) {
                    if label.compare(other_label, self.engine).await != Comparison::Apart {
                        continue;
                    }

                    let mut decided = guard.without(label).cloned().collect::<Guard>();
                    decided.extend(other.without(other_label).cloned());
                    implied.push(Implied { key: key.clone(), decided, exclusions: Guard::new() });
                }
            }
        }
    }

    pub(super) async fn finish(mut self) -> Interned<Ty> {
        self.saturate().await;

        let mut families = self
            .old_families()
            .map(|(key, family)| (key.clone(), family.clone()))
            .collect::<BTreeMap<_, _>>();
        families.extend(
            self.drafts
                .into_iter()
                .filter(|(_, draft)| !draft.guards.is_empty())
                .map(|(key, draft)| (key, draft.freeze(self.engine))),
        );

        if let Some(atom) = lone_unguarded_atom(&families) {
            return atom.0.clone();
        }

        self.engine.intern(Ty::EffectRow(EffectRow { families: self.engine.intern(families) }))
    }
}

impl EffectRow {
    /// A smart constructor.
    pub async fn new_effect_row(
        terms: impl IntoIterator<Item = (LabelOrType, Guard)>,
        engine: &TrackedEngine,
    ) -> Interned<Ty> {
        let mut saturator = Saturator::new(None, engine);
        for (term, exclusions) in terms {
            saturator.add_term(term, &Guard::new(), exclusions).await;
        }

        saturator.finish().await
    }

    /// The row `row + terms`, or `row` itself if it has them already.
    pub async fn extend(
        row: &Interned<Ty>,
        terms: impl IntoIterator<Item = (LabelOrType, Guard)>,
        engine: &TrackedEngine,
    ) -> Interned<Ty> {
        let (old, atom) = Self::row_or_atom(row);

        let mut saturator = Saturator::new(old, engine);
        for (term, exclusions) in terms {
            saturator.add_term(term, &Guard::new(), exclusions).await;
        }

        if saturator.is_unchanged() {
            return row.clone();
        }

        if let Some(atom) = atom {
            saturator.add_entry(atom, &Guard::new(), Guard::new()).await;
        }

        saturator.finish().await
    }
}

impl ErasedGenerator {
    fn erased_label(&self) -> Option<ErasedLabel> {
        self.by_ref().with_witness(|witness| {
            let (generator, witness) = witness.into_parts();
            generator.into_inner().as_label().map(|label| witness.part(label).cloned())
        })
    }
}

/// Returns the atom if the row is a single unguarded atom.
fn lone_unguarded_atom(
    families: &BTreeMap<ErasedGenerator, Interned<Family>>,
) -> Option<&EffectAtom> {
    let mut families = families.values();
    let (Some(family), None) = (families.next(), families.next()) else {
        return None;
    };

    // an unguarded entry leaves its family no other
    let is_unguarded = family.guards().any(Guard::is_empty);
    family.representative.as_atom().filter(|_| is_unguarded)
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
