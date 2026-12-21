use rayc_symbol::linear_effect::get_effect_linearity;
use rayc_type::{
    constraint::outlives::OutlivesConstraints,
    refined::LifetimeErasable as _,
    ty::effect_row::{AtomState, EffectAtom, EffectRow, EntryView, Generator},
    where_clause::LinearEffectPredicate,
};

use crate::Solver;

/// Whether the givens prove a row linear.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinearEffectEntailment {
    Holds(OutlivesConstraints),

    /// An inference variable decides it.
    Deferred,

    /// The generators that are not linear, whatever the inference variables
    /// are.
    Fails(Vec<Generator>),
}

impl LinearEffectEntailment {
    #[must_use]
    pub const fn holds(&self) -> bool { matches!(self, Self::Holds(_)) }

    #[must_use]
    pub fn into_outlives(self) -> Option<OutlivesConstraints> {
        match self {
            Self::Holds(outlives) => Some(outlives),
            Self::Deferred | Self::Fails(_) => None,
        }
    }
}

/// The answer for one generator of a row.
enum Linearity {
    Linear,
    Undecided,
    NonLinear,
}

impl Solver {
    pub async fn entails_linear_effect(
        &self,
        predicate: &LinearEffectPredicate,
    ) -> LinearEffectEntailment {
        let (predicate, outlives) = self.normalize_with_outlives(predicate).await;
        let mut deferred = false;
        let mut non_linear = Vec::new();

        for entry in EffectRow::view_of(predicate.effect()) {
            match self.entry_linearity(&entry).await {
                Linearity::Linear => {}
                Linearity::Undecided => deferred = true,
                Linearity::NonLinear => {
                    // a generator has an entry per guard
                    if !non_linear.contains(entry.generator()) {
                        non_linear.push(entry.generator().clone());
                    }
                }
            }
        }

        if !non_linear.is_empty() {
            LinearEffectEntailment::Fails(non_linear)
        } else if deferred {
            LinearEffectEntailment::Deferred
        } else {
            LinearEffectEntailment::Holds(outlives)
        }
    }

    async fn entry_linearity(&self, entry: &EntryView<'_>) -> Linearity {
        match entry.generator() {
            Generator::Label(label) => {
                // an erroneous label is already reported
                if label.contains_error()
                    || self.engine().get_effect_linearity(label.effect_symbol_id()).await
                {
                    Linearity::Linear
                } else if entry.exclusions().into_iter().next().is_some()
                    && entry.contains_non_lifetime_inference()
                {
                    // a binding may make the guard remove the label
                    Linearity::Undecided
                } else {
                    Linearity::NonLinear
                }
            }
            // NOTE: we don't check the whether the guard has infernce variable
            // here because exlusions on the atom will never make the atom
            // itself disappear
            Generator::Atom(atom) => self.atom_linearity(atom).await,
        }
    }

    async fn atom_linearity(&self, atom: &EffectAtom) -> Linearity {
        match atom.get_atom_state() {
            AtomState::Flexible | AtomState::Stuck => return Linearity::Undecided,
            AtomState::Rigid => {}
        }

        if atom.as_ty().contains_error() {
            return Linearity::Linear;
        }

        // givens are declared without lifetimes, so a match relates none
        let erased = atom.as_ty().erase_lifetime(self.engine()).await.into_inner();
        for given in self.givens().filter_map(|given| given.as_linear_effect()) {
            let given = given.erase_lifetime(self.engine()).await.into_inner();
            if *given.effect() == erased {
                return Linearity::Linear;
            }
        }

        Linearity::NonLinear
    }
}
