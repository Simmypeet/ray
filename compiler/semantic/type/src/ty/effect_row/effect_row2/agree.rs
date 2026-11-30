//! Agreement: whether two rows give each instance they share the same label.

use qbice::{Decode, Encode, Identifiable, StableHash, storage::intern::Interned};
use rayc_qbice::TrackedEngine;

use crate::{
    constraint::outlives::OutlivesConstraints,
    refined::LifetimeErasable,
    ty::{
        Ty,
        effect_row::{
            Base, EffectLabel, EffectRow2, ErasedLabel,
            compare::LabelComparison,
            effect_row2::{Entry, EntryView},
        },
    },
    variance::Variance,
    where_clause::{AgreementPredicate, OutlivesPredicate},
};

/// What it takes for two entries to agree.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Verdict {
    /// They agree whatever is substituted.
    Holds,

    /// They have the same generator, so they agree under these relations of
    /// its lifetimes.
    Equal(OutlivesConstraints),

    /// Only a fact of the where clause can prove it.
    Needs,
}

impl EntryView<'_> {
    /// Decides what it takes for this entry and `other` to agree.
    pub async fn agreement(&self, other: &EntryView<'_>, engine: &TrackedEngine) -> Verdict {
        match (&*self.base, &*other.base) {
            (Base::Label(left), Base::Label(right)) => match left.compare(right, engine).await {
                LabelComparison::Same => Verdict::Equal(self.equate(other, engine).await),
                LabelComparison::Apart => Verdict::Holds,
                LabelComparison::Blocked | LabelComparison::WaitForInference => {
                    if left.is_plain()
                        || right.is_plain()
                        || self.excludes(right, engine).await
                        || other.excludes(left, engine).await
                    {
                        Verdict::Holds
                    } else {
                        Verdict::Needs
                    }
                }
            },

            (Base::Label(label), Base::Atom(_)) => Self::label_against(label, other, engine).await,
            (Base::Atom(_), Base::Label(label)) => Self::label_against(label, self, engine).await,

            (Base::Atom(left), Base::Atom(right)) => {
                Ty::corresponding_lifetimes(left.as_ty(), right.as_ty(), engine)
                    .await
                    .map_or(Verdict::Needs, |pairs| Verdict::Equal(Self::invariant(&pairs)))
            }
        }
    }

    async fn label_against(
        label: &EffectLabel,
        atom: &EntryView<'_>,
        engine: &TrackedEngine,
    ) -> Verdict {
        if label.is_plain() || atom.excludes(label, engine).await {
            Verdict::Holds
        } else {
            Verdict::Needs
        }
    }

    async fn excludes(&self, label: &EffectLabel, engine: &TrackedEngine) -> bool {
        self.guard.contains(&label.erase_lifetime(engine).await)
    }

    /// The lifetime relations that equate the generators of two entries
    /// with the same generator.
    async fn equate(&self, other: &EntryView<'_>, engine: &TrackedEngine) -> OutlivesConstraints {
        let pairs = self
            .base
            .corresponding_lifetimes(&other.base, engine)
            .await
            .expect("entries of one generator differ only in lifetimes");

        Self::invariant(&pairs)
    }

    /// Relates each pair of corresponding lifetimes both ways.
    fn invariant(pairs: &[(Interned<Ty>, Interned<Ty>)]) -> OutlivesConstraints {
        pairs
            .iter()
            .flat_map(|(left, right)| {
                OutlivesPredicate::from_relation(left, right, Variance::Invariant)
            })
            .collect()
    }

    /// Whether what a fact says about this entry holds for `goal`, in an
    /// agreement with `other`.
    async fn speaks_for(
        &self,
        goal: &EntryView<'_>,
        other: &EntryView<'_>,
        engine: &TrackedEngine,
    ) -> bool {
        if !self.base.has_same_shape(&goal.base, engine).await {
            return false;
        }

        for label in self.guard.iter() {
            if !(goal.guard.contains(label)
                || label.is_plain()
                || other.cannot_have(label, engine).await)
            {
                return false;
            }
        }

        true
    }

    /// Whether this entry has no instance `label` under any substitution.
    async fn cannot_have(&self, label: &ErasedLabel, engine: &TrackedEngine) -> bool {
        if self.guard.contains(label) {
            return true;
        }

        match &*self.base {
            Base::Label(own) => own.compare(label, engine).await == LabelComparison::Apart,
            Base::Atom(_) => false,
        }
    }

    /// The row of this entry alone.
    async fn into_row(self, engine: &TrackedEngine) -> Interned<Ty> {
        let entry = self.base.into_owned().into_label_or_type();
        let guard = self.guard.into_owned().into_iter().collect();
        EffectRow2::new_effect_row([(entry, guard)], engine).await
    }
}

