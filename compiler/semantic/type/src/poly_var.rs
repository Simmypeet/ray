use std::ops::Index;

use linkme::distributed_slice;
use qbice::{
    Decode, Encode, Identifiable, Query, StableHash, executor, program::Registration,
    storage::intern::Interned,
};
use rayc_arena::{ID, VecArena};
use rayc_extend::extend;
use rayc_hash::FxHashMap;
use rayc_lexical::tree::RelativeSpan;
use rayc_qbice::{Config, RAY_PROGRAM, TrackedEngine};
use rayc_symbol::{
    GlobalSymbolID, MemberID, parent::get_parent_global, symbol_kind::get_symbol_kind,
};

use crate::{
    refined::{RefinedSubst, RefinedTy},
    subst::Subst,
    trait_ref::TraitRef,
    ty::{Ty, TyKind},
    variance::Variance,
};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
pub enum PolyVarKind {
    Type(TyKind),
    Instance(TraitRef),
}

impl PolyVarOrigin {
    /// Whether the user wrote the variable and so supplies it positionally.
    #[must_use]
    pub const fn is_source(self) -> bool {
        match self {
            Self::Source | Self::Anonymous => true,
            Self::CallableType(_)
            | Self::CallableDictionary(_)
            | Self::CallableDropDictionary(_)
            | Self::ElidedLifetime(_) => false,
        }
    }
}

impl PolyVarKind {
    #[must_use]
    pub const fn ty_kind(&self) -> TyKind {
        match self {
            Self::Type(kind) => *kind,
            Self::Instance(_) => TyKind::Instance,
        }
    }
}

/// Records where a binder came from, so generated binders can be paired
/// without relying on display names and kept out of source-name lookup.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
pub enum PolyVarOrigin {
    /// A source-addressable type/effect variable or explicitly declared
    /// dictionary.
    Source,
    /// A nameless source dictionary, as `given (core.Drop[t])`.
    Anonymous,
    /// The fresh callable type for the value parameter at the given index.
    CallableType(usize),
    /// The hidden `core.Def` dictionary for that parameter's fresh callable
    /// type.
    CallableDictionary(usize),
    /// The hidden `core.Drop` dictionary for that parameter's fresh callable
    /// type, used when the callable is dropped instead of called.
    CallableDropDictionary(usize),
    /// The fresh lifetime parameter for an elided lifetime, keyed by its span.
    ElidedLifetime(RelativeSpan),
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
pub struct PolyVar {
    name: Interned<str>,
    origin: PolyVarOrigin,
    kind: PolyVarKind,
    span: RelativeSpan,

    /// The variance written on the parameter, as in `+t`, if any.
    declared_variance: Option<Variance>,
}

impl PolyVar {
    #[must_use]
    pub const fn new_type(name: Interned<str>, span: RelativeSpan) -> Self {
        Self {
            name,
            origin: PolyVarOrigin::Source,
            kind: PolyVarKind::Type(TyKind::Star),
            span,
            declared_variance: None,
        }
    }

    #[must_use]
    pub const fn new_effect2(name: Interned<str>, span: RelativeSpan) -> Self {
        Self {
            name,
            origin: PolyVarOrigin::Source,
            kind: PolyVarKind::Type(TyKind::EffectRow2),
            span,
            declared_variance: None,
        }
    }

    #[must_use]
    pub const fn new_effect(name: Interned<str>, span: RelativeSpan) -> Self {
        Self {
            name,
            origin: PolyVarOrigin::Source,
            kind: PolyVarKind::Type(TyKind::EffectRow),
            span,
            declared_variance: None,
        }
    }

    /// Creates a lifetime parameter. Its name includes the leading quote, as
    /// in `'a`, so lifetimes and types live in separate namespaces.
    #[must_use]
    pub const fn new_lifetime(name: Interned<str>, span: RelativeSpan) -> Self {
        Self {
            name,
            origin: PolyVarOrigin::Source,
            kind: PolyVarKind::Type(TyKind::Lifetime),
            span,
            declared_variance: None,
        }
    }

