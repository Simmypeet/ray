//! Resolved predicates declared in a symbol's where clause.

use qbice::{Decode, Encode, Identifiable, Query, StableHash, storage::intern::Interned};
use rayc_lexical::tree::RelativeSpan;
use rayc_qbice::TrackedEngine;
use rayc_symbol::{GlobalSymbolID, name::get_qualified_name};

use crate::{
    constraint::outlives::OutlivesConstraints,
    fold::{TyFoldable, TyFolder, fold_pair},
    ty::{Ty, effect_row::AgreementFacts},
};

/// An equality between types, including associated type projections.
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode, Identifiable,
)]
pub struct AssociatedTypeEquality {
    left: Interned<Ty>,
    right: Interned<Ty>,
}

impl AssociatedTypeEquality {
    #[must_use]
    pub const fn new(left: Interned<Ty>, right: Interned<Ty>) -> Self { Self { left, right } }

    #[must_use]
    pub const fn left(&self) -> &Interned<Ty> { &self.left }

    #[must_use]
    pub const fn right(&self) -> &Interned<Ty> { &self.right }
}

impl TyFoldable for AssociatedTypeEquality {
    async fn fold_with(&self, folder: &mut impl TyFolder, engine: &TrackedEngine) -> Option<Self> {
        fold_pair(&self.left, &self.right, folder, engine)
            .await
            .map(|(left, right)| Self::new(left, right))
    }
}

/// A requirement that a type satisfies a marker.
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode, Identifiable,
)]
pub struct MarkerPredicate {
    marker_id: GlobalSymbolID,
    implementor: Interned<Ty>,
}

impl MarkerPredicate {
    #[must_use]
    pub const fn new(marker_id: GlobalSymbolID, implementor: Interned<Ty>) -> Self {
        Self { marker_id, implementor }
    }

    #[must_use]
    pub const fn marker_id(&self) -> GlobalSymbolID { self.marker_id }

    #[must_use]
    pub const fn implementor(&self) -> &Interned<Ty> { &self.implementor }
}

impl TyFoldable for MarkerPredicate {
    async fn fold_with(&self, folder: &mut impl TyFolder, engine: &TrackedEngine) -> Option<Self> {
        self.implementor
            .fold_with(folder, engine)
            .await
            .map(|implementor| Self::new(self.marker_id, implementor))
    }
}

/// A requirement `lesser: greater`, shared by `'a: 'b` and `t: 'a` since a
/// lifetime is its own only outlives component.
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode, Identifiable,
)]
pub struct OutlivesPredicate {
    lesser: Interned<Ty>,
    greater: Interned<Ty>,
}

impl OutlivesPredicate {
    #[must_use]
    pub const fn new(lesser: Interned<Ty>, greater: Interned<Ty>) -> Self {
        Self { lesser, greater }
    }

    /// Returns the operand that must live longer: a lifetime, a type, an
    /// effect row, or a dictionary.
    #[must_use]
    pub const fn lesser(&self) -> &Interned<Ty> { &self.lesser }

    /// Returns the lifetime that the lesser operand must outlive.
    #[must_use]
    pub const fn greater(&self) -> &Interned<Ty> { &self.greater }

    /// Renders the predicate as written in a where clause, such as `t: 'a`.
    pub async fn display(&self, engine: &TrackedEngine) -> String {
        format!("{}: {}", self.lesser.display(engine).await, self.greater.display(engine).await)
    }
}

impl TyFoldable for OutlivesPredicate {
    async fn fold_with(&self, folder: &mut impl TyFolder, engine: &TrackedEngine) -> Option<Self> {
        fold_pair(&self.lesser, &self.greater, folder, engine)
            .await
            .map(|(lesser, greater)| Self::new(lesser, greater))
    }
}

/// A requirement that two effect rows give each instance they share the
/// same label.
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode, Identifiable,
)]
pub struct AgreementPredicate {
    left: Interned<Ty>,
    right: Interned<Ty>,
}

impl AgreementPredicate {
    #[must_use]
    pub const fn new(left: Interned<Ty>, right: Interned<Ty>) -> Self { Self { left, right } }

