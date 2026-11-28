use std::collections::VecDeque;

use qbice::{Decode, Encode, Identifiable, StableHash, storage::intern::Interned};
use rayc_qbice::TrackedEngine;

use crate::{
    constraint::outlives::OutlivesConstraints,
    fold::{TyFoldable, TyFolder},
    ty::Ty,
    where_clause::AssociatedTypeEquality,
};

/// Rewrites the types in a value by given equalities.
pub trait Reduce: TyFoldable + Sync {
    /// Rewrites, in one pass, every nested type that matches a rule, with the
    /// outlives constraints the matches require, or returns `None` if none
    /// does.
    #[allow(async_fn_in_trait)]
    async fn reduce(
        &self,
        engine: &TrackedEngine,
        equalities: &GivenEqualities,
    ) -> Option<(Self, OutlivesConstraints)> {
        let mut folder = RulesFolder::new(&equalities.rules);
        let reduced = self.fold_with(&mut folder, engine).await?;
        Some((reduced, folder.required))
    }

    /// Reduces until no rule matches.
    #[allow(async_fn_in_trait)]
    async fn normalize(
        &self,
        engine: &TrackedEngine,
        equalities: &GivenEqualities,
    ) -> Normalized<Self>
    where
        Self: Clone + PartialEq,
    {
        // Folds directly, since one more nested future overflows callers'
        // `Send` checks.
        let mut folder = RulesFolder::new(&equalities.rules);
        let mut normalized = self.clone();
        while let Some(reduced) = normalized.fold_with(&mut folder, engine).await {
            assert!(reduced != normalized, "reduction must make progress");
            normalized = reduced;
        }
        Normalized { value: normalized, required: folder.required, assumes: folder.assumes }
    }
}

impl<T: TyFoldable + Sync> Reduce for T {}

/// A value normalized by given equalities.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Normalized<T> {
    value: T,
    required: OutlivesConstraints,
    assumes: bool,
}

impl<T> Normalized<T> {
    #[must_use]
    pub fn into_parts(self) -> (T, OutlivesConstraints, bool) {
        (self.value, self.required, self.assumes)
    }

    #[must_use]
    pub fn map<U>(self, f: impl FnOnce(T) -> U) -> Normalized<U> {
        Normalized { value: f(self.value), required: self.required, assumes: self.assumes }
    }
}

/// Given equalities saturated into rewrite rules.
#[derive(Debug, Clone, PartialEq, Eq, Default, StableHash, Encode, Decode, Identifiable)]
pub struct GivenEqualities {
    rules: Vec<Rule>,
}

/// A rewrite rule, and whether it was derived under lifetime relations that
/// its declaration must state.
#[derive(Debug, Clone, PartialEq, Eq, StableHash, Encode, Decode)]
struct Rule {
    equality: AssociatedTypeEquality,
    assumes: bool,
}

impl GivenEqualities {
    /// Saturates `equalities`, leaving out those that can never hold.
    pub async fn saturate(
        equalities: impl IntoIterator<Item = AssociatedTypeEquality>,
        engine: &TrackedEngine,
    ) -> Self {
        let mut saturated = Self::default();
        for equality in equalities {
            saturated.add(equality, engine).await;
        }
        saturated
    }

    /// Adds a given equality, returning the equalities it implies that can
    /// never hold, and the lifetime relations its declaration must state.
    pub async fn add(
        &mut self,
        equality: AssociatedTypeEquality,
        engine: &TrackedEngine,
    ) -> (Vec<AssociatedTypeEquality>, OutlivesConstraints) {
        let mut conflicts = Vec::new();
        let mut required = OutlivesConstraints::new();
        let mut pending = VecDeque::from([Rule { equality, assumes: false }]);

        while let Some(Rule { equality, assumes }) = pending.pop_front() {
            let (left, left_required, left_assumes) =
                equality.left().normalize(engine, self).await.into_parts();
            let (right, right_required, right_assumes) =
                equality.right().normalize(engine, self).await.into_parts();

            let assumes = assumes
                || left_assumes
                || right_assumes
                || !left_required.is_empty()
                || !right_required.is_empty();

            required = required.union(left_required).union(right_required);

            // Equalities never imply lifetime relations; the declaration
            // states them.
            if let Some(relation) = Ty::equal_modulo_lifetimes(&left, &right, engine).await {
                required = required.union(relation);
                continue;
            }

            if let Some(parts) = Ty::equal_parts(&left, &right, engine) {
                pending.extend(parts.into_iter().map(|(left, right)| Rule {
                    equality: AssociatedTypeEquality::new(left, right),
                    assumes,
                }));
                continue;
            }

            // Rows may be equal without equal parts, so only other types
            // conflict.
            let Some(equality) = AssociatedTypeEquality::orient(&left, &right, engine).await else {
                if !left.kind_of(engine).await.is_effect_row() {
                    conflicts.push(AssociatedTypeEquality::new(left, right));
                }
                continue;
            };

            self.insert(Rule { equality, assumes }, &mut pending, engine).await;
        }

        (conflicts, required)
    }

