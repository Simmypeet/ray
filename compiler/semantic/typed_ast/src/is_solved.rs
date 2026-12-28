use qbice::storage::intern::Interned;
use rayc_type::{subst::Subst, ty::Ty};

/// Returns whether no inference variable is left, other than of a lifetime.
///
/// Each implementation checks everything that its `MutSubstitutable`
/// substitutes.
pub(crate) trait IsSolved {
    fn is_solved(&self) -> bool;
}

impl IsSolved for Interned<Ty> {
    fn is_solved(&self) -> bool { !self.contains_non_lifetime_inference() }
}

impl IsSolved for Subst {
    fn is_solved(&self) -> bool { self.codomain().all(IsSolved::is_solved) }
}

#[cfg(test)]
mod tests;