    #[must_use]
    pub const fn new_instance(
        name: Interned<str>,
        trait_ref: TraitRef,
        span: RelativeSpan,
    ) -> Self {
        Self {
            name,
            origin: PolyVarOrigin::Source,
            kind: PolyVarKind::Instance(trait_ref),
            span,
            declared_variance: None,
        }
    }

    /// Declares the variance of this parameter, as in `+t`. The declared
    /// variance replaces the inferred one, which must not exceed it.
    #[must_use]
    pub const fn with_declared_variance(mut self, variance: Variance) -> Self {
        self.declared_variance = Some(variance);
        self
    }

    /// Replaces the default [`PolyVarOrigin::Source`] origin.
    #[must_use]
    pub const fn with_origin(mut self, origin: PolyVarOrigin) -> Self {
        self.origin = origin;
        self
    }

    /// Returns the variance written on the parameter, if any.
    #[must_use]
    pub const fn declared_variance(&self) -> Option<Variance> { self.declared_variance }

    #[must_use]
    pub const fn is_source(&self) -> bool { self.origin.is_source() }

    #[must_use]
    pub const fn origin(&self) -> PolyVarOrigin { self.origin }

    #[must_use]
    pub const fn is_given(&self) -> bool { matches!(self.kind, PolyVarKind::Instance(_)) }

    #[must_use]
    pub const fn name(&self) -> &Interned<str> { &self.name }

    #[must_use]
    pub const fn kind(&self) -> TyKind { self.kind.ty_kind() }

    #[must_use]
    pub const fn trait_ref(&self) -> Option<&TraitRef> {
        match &self.kind {
            PolyVarKind::Type(_) => None,
            PolyVarKind::Instance(trait_ref) => Some(trait_ref),
        }
    }

    #[must_use]
    pub const fn span(&self) -> RelativeSpan { self.span }
}

pub type PolyVarID = ID<PolyVar>;
pub type GlobalPolyVarID = MemberID<PolyVarID>;

/// The result of [`PolyVarMap::insert`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InsertedPolyVar {
    id: PolyVarID,
    collided_with: Option<PolyVarID>,
}

impl InsertedPolyVar {
    #[must_use]
    pub const fn id(&self) -> PolyVarID { self.id }

    /// The earlier variable declaring the same source name, if any.
    #[must_use]
    pub const fn collided_with(&self) -> Option<PolyVarID> { self.collided_with }
}

/// The polymorphic variables owned by a symbol, in the order arguments and
/// substitutions rely on.
#[derive(Debug, Clone, PartialEq, Eq, StableHash, Encode, Decode, Default, Identifiable)]
pub struct PolyVarMap {
    poly_vars: VecArena<PolyVar>,
    poly_var_ids_by_name: FxHashMap<Interned<str>, PolyVarID>,

    /// Position of the first given; every given follows the type parameters.
    given_start: usize,
}

impl PolyVarMap {
    #[must_use]
    pub fn new() -> Self { Self::default() }

    #[must_use]
    pub const fn len(&self) -> usize { self.poly_vars.len() }

    #[must_use]
    pub const fn is_empty(&self) -> bool { self.poly_vars.is_empty() }

    #[must_use]
    pub fn iter(&self) -> impl ExactSizeIterator<Item = (PolyVarID, &PolyVar)> {
        self.poly_vars.iter()
    }

    #[must_use]
    pub fn find_by_name(&self, name: &str) -> Option<PolyVarID> {
        self.poly_var_ids_by_name.get(name).copied()
    }

    #[must_use]
    pub fn name_of(&self, id: PolyVarID) -> &str {
        self.poly_vars.get(id).expect("polymorphic variable ID should be valid").name()
    }

    #[must_use]
    pub fn kind_of(&self, id: PolyVarID) -> TyKind {
        self.poly_vars.get(id).expect("polymorphic variable ID should be valid").kind()
    }

    #[must_use]
    pub fn trait_ref_of(&self, id: PolyVarID) -> Option<&TraitRef> {
        self.poly_vars.get(id).and_then(PolyVar::trait_ref)
    }

    #[must_use]
    pub const fn given_len(&self) -> usize { self.len() - self.given_start }

    #[must_use]
    pub const fn type_prameters_len(&self) -> usize { self.given_start }