    /// Adds a rule, moving the rules it rewrites back to `pending`.
    async fn insert(&mut self, rule: Rule, pending: &mut VecDeque<Rule>, engine: &TrackedEngine) {
        let mut kept = Vec::with_capacity(self.rules.len() + 1);
        for existing in std::mem::take(&mut self.rules) {
            let mut folder = RulesFolder::new(std::slice::from_ref(&rule));
            if existing.equality.fold_with(&mut folder, engine).await.is_some() {
                pending.push_back(existing);
            } else {
                kept.push(existing);
            }
        }
        kept.push(rule);
        self.rules = kept;
    }
}

impl AssociatedTypeEquality {
    /// Orients normalized sides into a rule from an opaque projection to a
    /// type that doesn't contain it, keeping the written direction if it can.
    async fn orient(
        left: &Interned<Ty>,
        right: &Interned<Ty>,
        engine: &TrackedEngine,
    ) -> Option<Self> {
        for (left, right) in [(left, right), (right, left)] {
            if left.is_opaque_projection() == Some(true)
                && !Ty::occurs_in(left, right, engine).await
            {
                return Some(Self::new(left.clone(), right.clone()));
            }
        }
        None
    }
}

/// The [`TyFolder`] behind [`Reduce`], which rewrites a type by the first
/// rule whose left side it matches.
struct RulesFolder<'a> {
    rules: &'a [Rule],
    required: OutlivesConstraints,
    assumes: bool,
}

impl<'a> RulesFolder<'a> {
    fn new(rules: &'a [Rule]) -> Self {
        Self { rules, required: OutlivesConstraints::new(), assumes: false }
    }
}

impl TyFolder for RulesFolder<'_> {
    async fn fold_ty(&mut self, ty: &Interned<Ty>, engine: &TrackedEngine) -> Option<Interned<Ty>> {
        let folded = Ty::super_fold_with(ty, self, engine).await;
        let current = folded.as_ref().unwrap_or(ty);

        for Rule { equality, assumes } in self.rules {
            if equality.right() == current {
                continue;
            }

            if let Some(outlives) =
                Ty::equal_modulo_lifetimes(equality.left(), current, engine).await
            {
                self.required = std::mem::take(&mut self.required).union(outlives);
                self.assumes |= *assumes;
                return Some(equality.right().clone());
            }
        }

        folded
    }
}

#[cfg(test)]
mod tests {
    use qbice::storage::intern::Interned;
    use rayc_qbice::TrackedEngine;
    use rayc_symbol::SymbolID;
    use rayc_target::TargetID;

    use super::{GivenEqualities, Reduce};
    use crate::ty::{
        Integer, Primitive, Ty, TyKind, args::Args, effect_row::EffectLabel, inference::Inference,
    };

    fn effect_label(id: u128, engine: &TrackedEngine) -> Interned<EffectLabel> {
        let symbol_id = TargetID::TEST.make_global(SymbolID::from_u128(id));
        engine.intern(EffectLabel::new(symbol_id, Args::new([], engine)))
    }

    /// Creates an engine that knows `member_id` as an associated type of
    /// kind `kind`.
    async fn engine_with_associated_type(
        member_id: rayc_symbol::GlobalSymbolID,
        kind: TyKind,
    ) -> TrackedEngine {
        use std::{collections::HashMap, sync::Arc};

        use rayc_qbice::{Engine, InMemoryFactory, PrecomputedExecutor};

        let mut engine = Engine::new_with(
            qbice::serialize::Plugin::default(),
            InMemoryFactory,
            qbice::stable_hash::SeededStableHasherBuilder::new(0),
        )
        .await
        .unwrap();
        engine.register_executor(Arc::new(PrecomputedExecutor::new(HashMap::from([(
            crate::associated_type_kind::Key { symbol_id: member_id },
            kind,
        )]))));
        Arc::new(engine).tracked().await
    }