    #[must_use]
    pub const fn left(&self) -> &Interned<Ty> { &self.left }

    #[must_use]
    pub const fn right(&self) -> &Interned<Ty> { &self.right }

    #[must_use]
    pub fn contains_non_lifetime_inference(&self) -> bool {
        self.left.contains_non_lifetime_inference() || self.right.contains_non_lifetime_inference()
    }

    #[must_use]
    pub fn contains_error(&self) -> bool {
        self.left.contains_error() || self.right.contains_error()
    }

    pub fn interned_recursive_iter(&self) -> impl Iterator<Item = &Interned<Ty>> + '_ {
        Ty::interned_recursive_iter(&self.left).chain(Ty::interned_recursive_iter(&self.right))
    }
}

impl TyFoldable for AgreementPredicate {
    async fn fold_with(&self, folder: &mut impl TyFolder, engine: &TrackedEngine) -> Option<Self> {
        fold_pair(&self.left, &self.right, folder, engine)
            .await
            .map(|(left, right)| Self::new(left, right))
    }
}

/// A requirement that an opaque effect, a row variable or an associated
/// effect, is linear.
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode, Identifiable,
)]
pub struct LinearEffectPredicate {
    effect: Interned<Ty>,
}

impl LinearEffectPredicate {
    #[must_use]
    pub const fn new(effect: Interned<Ty>) -> Self { Self { effect } }

    #[must_use]
    pub const fn effect(&self) -> &Interned<Ty> { &self.effect }

    /// Returns whether the effect is a row variable or an associated effect
    /// of an abstract dictionary.
    #[must_use]
    pub fn is_opaque(&self) -> bool {
        self.effect.as_poly_var().is_some() || self.effect.is_opaque_projection() == Some(true)
    }
}

impl TyFoldable for LinearEffectPredicate {
    async fn fold_with(&self, folder: &mut impl TyFolder, engine: &TrackedEngine) -> Option<Self> {
        self.effect.fold_with(folder, engine).await.map(Self::new)
    }
}

/// The requirement expressed by a where-clause predicate.
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode, Identifiable,
)]
pub enum PredicateKind {
    AssociatedTypeEquality(AssociatedTypeEquality),
    Marker(MarkerPredicate),
    Outlives(OutlivesPredicate),
    Agreement(AgreementPredicate),
    LinearEffect(LinearEffectPredicate),
}

impl PredicateKind {
    #[must_use]
    pub const fn as_outlives(&self) -> Option<&OutlivesPredicate> {
        match self {
            Self::Outlives(predicate) => Some(predicate),
            Self::AssociatedTypeEquality(_)
            | Self::Marker(_)
            | Self::Agreement(_)
            | Self::LinearEffect(_) => None,
        }
    }

    #[must_use]
    pub const fn is_equality(&self) -> bool { matches!(self, Self::AssociatedTypeEquality(_)) }

    #[must_use]
    pub const fn as_equality(&self) -> Option<&AssociatedTypeEquality> {
        match self {
            Self::AssociatedTypeEquality(equality) => Some(equality),
            Self::Outlives(_) | Self::Marker(_) | Self::Agreement(_) | Self::LinearEffect(_) => {
                None
            }
        }
    }

    #[must_use]
    pub const fn as_marker(&self) -> Option<&MarkerPredicate> {
        match self {
            Self::Marker(predicate) => Some(predicate),
            Self::AssociatedTypeEquality(_)
            | Self::Outlives(_)
            | Self::Agreement(_)
            | Self::LinearEffect(_) => None,
        }
    }

    #[must_use]
    pub const fn as_agreement(&self) -> Option<&AgreementPredicate> {
        match self {
            Self::Agreement(predicate) => Some(predicate),
            Self::AssociatedTypeEquality(_)
            | Self::Marker(_)
            | Self::Outlives(_)
            | Self::LinearEffect(_) => None,
        }
    }