    /// Returns the arguments `subst` gives every variable of this map in
    /// declaration order, or `None` if `subst` leaves any out.
    #[must_use]
    pub fn args_from_subst(
        &self,
        symbol_id: GlobalSymbolID,
        subst: &Subst,
    ) -> Option<Vec<Interned<Ty>>> {
        self.iter()
            .map(|(poly_var_id, _)| {
                subst.get(&GlobalPolyVarID::new(symbol_id, poly_var_id)).cloned()
            })
            .collect()
    }

    /// Returns the type, effect and lifetime variables, which type arguments
    /// instantiate, in order.
    #[must_use]
    pub fn type_parameters(&self) -> impl ExactSizeIterator<Item = (PolyVarID, &PolyVar)> {
        self.iter().take(self.given_start)
    }

    /// Returns the givens, which given arguments instantiate, in order.
    #[must_use]
    pub fn givens(&self) -> impl ExactSizeIterator<Item = (PolyVarID, &PolyVar)> {
        self.iter().skip(self.given_start)
    }

    /// Returns the kind of the type parameter at `index`; see
    /// [`Self::type_parameters`].
    #[must_use]
    pub fn type_parameter_kind(&self, index: usize) -> Option<TyKind> {
        self.type_parameters().nth(index).map(|(_, poly_var)| poly_var.kind())
    }

    #[must_use]
    pub fn find_generated(&self, origin: &PolyVarOrigin) -> Option<PolyVarID> {
        self.iter().find_map(|(id, variable)| (&variable.origin == origin).then_some(id))
    }

    #[must_use]
    pub fn find_elided(&self, elided_span: RelativeSpan) -> Option<PolyVarID> {
        self.find_generated(&PolyVarOrigin::ElidedLifetime(elided_span))
    }

    /// Appends `poly_var`. A colliding source name keeps resolving to the
    /// variable declared first.
    ///
    /// # Panics
    ///
    /// Panics if a type parameter follows a given, or a generated origin
    /// repeats.
    pub fn insert(&mut self, poly_var: PolyVar) -> InsertedPolyVar {
        if !poly_var.is_given() {
            assert_eq!(self.given_start, self.len(), "type parameters must precede givens");
        }

        let mut collided_with = None;
        let mut indexed_name = None;
        match poly_var.origin {
            PolyVarOrigin::Source => {
                collided_with = self.find_by_name(&poly_var.name);
                if collided_with.is_none() {
                    indexed_name = Some(poly_var.name.clone());
                }
            }
            PolyVarOrigin::Anonymous => {}
            PolyVarOrigin::CallableType(_)
            | PolyVarOrigin::CallableDictionary(_)
            | PolyVarOrigin::CallableDropDictionary(_)
            | PolyVarOrigin::ElidedLifetime(_) => {
                assert!(
                    self.find_generated(&poly_var.origin).is_none(),
                    "a generated origin is inserted once"
                );
            }
        }

        if !poly_var.is_given() {
            self.given_start += 1;
        }
        let id = self.poly_vars.insert(poly_var);
        if let Some(name) = indexed_name {
            self.poly_var_ids_by_name.insert(name, id);
        }

        InsertedPolyVar { id, collided_with }
    }

    #[must_use]
    pub fn create_subst_from_args(
        &self,
        parent_id: GlobalSymbolID,
        args: impl IntoIterator<Item = Interned<Ty>>,
    ) -> Subst {
        self.iter()
            .zip(args)
            .map(|((poly_var_id, _), argument)| {
                (GlobalPolyVarID::new(parent_id, poly_var_id), argument)
            })
            .collect()
    }

    #[must_use]
    pub fn create_refined_subst_from_args<P>(
        &self,
        parent_id: GlobalSymbolID,
        args: impl IntoIterator<Item = RefinedTy<P>>,
    ) -> RefinedSubst<P> {
        self.iter()
            .zip(args)
            .map(|((poly_var_id, _), argument)| {
                (GlobalPolyVarID::new(parent_id, poly_var_id), argument)
            })
            .collect()
    }
}