impl Base {
    /// Pairs the lifetimes at the same positions of two bases, or `None` if
    /// they differ up to lifetimes.
    async fn corresponding_lifetimes(
        &self,
        other: &Self,
        engine: &TrackedEngine,
    ) -> Option<Vec<(Interned<Ty>, Interned<Ty>)>> {
        match (self, other) {
            (Self::Label(left), Self::Label(right)) => {
                if left.effect_symbol_id() != right.effect_symbol_id()
                    || left.arguments().len() != right.arguments().len()
                {
                    return None;
                }

                let mut pairs = Vec::new();
                for (left, right) in
                    left.arguments().interned_iter().zip(right.arguments().interned_iter())
                {
                    pairs.extend(Ty::corresponding_lifetimes(left, right, engine).await?);
                }

                Some(pairs)
            }

            (Self::Atom(left), Self::Atom(right)) => {
                Ty::corresponding_lifetimes(left.as_ty(), right.as_ty(), engine).await
            }

            (Self::Label(_), Self::Atom(_)) | (Self::Atom(_), Self::Label(_)) => None,
        }
    }
}

impl AgreementPredicate {
    /// The agreements of single entries this one needs, leaving out the
    /// pairs that always agree.
    pub async fn entry_pairs(&self, engine: &TrackedEngine) -> Vec<Self> {
        let mut pairs = Vec::new();

        let rights = EffectRow2::view_of(self.right());
        for left in EffectRow2::view_of(self.left()) {
            for right in rights.clone() {
                let needed = match left.agreement(&right, engine).await {
                    Verdict::Holds => false,
                    Verdict::Equal(_) => left.base != right.base,
                    Verdict::Needs => true,
                };

                if needed {
                    let left = left.clone().into_row(engine).await;
                    pairs.push(Self::new(left, right.into_row(engine).await));
                }
            }
        }

        pairs
    }

    /// Splits the agreement of two normalized rows into the lifetime
    /// relations of its equal entries and the facts of the rest.
    pub async fn settle(
        &self,
        engine: &TrackedEngine,
    ) -> (OutlivesConstraints, Vec<AgreementFact>) {
        let mut outlives = OutlivesConstraints::new();
        let mut facts = Vec::new();

        let rights = EffectRow2::view_of(self.right());
        for left in EffectRow2::view_of(self.left()) {
            for right in rights.clone() {
                match left.agreement(&right, engine).await {
                    Verdict::Holds => {}
                    Verdict::Equal(required) => outlives = outlives.union(required),
                    Verdict::Needs => {
                        let fact = AgreementFact {
                            left: left.clone().into_entry(),
                            right: right.into_entry(),
                        };

                        if !facts.contains(&fact) {
                            facts.push(fact);
                        }
                    }
                }
            }
        }

        (outlives, facts)
    }

    /// Returns the lifetime relations under which `facts` prove this
    /// agreement of two normalized rows, or `None` if they don't.
    pub async fn entailed_by(
        &self,
        facts: &AgreementFacts,
        engine: &TrackedEngine,
    ) -> Option<OutlivesConstraints> {
        let mut required = OutlivesConstraints::new();

        let rights = EffectRow2::view_of(self.right());
        for left in EffectRow2::view_of(self.left()) {
            for right in rights.clone() {
                let found = match left.agreement(&right, engine).await {
                    Verdict::Holds => continue,
                    Verdict::Equal(required) => required,
                    Verdict::Needs => facts.prove(&left, &right, engine).await?,
                };

                required = required.union(found);
            }
        }

        Some(required)
    }
}