    // input: {| int32}
    // premise: an effect row with no labels is represented only by its tail
    // output: int32, already at construction
    #[tokio::test]
    async fn effect_row_of_only_a_tail_is_its_tail() {
        let engine = rayc_qbice::create_minimal_engine().await;
        let int_ty = Ty::new_primitive(Primitive::Integer(Integer::Int32), &engine);

        assert_eq!(Ty::new_effect_row([], Some(int_ty.clone()), &engine), int_ty);
    }

    // input: {IO | {State | e}}
    // premise: the tail is a concrete effect row
    // output: {IO, State | e}, already at construction
    #[tokio::test]
    async fn nested_effect_rows_are_flattened() {
        let engine = rayc_qbice::create_minimal_engine().await;
        let io = effect_label(1, &engine);
        let state = effect_label(2, &engine);
        let tail = engine.intern(Ty::Inference(Inference::new(TyKind::EffectRow, 0)));
        let inner = Ty::new_effect_row([state.clone()], Some(tail.clone()), &engine);
        let outer = Ty::new_effect_row([io.clone()], Some(inner), &engine);

        let Ty::EffectRow(row) = &*outer else { panic!("expected an effect row") };
        assert_eq!(row.labels().cloned().collect::<Vec<_>>(), [io, state]);
        assert_eq!(row.tail(), Some(&tail));
    }

    // input: {IO | {}}
    // premise: the tail is an empty effect row
    // output: {IO}, already at construction
    #[tokio::test]
    async fn empty_effect_row_tail_is_removed() {
        let engine = rayc_qbice::create_minimal_engine().await;
        let io = effect_label(1, &engine);
        let empty = Ty::new_effect_row([], None, &engine);
        let row = Ty::new_effect_row([io.clone()], Some(empty), &engine);

        let Ty::EffectRow(row) = &*row else { panic!("expected an effect row") };
        assert_eq!(row.labels().cloned().collect::<Vec<_>>(), [io]);
        assert_eq!(row.tail(), None);
    }

    // input: (c.Item, c.Item)
    // premise: c.Item = int32 is given
    // output: (int32, int32), since one pass rewrites every match
    #[tokio::test]
    async fn reduction_rewrites_every_match_in_one_pass() {
        use crate::{ty::self_instance::SelfInstance, where_clause::AssociatedTypeEquality};

        let trait_id = TargetID::TEST.make_global(SymbolID::from_u128(1));
        let member_id = TargetID::TEST.make_global(SymbolID::from_u128(2));
        let engine = engine_with_associated_type(member_id, TyKind::Star).await;
        let dictionary = engine.intern(Ty::SelfInstance(SelfInstance::new(trait_id)));
        let projection = Ty::new_instance_associated(member_id, dictionary, [], &engine).await;
        let int_ty = Ty::new_primitive(Primitive::Integer(Integer::Int32), &engine);
        let givens = GivenEqualities::saturate(
            [AssociatedTypeEquality::new(projection.clone(), int_ty.clone())],
            &engine,
        )
        .await;
        let tuple =
            Ty::new_tuple(engine.intern_unsized([projection.clone(), projection.clone()]), &engine);
        let expected = Ty::new_tuple(engine.intern_unsized([int_ty.clone(), int_ty]), &engine);

        assert_eq!(
            tuple.reduce(&engine, &givens).await.map(|(reduced, _)| reduced),
            Some(expected)
        );
    }

    // input: {IO}
    // premise: the row has no type that a given rewrites
    // output: no reduction
    #[tokio::test]
    async fn irreducible_effect_row_returns_none() {
        let engine = rayc_qbice::create_minimal_engine().await;
        let row = Ty::new_effect_row([effect_label(1, &engine)], None, &engine);

        assert_eq!(
            row.reduce(&engine, &GivenEqualities::default()).await.map(|(reduced, _)| reduced),
            None
        );
    }

