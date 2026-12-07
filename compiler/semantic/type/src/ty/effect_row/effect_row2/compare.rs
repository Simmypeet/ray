use qbice::{Decode, Encode, StableHash, storage::intern::Interned};
use rayc_qbice::TrackedEngine;

use super::AtomState;
use crate::ty::{
    Ty, TyKind,
    effect_row::{EffectAtom, EffectLabel, Generator},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
pub enum Comparison {
    /// Two labels are distinct for sure, no substitutions can make them equal.
    Apart = 0,

    /// Neither "apart" or "same" can tell for sure, future instantiations of
    /// poly variables or instance associated types reductions will tell.
    Blocked = 1,

    /// The labels contains inference variables, we'll have to wait until the
    /// inference variables are resolved to later determine.
    WaitForInference = 2,

    /// Two labels have the same shape (up to lifetime erasure).
    SameShape = 3,
}

impl EffectAtom {
    #[must_use]
    pub async fn compare(&self, other: &Self, engine: &TrackedEngine) -> Comparison {
        compare_loop(vec![(&self.0, &other.0)], engine).await
    }
}

impl Generator {
    #[must_use]
    pub async fn compare(&self, other: &Self, engine: &TrackedEngine) -> Comparison {
        match (self, other) {
            (Self::Label(l), Self::Label(r)) => l.compare(r, engine).await,
            (Self::Atom(l), Self::Atom(r)) => l.compare(r, engine).await,

            (Self::Atom(atom), Self::Label(_)) | (Self::Label(_), Self::Atom(atom)) => {
                match atom.get_atom_state() {
                    AtomState::Stuck | AtomState::Flexible => Comparison::WaitForInference,

                    AtomState::Rigid => Comparison::Blocked,
                }
            }
        }
    }
}

async fn compare_loop(
    mut pairs: Vec<(&Interned<Ty>, &Interned<Ty>)>,
    engine: &TrackedEngine,
) -> Comparison {
    let mut comparison = Comparison::SameShape;

    while let Some((l, r)) = pairs.pop() {
        // if both are the same, or both are lifetimes, we can skip
        if l == r
            || matches!(
                (l.kind_of(engine).await, r.kind_of(engine).await),
                (TyKind::Lifetime, TyKind::Lifetime)
            )
        {
            continue;
        }

        match (&**l, &**r) {
            (Ty::Inference(_), _) | (_, Ty::Inference(_)) => {
                comparison = comparison.min(Comparison::WaitForInference);
            }

            (assoc @ Ty::Application(_), other) | (other, assoc @ Ty::Application(_))
                if assoc.is_projection() =>
            {
                // if both happens to be the same associated type with same
                // shape, we can skip
                if Ty::corresponding_lifetimes(l, r, engine).await.is_some() {
                    continue;
                }

                // if the associated type contains a non-lifetime inference
                // variable, it may reduce to a type that matches the other
                // type, so we have to hold back.
                let this_comparison = if assoc.contains_non_lifetime_inference() {
                    Comparison::WaitForInference
                } else {
                    Comparison::Blocked
                };

                comparison = comparison.min(this_comparison);
            }

            (Ty::PolyVar(_), _) | (_, Ty::PolyVar(_)) => {
                comparison = comparison.min(Comparison::Blocked);
            }

            (Ty::Application(l_app), Ty::Application(r_app)) => {
                let Some(args) = l_app.structural_match(r_app) else {
                    return Comparison::Apart;
                };

                pairs.extend(args);
            }

            // Rows whose labels all match, argument by argument, and whose
            // tails are equal modulo lifetimes.
            (Ty::EffectRow(left_row), Ty::EffectRow(right_row)) => {
                let labels = left_row.match_labels(right_row);
                if !labels.is_exact() {
                    return Comparison::Apart;
                }

                for (left_label, right_label) in labels.matched() {
                    let Some(arguments) = left_label.structural_match(right_label) else {
                        return Comparison::Apart;
                    };

                    pairs.extend(arguments);
                }

                match (left_row.tail(), right_row.tail()) {
                    (None, None) => {}
                    (Some(left), Some(right)) => pairs.push((left, right)),
                    (None, Some(_)) | (Some(_), None) => return Comparison::Apart,
                }
            }

            (Ty::EffectRow2(_), Ty::EffectRow2(_)) => {
                // must either `Same` or `Blocked`
                if Ty::corresponding_lifetimes(l, r, engine).await.is_some() {
                    continue;
                }

                if l.contains_non_lifetime_inference() || r.contains_non_lifetime_inference() {
                    comparison = comparison.min(Comparison::WaitForInference);
                } else {
                    comparison = comparison.min(Comparison::Blocked);
                }
            }

            _ => return Comparison::Apart,
        }
    }

    comparison
}

impl EffectLabel {
    #[must_use]
    pub async fn compare(&self, other: &Self, engine: &TrackedEngine) -> Comparison {
        if self.effect_symbol_id != other.effect_symbol_id {
            return Comparison::Apart;
        }

        let self_args = self.arguments();
        let other_args = other.arguments();

        if self_args.len() != other_args.len() {
            return Comparison::Apart;
        }

        let mut pairs = Vec::new();

        // initialize the pairs of arguments to compare
        for (l, r) in self_args.interned_iter().zip(other_args.interned_iter()) {
            // early exit if the arguments have the same shape
            if Ty::corresponding_lifetimes(l, r, engine).await.is_some() {
                continue;
            }

            pairs.push((l, r));
        }

        compare_loop(pairs, engine).await
    }
}
