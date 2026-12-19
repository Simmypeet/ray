use qbice::storage::intern::Interned;
use rayc_type::ty::{Mutability, Ty, lifetime::Lifetime};
use rayc_typed_ast::typed_expr::{
    TypedExprID, TypedExprKind, deref::Deref, never_to_any::NeverToAny, ref_of::RefOf,
};

use crate::tast_builder::TAstBuilder;

/// The coercion applied to an expression of reference type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Coercion {
    /// Reborrows the referenced place as a reference of this mutability.
    Reborrow(Mutability),
}

impl TAstBuilder {
    /// Coerces `expression` to `expected` when a never or reference coercion
    /// applies, and returns the expression to use in its place.
    pub async fn coerce(
        &mut self,
        expression: TypedExprID,
        expected: &Interned<Ty>,
    ) -> TypedExprID {
        let actual = self.force_latest_head(&self.type_of_expression(expression)).await;
        let expected = self.force_latest_head(expected).await;

        if actual.is_never() && !expected.is_never() {
            let span = self.span_of_expression(expression);
            return self.insert_expression(
                TypedExprKind::NeverToAny(NeverToAny::new(expression)),
                span,
                expected,
            );
        }

        // Only a reference coerces, and only to another pointer type.
        let (Some(actual), Some(expected)) =
            (actual.as_reference_view(), expected.as_reference_view())
        else {
            return expression;
        };

        // A coercion never turns a shared reference into a mutable pointer;
        // the type relation reports that mismatch.
        #[expect(clippy::unnested_or_patterns)]
        let coercion = match (actual.mutability(), expected.mutability()) {
            // immutable to mutable is not allowed!
            (Mutability::Immutable, Mutability::Mutable)
            // nothing to do if everything is the same
            | (Mutability::Immutable, Mutability::Immutable) => return expression,

            // either reborrow to immutable or mutable
            (Mutability::Mutable, mutability) => Coercion::Reborrow(mutability),
        };

        match coercion {
            Coercion::Reborrow(mutability) => self.reborrow(expression, mutability).await,
        }
    }

    /// Borrows the place referenced by `reference` again, as the reference
    /// `reference.*.&` of the given mutability.
    ///
    /// # Panics
    ///
    /// Panics if `reference` is not of reference type.
    async fn reborrow(&mut self, reference: TypedExprID, mutability: Mutability) -> TypedExprID {
        let span = self.span_of_expression(reference);
        let ty = self.force_latest_head(&self.type_of_expression(reference)).await;
        let pointee =
            ty.as_reference_view().expect("only a reference can be reborrowed").pointee().clone();

        let place = self.insert_expression(
            TypedExprKind::Deref(Deref::new(reference)),
            span,
            pointee.clone(),
        );

        let ty = Ty::new_reference(
            Ty::new_lifetime(Lifetime::Erased, self.engine()),
            pointee,
            mutability,
            self.engine(),
        );
        self.insert_expression(TypedExprKind::RefOf(RefOf::new(place, mutability)), span, ty)
    }
}
