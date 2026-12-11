use qbice::{Decode, Encode, Identifiable, StableHash, storage::intern::Interned};
use rayc_qbice::TrackedEngine;

use crate::{
    constraint::outlives::OutlivesConstraints,
    ty::{
        Ty,
        effect_row::{Comparison, EffectRow2, Generator, Guard},
    },
    variance::Variance,
    where_clause::{AgreementPredicate, OutlivesPredicate},
};

/// What it takes for two generators to agree.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Verdict {
    /// They agree whatever is substituted.
    Holds,

    /// They have the same shape, so they agree under these relations of
    /// its lifetimes.
    Equal(OutlivesConstraints),

    /// Only a fact of the where clause can prove it.
    Needs,
}

impl Generator {
    /// Decides what it takes for this generator and `other` to agree.
    pub async fn agreement(&self, other: &Self, engine: &TrackedEngine) -> Verdict {
        match (self, other) {
            (Self::Label(left), Self::Label(right)) => match left.compare(right, engine).await {
                Comparison::SameShape => Verdict::Equal(
                    self.equate(other, engine)
                        .await
                        .expect("labels of one shape differ only in lifetimes"),
                ),
                Comparison::Apart => Verdict::Holds,
                Comparison::Blocked | Comparison::WaitForInference => {
                    if left.is_plain() || right.is_plain() {
                        Verdict::Holds
                    } else {
                        Verdict::Needs
                    }
                }
            },

            (Self::Label(label), Self::Atom(_)) | (Self::Atom(_), Self::Label(label)) => {
                if label.is_plain() { Verdict::Holds } else { Verdict::Needs }
            }

            (Self::Atom(_), Self::Atom(_)) => {
                self.equate(other, engine).await.map_or(Verdict::Needs, Verdict::Equal)
            }
        }
    }

    /// The lifetime relations that equate two generators of one shape, or
    /// `None` if their shapes differ.
    async fn equate(&self, other: &Self, engine: &TrackedEngine) -> Option<OutlivesConstraints> {
        let pairs = self.corresponding_lifetimes(other, engine).await?;

        Some(
            pairs
                .iter()
                .flat_map(|(left, right)| {
                    OutlivesPredicate::from_relation(left, right, Variance::Invariant)
                })
                .collect(),
        )
    }

    /// Pairs the lifetimes at the same positions of two generators, or `None`
    /// if they differ up to lifetimes.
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

    /// The row of this generator alone.
    async fn into_row(self, engine: &TrackedEngine) -> Interned<Ty> {
        EffectRow2::new_effect_row([(self.into_label_or_type(), Guard::new())], engine).await
    }
}

impl AgreementPredicate {
    /// The agreements of single generators this one needs, leaving out the
    /// pairs that always agree.
    pub async fn entry_pairs(&self, engine: &TrackedEngine) -> Vec<Self> {
        let mut pairs = Vec::new();

        let rights = EffectRow2::generators_of(self.right());
        for left in EffectRow2::generators_of(self.left()) {
            for right in rights.clone() {
                let needed = match left.agreement(&right, engine).await {
                    Verdict::Holds => false,
                    Verdict::Equal(_) => left != right,
                    Verdict::Needs => true,
                };

                if needed {
                    let left = left.clone().into_owned().into_row(engine).await;
                    pairs.push(Self::new(left, right.into_owned().into_row(engine).await));
                }
            }
        }

        pairs
    }

    /// The agreements of single generators that the well-formedness of `row`
    /// needs: each pair of its entries that may disagree.
    pub async fn well_formedness_of(row: &Interned<Ty>, engine: &TrackedEngine) -> Vec<Self> {
        let mut pairs = Vec::new();

        let mut generators = EffectRow2::generators_of(row);
        while let Some(left) = generators.next() {
            for right in generators.clone() {
                if left.agreement(&right, engine).await == Verdict::Holds {
                    continue;
                }

                let left = left.clone().into_owned().into_row(engine).await;
                pairs.push(Self::new(left, right.into_owned().into_row(engine).await));
            }
        }

        pairs
    }

    /// Splits the agreement of two normalized rows into the lifetime
    /// relations of its equal generators and the facts of the rest.
    pub async fn settle(
        &self,
        engine: &TrackedEngine,
    ) -> (OutlivesConstraints, Vec<AgreementFact>) {
        let mut outlives = OutlivesConstraints::new();
        let mut facts = Vec::new();

        let rights = EffectRow2::generators_of(self.right());
        for left in EffectRow2::generators_of(self.left()) {
            for right in rights.clone() {
                match left.agreement(&right, engine).await {
                    Verdict::Holds => {}
                    Verdict::Equal(required) => outlives = outlives.union(required),
                    Verdict::Needs => {
                        let fact = AgreementFact {
                            left: left.clone().into_owned(),
                            right: right.into_owned(),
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

        let rights = EffectRow2::generators_of(self.right());
        for left in EffectRow2::generators_of(self.left()) {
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

/// The given agreements at a site, one fact per shape.
#[derive(Debug, Clone, Default, PartialEq, Eq, StableHash, Encode, Decode, Identifiable)]
pub struct AgreementFacts {
    facts: Vec<AgreementFact>,
}

impl AgreementFacts {
    /// Adds `fact` unless one of its shape is known. Returns the lifetime
    /// relations that equate it with that one, which the where clause must
    /// state.
    pub async fn insert(
        &mut self,
        fact: AgreementFact,
        engine: &TrackedEngine,
    ) -> OutlivesConstraints {
        for known in &self.facts {
            if let Some(required) = known.gives(&fact.left, &fact.right, engine).await {
                return required;
            }
        }

        self.facts.push(fact);
        OutlivesConstraints::new()
    }

    /// Proves `left ~ right`, preferring a fact that relates no lifetimes.
    async fn prove(
        &self,
        left: &Generator,
        right: &Generator,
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

/// A given agreement of two generators, settled where it's given.
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode, Identifiable,
)]
pub struct AgreementFact {
    left: Generator,
    right: Generator,
}

impl AgreementFact {
    /// Returns the lifetime relations under which this fact gives
    /// `left ~ right`, in either order.
    async fn gives(
        &self,
        left: &Generator,
        right: &Generator,
        engine: &TrackedEngine,
    ) -> Option<OutlivesConstraints> {
        for (for_left, for_right) in [(&self.left, &self.right), (&self.right, &self.left)] {
            let Some(required) = left.equate(for_left, engine).await else { continue };
            let Some(also) = right.equate(for_right, engine).await else { continue };

            return Some(required.union(also));
        }

        None
    }
}