    #[must_use]
    pub const fn as_linear_effect(&self) -> Option<&LinearEffectPredicate> {
        match self {
            Self::LinearEffect(predicate) => Some(predicate),
            Self::AssociatedTypeEquality(_)
            | Self::Marker(_)
            | Self::Outlives(_)
            | Self::Agreement(_) => None,
        }
    }

    /// Describes what the predicate requires, as in "`t` must equal `u`".
    pub async fn describe_requirement(&self, engine: &TrackedEngine) -> String {
        match self {
            Self::AssociatedTypeEquality(equality) => {
                let left = equality.left().display(engine).await;
                let right = equality.right().display(engine).await;
                format!("`{left}` must equal `{right}`")
            }
            Self::Marker(predicate) => {
                let implementor = predicate.implementor().display(engine).await;
                let marker = engine.get_qualified_name(predicate.marker_id()).await;
                format!("`{implementor}` must satisfy marker `{marker}`")
            }
            Self::Outlives(predicate) => {
                let subject = predicate.lesser().display(engine).await;
                let bound = predicate.greater().display(engine).await;
                format!("`{subject}` must outlive `{bound}`")
            }
            Self::Agreement(predicate) => {
                let left = predicate.left().display(engine).await;
                let right = predicate.right().display(engine).await;
                format!("`{left}` must agree with `{right}`")
            }
            Self::LinearEffect(predicate) => {
                format!("`{}` must be linear", predicate.effect().display(engine).await)
            }
        }
    }
}

impl PredicateKind {
    pub async fn to_string(&self, engine: &TrackedEngine) -> String {
        match self {
            Self::AssociatedTypeEquality(equality) => {
                let left = equality.left().display(engine).await;
                let right = equality.right().display(engine).await;
                format!("{left} = {right}")
            }
            Self::Marker(predicate) => {
                let implementor = predicate.implementor().display(engine).await;
                let marker = engine.get_qualified_name(predicate.marker_id()).await;
                format!("{implementor}: {marker}")
            }
            Self::Outlives(predicate) => predicate.display(engine).await,
            Self::Agreement(predicate) => {
                let left = predicate.left().display(engine).await;
                let right = predicate.right().display(engine).await;
                format!("{left} ~ {right}")
            }
            Self::LinearEffect(predicate) => {
                format!("@linear({})", predicate.effect().display(engine).await)
            }
        }
    }
}

impl TyFoldable for PredicateKind {
    async fn fold_with(&self, folder: &mut impl TyFolder, engine: &TrackedEngine) -> Option<Self> {
        match self {
            Self::AssociatedTypeEquality(equality) => {
                equality.fold_with(folder, engine).await.map(Self::AssociatedTypeEquality)
            }
            Self::Marker(predicate) => predicate.fold_with(folder, engine).await.map(Self::Marker),
            Self::Outlives(predicate) => {
                predicate.fold_with(folder, engine).await.map(Self::Outlives)
            }
            Self::Agreement(predicate) => {
                predicate.fold_with(folder, engine).await.map(Self::Agreement)
            }
            Self::LinearEffect(predicate) => {
                predicate.fold_with(folder, engine).await.map(Self::LinearEffect)
            }
        }
    }
}

/// Where a predicate of a [`WhereClause`] comes from.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    StableHash,
    Encode,
    Decode,
    Identifiable,
)]
pub enum PredicateOrigin {
    /// Written by the user in the where clause.
    Declared,

    /// Implied by the well-formedness of the declaration; see [`WhereClause`].
    Implied,
}

/// A resolved requirement with the span that introduces it, and whether it
/// was written or implied.
#[derive(Debug, Clone, PartialEq, Eq, StableHash, Encode, Decode, Identifiable)]
pub struct Predicate {
    kind: PredicateKind,
    span: RelativeSpan,
    origin: PredicateOrigin,
}

impl Predicate {
    #[must_use]
    pub const fn new(kind: PredicateKind, span: RelativeSpan, origin: PredicateOrigin) -> Self {
        Self { kind, span, origin }
    }

    #[must_use]
    pub const fn kind(&self) -> &PredicateKind { &self.kind }

    #[must_use]
    pub const fn span(&self) -> RelativeSpan { self.span }

