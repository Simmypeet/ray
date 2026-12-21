use rayc_symbol::linear_effect::get_effect_linearity;
use rayc_type::{
    constraint::outlives::OutlivesConstraints,
    refined::LifetimeErasable as _,
    ty::effect_row::{AtomState, EffectAtom, EffectRow, Generator},
    where_clause::LinearEffectPredicate,
};

use crate::Solver;

/// Whether the givens prove a row linear.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinearEffectEntailment {
    Holds(OutlivesConstraints),

    /// An inference variable decides it.
    Deferred,

    /// The generators that are not linear.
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

        for generator in EffectRow::generators_of(predicate.effect()) {
            match self.generator_linearity(&generator).await {
                Linearity::Linear => {}
                Linearity::Undecided => deferred = true,
                Linearity::NonLinear => non_linear.push(generator.into_owned()),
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

    async fn generator_linearity(&self, generator: &Generator) -> Linearity {
        match generator {
            Generator::Label(label) => {
                // an erroneous label is already reported
                if label.contains_error()
                    || self.engine().get_effect_linearity(label.effect_symbol_id()).await
                {
                    Linearity::Linear
                } else {
                    Linearity::NonLinear
                }
            }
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