/// Retrieves the polymorphic variables associated with a symbol.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode, Query,
)]
#[value(Interned<PolyVarMap>)]
#[extend(by_val, name = get_poly_var_map)]
pub struct Key {
    pub symbol_id: GlobalSymbolID,
}

#[derive(Debug, Clone, PartialEq, Eq, StableHash, Encode, Decode, Identifiable, Default)]
pub struct PolyVarStack {
    poly_var_maps: Vec<(GlobalSymbolID, Interned<PolyVarMap>)>,
}

impl PolyVarStack {
    #[must_use]
    pub const fn new() -> Self { Self { poly_var_maps: Vec::new() } }

    #[must_use]
    pub fn all_poly_var_len(&self) -> usize {
        self.poly_var_maps.iter().map(|(_, map)| map.len()).sum()
    }

    #[must_use]
    pub fn find_by_name(&self, name: &str) -> Option<GlobalPolyVarID> {
        for (symbol_id, poly_var_map) in &self.poly_var_maps {
            if let Some(poly_var_id) = poly_var_map.find_by_name(name) {
                return Some(GlobalPolyVarID::new(*symbol_id, poly_var_id));
            }
        }

        None
    }

    #[must_use]
    pub fn kind_of(&self, id: GlobalPolyVarID) -> Option<TyKind> {
        self.poly_var_maps.iter().find_map(|(symbol_id, poly_var_map)| {
            (*symbol_id == id.parent_id()).then(|| poly_var_map.kind_of(id.id()))
        })
    }

    #[must_use]
    pub fn span_of(&self, id: GlobalPolyVarID) -> Option<RelativeSpan> {
        self.poly_var_maps.iter().find_map(|(symbol_id, poly_var_map)| {
            (*symbol_id == id.parent_id()).then(|| poly_var_map[id.id()].span())
        })
    }

    #[must_use]
    pub fn trait_ref_of(&self, id: GlobalPolyVarID) -> Option<&TraitRef> {
        self.poly_var_maps.iter().find_map(|(symbol_id, poly_var_map)| {
            (*symbol_id == id.parent_id()).then(|| poly_var_map.trait_ref_of(id.id())).flatten()
        })
    }

    pub fn push(&mut self, symbol_id: GlobalSymbolID, poly_var_map: Interned<PolyVarMap>) {
        self.poly_var_maps.push((symbol_id, poly_var_map));
    }

    #[must_use]
    pub fn argument_parameters(
        &self,
        symbol_id: GlobalSymbolID,
    ) -> Option<Vec<(Interned<str>, TyKind)>> {
        self.poly_var_maps.iter().find_map(|(candidate, poly_var_map)| {
            (*candidate == symbol_id).then(|| {
                poly_var_map
                    .iter()
                    .map(|(_, poly_var)| (poly_var.name.clone(), poly_var.kind()))
                    .collect()
            })
        })
    }

    /// Returns every instances of the stack, with the trait reference its
    /// declaration requires the given argument to implement.
    pub fn instances(&self) -> impl Iterator<Item = (GlobalPolyVarID, &TraitRef)> {
        self.poly_var_maps.iter().flat_map(|(symbol_id, poly_var_map)| {
            poly_var_map.givens().filter_map(move |(poly_var_id, poly_var)| {
                Some((GlobalPolyVarID::new(*symbol_id, poly_var_id), poly_var.trait_ref()?))
            })
        })
    }

    /// Iterates over every variable of the stack and its declaration, those
    /// of the innermost symbol first, as [`Self::find_by_name`] searches them.
    pub fn iter(&self) -> impl Iterator<Item = (GlobalPolyVarID, &PolyVar)> {
        self.poly_var_maps.iter().flat_map(|(symbol_id, poly_var_map)| {
            poly_var_map.iter().map(move |(poly_var_id, poly_var)| {
                (GlobalPolyVarID::new(*symbol_id, poly_var_id), poly_var)
            })
        })
    }

    /// Returns every variable of the stack in argument order: those of the
    /// innermost symbol first, each map in declaration order.
    fn all_poly_vars(&self) -> impl Iterator<Item = GlobalPolyVarID> {
        self.poly_var_maps.iter().flat_map(|(symbol_id, poly_var_map)| {
            poly_var_map
                .iter()
                .map(move |(poly_var_id, _)| GlobalPolyVarID::new(*symbol_id, poly_var_id))
        })
    }