/// The given agreements at a site, with only the most general fact of each
/// shape: one whose guards are subsets of another's covers it.
#[derive(Debug, Clone, Default, PartialEq, Eq, StableHash, Encode, Decode, Identifiable)]
pub struct AgreementFacts {
    facts: Vec<AgreementFact>,
}

impl AgreementFacts {
    /// Adds `fact` unless a fact of its shape covers it, dropping the facts it
    /// covers. Returns the lifetime relations that equate it with a fact of
    /// its shape, which the where clause must state.
    pub async fn insert(
        &mut self,
        fact: AgreementFact,
        engine: &TrackedEngine,
    ) -> OutlivesConstraints {
        let mut required = None;
        let mut index = 0;

        while index < self.facts.len() {
            let Some(aligned) = fact.align(&self.facts[index], engine).await else {
                index += 1;
                continue;
            };

            if required.is_none() {
                required = Some(aligned.equate(engine).await);
            }

            // facts of one shape don't cover each other, so nothing is left to drop
            if aligned.theirs_covers_mine() {
                return required.unwrap_or_default();
            }

            if aligned.mine_covers_theirs() {
                self.facts.remove(index);
            } else {
                index += 1;
            }
        }

        self.facts.push(fact);
        required.unwrap_or_default()
    }

    /// Proves `left ~ right`, preferring a fact that relates no lifetimes.
    async fn prove(
        &self,
        left: &EntryView<'_>,
        right: &EntryView<'_>,
        engine: &TrackedEngine,
    ) -> Option<OutlivesConstraints> {
        let mut proved = None;

        for fact in &self.facts {
            let Some(found) = fact.gives(left, right, engine).await else { continue };

            if found.is_empty() {
                return Some(found);
            }

            proved.get_or_insert(found);
        }

        proved
    }
}

/// Two facts of one shape, entry by entry.
struct Aligned<'s> {
    mine: [&'s Entry; 2],
    theirs: [&'s Entry; 2],
}

impl Aligned<'_> {
    async fn equate(&self, engine: &TrackedEngine) -> OutlivesConstraints {
        let mut required = OutlivesConstraints::new();
        for (mine, theirs) in self.mine.iter().zip(&self.theirs) {
            required = required.union(mine.view().equate(&theirs.view(), engine).await);
        }

        required
    }

    /// Whether their fact speaks for every family this one does.
    fn theirs_covers_mine(&self) -> bool {
        self.mine.iter().zip(&self.theirs).all(|(mine, theirs)| theirs.guard.is_subset(&mine.guard))
    }

    fn mine_covers_theirs(&self) -> bool {
        self.mine.iter().zip(&self.theirs).all(|(mine, theirs)| mine.guard.is_subset(&theirs.guard))
    }
}

/// A given agreement of two entries, settled where it's given.
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode, Identifiable,
)]
pub struct AgreementFact {
    left: Entry,
    right: Entry,
}

impl AgreementFact {
    /// Pairs the entries of two facts with the same shape, in either order.
    async fn align<'s>(&'s self, other: &'s Self, engine: &TrackedEngine) -> Option<Aligned<'s>> {
        for (left, right) in [(&other.left, &other.right), (&other.right, &other.left)] {
            if self.left.base.has_same_shape(&left.base, engine).await
                && self.right.base.has_same_shape(&right.base, engine).await
            {
                return Some(Aligned { mine: [&self.left, &self.right], theirs: [left, right] });
            }
        }

        None
    }

    /// Returns the lifetime relations under which this fact gives
    /// `left ~ right`, in either order.
    async fn gives(
        &self,
        left: &EntryView<'_>,
        right: &EntryView<'_>,
        engine: &TrackedEngine,
    ) -> Option<OutlivesConstraints> {
        let (first, second) = (self.left.view(), self.right.view());

        for (for_left, for_right) in [(&first, &second), (&second, &first)] {
            if for_left.speaks_for(left, right, engine).await
                && for_right.speaks_for(right, left, engine).await
            {
                let required = left.equate(for_left, engine).await;
                return Some(required.union(right.equate(for_right, engine).await));
            }
        }

        None
    }
}
