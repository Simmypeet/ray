use qbice::{Decode, Encode, StableHash};
use rayc_qbice::TrackedEngine;

use crate::ty::{Ty, TyKind, effect_row::EffectLabel};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
pub enum LabelComparison {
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

impl EffectLabel {
    #[must_use]
    pub async fn compare(&self, other: &Self, engine: &TrackedEngine) -> LabelComparison {
        if self.effect_symbol_id != other.effect_symbol_id {
            return LabelComparison::Apart;
        }

        let self_args = self.arguments();
        let other_args = other.arguments();

        if self_args.len() != other_args.len() {
            return LabelComparison::Apart;
        }

        let mut comparison = LabelComparison::SameShape;
        let mut pairs = Vec::new();

        // initialize the pairs of arguments to compare
        for (l, r) in self_args.interned_iter().zip(other_args.interned_iter()) {
            // early exit if the arguments have the same shape
            if Ty::corresponding_lifetimes(l, r, engine).await.is_some() {
                continue;
            }

            pairs.push((l, r));
        }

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
                    comparison = comparison.min(LabelComparison::WaitForInference);
                }

                (assoc @ Ty::Application(_), other) | (other, assoc @ Ty::Application(_))
                    if assoc.is_instance_associated() =>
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
                        LabelComparison::WaitForInference
                    } else {
                        LabelComparison::Blocked
                    };

                    comparison = comparison.min(this_comparison);
                }

                (Ty::PolyVar(_), _) | (_, Ty::PolyVar(_)) => {
                    comparison = comparison.min(LabelComparison::Blocked);
                }

                (Ty::Application(l_app), Ty::Application(r_app)) => {
                    let Some(args) = l_app.structural_match(r_app) else {
                        return LabelComparison::Apart;
                    };

                    pairs.extend(args);
                }

                // Rows whose labels all match, argument by argument, and whose
                // tails are equal modulo lifetimes.
                (Ty::EffectRow(left_row), Ty::EffectRow(right_row)) => {
                    let labels = left_row.match_labels(right_row);
                    if !labels.is_exact() {
                        return LabelComparison::Apart;
                    }

                    for (left_label, right_label) in labels.matched() {
                        let Some(arguments) = left_label.structural_match(right_label) else {
                            return LabelComparison::Apart;
                        };

                        pairs.extend(arguments);
                    }

                    match (left_row.tail(), right_row.tail()) {
                        (None, None) => {}
                        (Some(left), Some(right)) => pairs.push((left, right)),
                        (None, Some(_)) | (Some(_), None) => return LabelComparison::Apart,
                    }
                }

                (Ty::EffectRow2(_), Ty::EffectRow2(_)) => {
                    // must either `Same` or `Blocked`
                    if Ty::corresponding_lifetimes(l, r, engine).await.is_some() {
                        continue;
                    }

                    comparison = comparison.min(LabelComparison::Blocked);
                }

                _ => return LabelComparison::Apart,
            }
        }

        comparison
    }
}