    /// Whether every variable of the stack is a lifetime, which is also the
    /// case when the stack has no variable at all.
    #[must_use]
    pub fn has_only_lifetimes(&self) -> bool {
        self.poly_var_maps.iter().all(|(_, poly_var_map)| {
            poly_var_map.iter().all(|(_, poly_var)| poly_var.kind() == TyKind::Lifetime)
        })
    }

    /// Returns the arguments `subst` gives every variable of the stack, or
    /// `None` if `subst` leaves any out.
    #[must_use]
    pub fn create_args_from_subst(&self, subst: &Subst) -> Option<Vec<Interned<Ty>>> {
        self.all_poly_vars().map(|poly_var_id| subst.get(&poly_var_id).cloned()).collect()
    }

    /// The inverse of [`Self::create_args_from_subst`].
    #[must_use]
    pub fn create_subst_from_args(&self, args: impl IntoIterator<Item = Interned<Ty>>) -> Subst {
        self.all_poly_vars().zip(args).collect()
    }

    /// Returns the mappings of `subst` for the variables of the stack alone,
    /// or `None` if `subst` leaves any of them out.
    #[must_use]
    pub fn restrict_subst(&self, subst: &Subst) -> Option<Subst> {
        self.all_poly_vars()
            .map(|poly_var_id| Some((poly_var_id, subst.get(&poly_var_id)?.clone())))
            .collect()
    }

    /// Returns the arguments that instantiate the stack with itself.
    pub fn identity_args(&self, engine: &TrackedEngine) -> impl Iterator<Item = Interned<Ty>> {
        self.all_poly_vars().map(|poly_var_id| Ty::new_poly_var(poly_var_id, engine))
    }
}

/// Retrieves polymorphic-variable maps owned by a symbol and its enclosing
/// symbol hierarchy, ordered from the requested symbol outwards.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode, Query,
)]
#[value(Interned<PolyVarStack>)]
#[extend(by_val, name = get_enclosing_poly_var_maps)]
pub struct EnclosingMapsKey {
    pub symbol_id: GlobalSymbolID,
}

#[executor(config = Config)]
async fn enclosing_poly_var_maps_executor(
    &EnclosingMapsKey { symbol_id }: &EnclosingMapsKey,
    engine: &TrackedEngine,
) -> Interned<PolyVarStack> {
    let mut maps = Vec::new();
    let mut current_id = Some(symbol_id);

    while let Some(id) = current_id {
        if engine.get_symbol_kind(id).await.has_poly_var_map() {
            maps.push((id, engine.get_poly_var_map(id).await));
        }
        current_id = engine.get_parent_global(id).await;
    }

    engine.intern(PolyVarStack { poly_var_maps: maps })
}

#[distributed_slice(RAY_PROGRAM)]
static ENCLOSING_POLY_VAR_MAPS_EXECUTOR: Registration<Config> =
    Registration::new::<EnclosingMapsKey, EnclosingPolyVarMapsExecutor>();

#[extend]
pub async fn build_subst_from_args<'a>(
    self: &TrackedEngine,
    symbol_id: GlobalSymbolID,
    args: impl IntoIterator<Item = &'a Interned<Ty>>,
) -> Subst {
    self.get_poly_var_map(symbol_id)
        .await
        .create_subst_from_args(symbol_id, args.into_iter().cloned())
}

/// Like [`build_subst_from_args`], keeping the properties of the arguments.
#[extend]
pub async fn build_refined_subst_from_args<P>(
    self: &TrackedEngine,
    symbol_id: GlobalSymbolID,
    args: impl IntoIterator<Item = RefinedTy<P>>,
) -> RefinedSubst<P> {
    self.get_poly_var_map(symbol_id).await.create_refined_subst_from_args(symbol_id, args)
}

impl Index<PolyVarID> for PolyVarMap {
    type Output = PolyVar;

    fn index(&self, index: PolyVarID) -> &Self::Output {
        self.poly_vars.get(index).expect("polymorphic variable ID should be valid")
    }
}