    #[must_use]
    pub const fn origin(&self) -> PredicateOrigin { self.origin }

    /// Returns whether the user wrote this predicate in the where clause.
    #[must_use]
    pub const fn is_declared(&self) -> bool {
        match self.origin {
            PredicateOrigin::Declared => true,
            PredicateOrigin::Implied => false,
        }
    }
}

/// The predicates that hold for a symbol: its declared where clause followed
/// by the bounds implied by its header's well-formedness.
#[derive(Debug, Clone, PartialEq, Eq, StableHash, Encode, Decode, Identifiable)]
pub struct WhereClause {
    predicates: Interned<[Predicate]>,
}

impl WhereClause {
    #[must_use]
    pub const fn new(predicates: Interned<[Predicate]>) -> Self { Self { predicates } }

    /// Returns every predicate that holds for the symbol: the declared ones,
    /// in declaration order, followed by the implied bounds.
    #[must_use]
    pub fn predicates(&self) -> impl ExactSizeIterator<Item = &Predicate> { self.predicates.iter() }

    /// Returns the predicates written in the where clause, in declaration
    /// order.
    pub fn declared(&self) -> impl Iterator<Item = &Predicate> {
        self.predicates.iter().filter(|predicate| predicate.is_declared())
    }
}

/// Retrieves every predicate that holds for a symbol: its declared where
/// clause and its implied bounds; see [`WhereClause`].
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode, Query,
)]
#[value(Interned<WhereClause>)]
#[extend(by_val, name = get_where_clause_with_implied_bounds)]
pub struct Key {
    pub symbol_id: GlobalSymbolID,
}

/// Retrieves only the written predicates of a symbol, the implied bounds are
/// not included; prefer [`get_where_clause_with_implied_bounds`].
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode, Query,
)]
#[value(Interned<WhereClause>)]
#[extend(by_val, name = get_declared_where_clause)]
pub struct DeclaredKey {
    pub symbol_id: GlobalSymbolID,
}

/// What holds at a site: normalized predicates, with each agreement settled
/// into facts of entries.
#[derive(Debug, Clone, Default, PartialEq, Eq, StableHash, Encode, Decode, Identifiable)]
pub struct Givens {
    predicates: Vec<PredicateKind>,
    agreements: AgreementFacts,
}

impl Givens {
    /// Adds a normalized predicate. Returns the lifetime relations an
    /// agreement requires, which the where clause must state.
    pub async fn push(
        &mut self,
        predicate: PredicateKind,
        engine: &TrackedEngine,
    ) -> OutlivesConstraints {
        // settled only now: folding can turn an entry back into a row
        if let Some(agreement) = predicate.as_agreement() {
            let (mut required, facts) = agreement.settle(engine).await;

            for fact in facts {
                required = required.union(self.agreements.insert(fact, engine).await);
            }

            return required;
        }

        self.predicates.push(predicate);
        OutlivesConstraints::new()
    }

    #[must_use]
    pub fn predicates(&self) -> impl ExactSizeIterator<Item = &PredicateKind> + Clone {
        self.predicates.iter()
    }

    pub fn equalities(&self) -> impl Iterator<Item = &AssociatedTypeEquality> + Clone {
        self.predicates.iter().filter_map(PredicateKind::as_equality)
    }

    #[must_use]
    pub const fn agreements(&self) -> &AgreementFacts { &self.agreements }
}

/// Retrieves the [`Givens`] at a particular site. All the predicates and
/// equalities shall be normalized and saturated.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode, Query,
)]
#[value(Interned<Givens>)]
#[extend(by_val, name = get_givens)]
pub struct GivensKey {
    pub symbol_id: GlobalSymbolID,
}

/// Retrieves all the [`get_where_clause_with_implied_bounds`] including those
/// of its parents. Mostly, you want [`get_givens`] instead.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode, Query,
)]
#[value(Interned<[PredicateKind]>)]
#[extend(by_val, name = get_ambient_predicates)]
pub struct AmbientKey {
    pub symbol_id: GlobalSymbolID,
}