    // input: c.Item and the enclosing tuple (c.Item,)
    // premise: c.Item = int32 is given
    // output: c.Item reduces to int32; the tuple reduces to (int32,)
    #[tokio::test]
    async fn reduction_uses_givens_in_descendants() {
        use crate::{ty::self_instance::SelfInstance, where_clause::AssociatedTypeEquality};

        let trait_id = TargetID::TEST.make_global(SymbolID::from_u128(1));
        let member_id = TargetID::TEST.make_global(SymbolID::from_u128(2));
        let engine = engine_with_associated_type(member_id, TyKind::Star).await;
        let dictionary = engine.intern(Ty::SelfInstance(SelfInstance::new(trait_id)));
        let projection = Ty::new_instance_associated(member_id, dictionary, [], &engine).await;
        let int_ty = Ty::new_primitive(Primitive::Integer(Integer::Int32), &engine);
        let givens = GivenEqualities::saturate(
            [AssociatedTypeEquality::new(projection.clone(), int_ty.clone())],
            &engine,
        )
        .await;

        assert_eq!(
            projection.reduce(&engine, &givens).await.map(|(reduced, _)| reduced),
            Some(int_ty.clone())
        );
        let tuple = Ty::new_tuple(engine.intern_unsized([projection]), &engine);
        assert_eq!(
            tuple.reduce(&engine, &givens).await.map(|(reduced, _)| reduced),
            Some(Ty::new_tuple(engine.intern_unsized([int_ty]), &engine))
        );
    }

    // input: IO + c.Effect
    // premise: c.Effect = State is given
    // output: IO + State, since rebuilding the row flattens its new tail
    #[tokio::test]
    async fn rewriting_a_row_tail_flattens_the_row() {
        use crate::{ty::self_instance::SelfInstance, where_clause::AssociatedTypeEquality};

        let trait_id = TargetID::TEST.make_global(SymbolID::from_u128(1));
        let member_id = TargetID::TEST.make_global(SymbolID::from_u128(2));
        let engine = engine_with_associated_type(member_id, TyKind::EffectRow).await;
        let io = effect_label(3, &engine);
        let state = effect_label(4, &engine);
        let dictionary = engine.intern(Ty::SelfInstance(SelfInstance::new(trait_id)));
        let projection = Ty::new_instance_associated(member_id, dictionary, [], &engine).await;
        let givens = GivenEqualities::saturate(
            [AssociatedTypeEquality::new(
                projection.clone(),
                Ty::new_effect_row([state.clone()], None, &engine),
            )],
            &engine,
        )
        .await;
        let row = Ty::new_effect_row([io.clone()], Some(projection), &engine);

        let (reduced, _) = row.reduce(&engine, &givens).await.expect("the tail is given");
        let Ty::EffectRow(reduced) = &*reduced else { panic!("expected an effect row") };
        assert_eq!(reduced.labels().cloned().collect::<Vec<_>>(), [io, state]);
        assert_eq!(reduced.tail(), None);
    }

    // input: this.Out['?1]
    // premise: this.Out['?0] = &'?0 int32 is given
    // output: &'?0 int32, with '?0: '?1 and '?1: '?0
    #[tokio::test]
    async fn given_equalities_match_modulo_lifetimes() {
        use crate::{
            ty::{Mutability, lifetime::Lifetime, self_instance::SelfInstance},
            where_clause::{AssociatedTypeEquality, OutlivesPredicate},
        };

        let trait_id = TargetID::TEST.make_global(SymbolID::from_u128(1));
        let member_id = TargetID::TEST.make_global(SymbolID::from_u128(2));
        let engine = engine_with_associated_type(member_id, TyKind::Star).await;
        let this = engine.intern(Ty::SelfInstance(SelfInstance::new(trait_id)));
        let region =
            |index| Ty::new_lifetime(Lifetime::Region(rayc_arena::ID::new(index)), &engine);
        let (given, used) = (region(0), region(1));
        let out = async |lifetime: &Interned<Ty>| {
            Ty::new_instance_associated(member_id, this.clone(), [lifetime.clone()], &engine).await
        };
        let int_ty = Ty::new_primitive(Primitive::Integer(Integer::Int32), &engine);
        let reference = Ty::new_reference(given.clone(), int_ty, Mutability::Immutable, &engine);
        let givens = GivenEqualities::saturate(
            [AssociatedTypeEquality::new(out(&given).await, reference.clone())],
            &engine,
        )
        .await;
        let reduced = out(&used).await.reduce(&engine, &givens).await;

        let outlives = [
            OutlivesPredicate::new(given.clone(), used.clone()),
            OutlivesPredicate::new(used, given),
        ];
        assert_eq!(reduced, Some((reference, outlives.into_iter().collect())));
    }
}
