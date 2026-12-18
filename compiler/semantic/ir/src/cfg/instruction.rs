use std::collections::BTreeMap;

use derive_more::From;
use qbice::{Decode, Encode, StableHash, storage::intern::Interned};
use rayc_hash::FxHashMap;
use rayc_lexical::tree::RelativeSpan;
use rayc_symbol::GlobalSymbolID;
use rayc_type::ty::Ty;

use super::BlockID;
use crate::{
    address::Address,
    cfg::Point,
    ir_expr::IRExprID,
    scope::ScopeID,
    visit::{
        TypeSite, TypeVisitor, TypeVisitorMut, TypeVisitorMutAsync, VisitType, VisitTypeMut,
        VisitTypeMutAsync,
    },
};

/// Instructions queued for insertion into a control-flow graph, applied all
/// at once by [`Cfg::insert_instructions`].
///
/// Every point refers to the block layout before any insertion, so callers
/// can queue insertions while replaying an analysis of that layout.
#[derive(Debug, Default)]
pub struct InstructionInsertion {
    /// The sequences queued in each block, by the point they precede.
    pub(super) blocks: FxHashMap<BlockID, BTreeMap<Point, Vec<Instruction>>>,
}

impl InstructionInsertion {
    #[must_use]
    pub fn new() -> Self { Self::default() }

    /// Queues `instructions` to run immediately before `point`.
    ///
    /// Sequences queued at the same point run in the order they were queued.
    pub fn insert_before(
        &mut self,
        point: Point,
        instructions: impl IntoIterator<Item = Instruction>,
    ) {
        self.blocks
            .entry(point.block_id())
            .or_default()
            .entry(point)
            .or_default()
            .extend(instructions);
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode)]
pub struct Store {
    pub(super) address: Address,
    pub(super) expression: IRExprID,

    /// The source construct performing the write, such as an assignment or a
    /// `let` initializer.
    pub(super) span: RelativeSpan,
}

impl Store {
    #[must_use]
    pub const fn address(&self) -> &Address { &self.address }

    #[must_use]
    pub const fn expression(&self) -> IRExprID { self.expression }

    #[must_use]
    pub const fn span(&self) -> RelativeSpan { self.span }
}

/// Drops the unused value of an evaluated expression.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode)]
pub struct ExprDiscard {
    pub(super) expression: IRExprID,

    /// The `Drop` dictionary selected for the expression's type.
    pub(super) drop_instance: Interned<Ty>,
}

impl ExprDiscard {
    #[must_use]
    pub const fn new(expression: IRExprID, drop_instance: Interned<Ty>) -> Self {
        Self { expression, drop_instance }
    }

    #[must_use]
    pub const fn expression(&self) -> IRExprID { self.expression }

    #[must_use]
    pub const fn drop_instance(&self) -> &Interned<Ty> { &self.drop_instance }
}

/// Drops the value held in a place with its `Drop` implementation.
///
/// Semantically, it is equivalent to a forced move out of the place followed
/// by a `Drop.drop` call on the moved value, and it consumes the place even
/// when its type is `Copy`. It is kept as a single instruction, rather than
/// being broken down into a `Load` and a `Call`, so analyses that care about
/// why a place is used can see that the place is only dropped. For instance,
/// liveness treats a local which is only dropped afterwards as drop-live
/// rather than use-live.
///
/// It always runs, so its place is never under a variant payload unless it is
/// an arm of an [`EnumDrop`].
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode)]
pub struct AddressDrop {
    address: Address,

    /// The `Drop` dictionary selected for the type of the value held in
    /// [`Self::address`].
    drop_instance: Interned<Ty>,

    /// The source construct responsible for the drop, such as the binding
    /// going out of scope or the assignment overwriting the place.
    span: RelativeSpan,
}

impl AddressDrop {
    #[must_use]
    pub const fn new(address: Address, drop_instance: Interned<Ty>, span: RelativeSpan) -> Self {
        Self { address, drop_instance, span }
    }

    #[must_use]
    pub const fn address(&self) -> &Address { &self.address }

    #[must_use]
    pub const fn drop_instance(&self) -> &Interned<Ty> { &self.drop_instance }

    #[must_use]
    pub const fn span(&self) -> RelativeSpan { self.span }
}

/// Drops what is left in the payloads of a partially moved enum: only the
/// drops of the variant the enum holds run.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode)]
pub struct EnumDrop {
    address: Address,
    /// Only the variants with something left to drop.
    arms: BTreeMap<GlobalSymbolID, Vec<PayloadDrop>>,
    span: RelativeSpan,
}

/// A drop in an arm of an [`EnumDrop`], of a place under the arm's payload.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode, From)]
pub enum PayloadDrop {
    Address(AddressDrop),
    Enum(EnumDrop),
}

impl EnumDrop {
    #[must_use]
    pub fn new(
        address: Address,
        arms: BTreeMap<GlobalSymbolID, Vec<PayloadDrop>>,
        span: RelativeSpan,
    ) -> Self {
        assert!(!arms.is_empty(), "an enum drop drops some payload");
        for (variant_id, drops) in &arms {
            assert!(!drops.is_empty(), "an arm of an enum drop drops something");
            for drop in drops {
                assert!(
                    drop.address().is_under_payload(&address, *variant_id),
                    "a drop of an arm is under the arm's payload",
                );
            }
        }

        Self { address, arms, span }
    }

    /// The enum whose discriminant selects the arm.
    #[must_use]
    pub const fn address(&self) -> &Address { &self.address }

    #[must_use]
    pub fn arms(&self) -> impl ExactSizeIterator<Item = (GlobalSymbolID, &[PayloadDrop])> {
        self.arms.iter().map(|(variant_id, drops)| (*variant_id, drops.as_slice()))
    }

    #[must_use]
    pub const fn span(&self) -> RelativeSpan { self.span }

    /// Iterates over every place drop of every arm, nested ones included.
    #[must_use]
    pub fn address_drops(&self) -> Box<dyn Iterator<Item = &AddressDrop> + Send + '_> {
        Box::new(self.arms.values().flatten().flat_map(PayloadDrop::address_drops))
    }
}

impl PayloadDrop {
    #[must_use]
    pub const fn address(&self) -> &Address {
        match self {
            Self::Address(drop) => drop.address(),
            Self::Enum(drop) => drop.address(),
        }
    }

    fn address_drops(&self) -> Box<dyn Iterator<Item = &AddressDrop> + Send + '_> {
        match self {
            Self::Address(drop) => Box::new(std::iter::once(drop)),
            Self::Enum(drop) => drop.address_drops(),
        }
    }
}

impl From<PayloadDrop> for Instruction {
    fn from(drop: PayloadDrop) -> Self {
        match drop {
            PayloadDrop::Address(drop) => Self::AddressDrop(drop),
            PayloadDrop::Enum(drop) => Self::EnumDrop(drop),
        }
    }
}

/// An operation evaluated at a precise position in a basic block.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode)]
pub enum Instruction {
    /// Begins the lifetime of a lexical or temporary scope.
    ScopePush(ScopeID),
    /// Ends the lifetime of a lexical or temporary scope.
    ///
    /// This is the "storage dead" point of every variable declared in the
    /// scope: drop elaboration drops the values still held there just before
    /// it, and the storage itself is gone after it. A borrow of such a
    /// variable which is still live here is therefore a "borrowed value does
    /// not live long enough" error, or, for the temporaries of a temporary
    /// scope, "temporary value dropped while borrowed". A borrow of the data
    /// behind a pointer held in the variable does not end here.
    ScopePop(ScopeID),
    /// Defines and evaluates the identified expression exactly once.
    Expression(IRExprID),
    /// Drops the unused result of an evaluated expression.
    ExprDiscard(ExprDiscard),
    /// Drops the value held in a place. See [`AddressDrop`].
    AddressDrop(AddressDrop),
    /// Drops what is left of a partially moved enum. See [`EnumDrop`].
    EnumDrop(EnumDrop),
    /// Writes an already-defined expression value to an address.
    Store(Store),
}

impl VisitType for EnumDrop {
    fn visit_types<V: TypeVisitor>(&self, site: TypeSite, visitor: &mut V) {
        for drop in self.address_drops() {
            visitor.visit_type(drop.drop_instance(), site);
        }
    }
}

impl VisitTypeMut for EnumDrop {
    fn visit_types_mut<V: TypeVisitorMut>(&mut self, site: TypeSite, visitor: &mut V) {
        for drop in self.arms.values_mut().flatten() {
            match drop {
                PayloadDrop::Address(drop) => {
                    visitor.visit_type_mut(&mut drop.drop_instance, site);
                }
                PayloadDrop::Enum(drop) => drop.visit_types_mut(site, visitor),
            }
        }
    }
}

impl VisitTypeMutAsync for EnumDrop {
    async fn visit_types_mut_async<V: TypeVisitorMutAsync>(
        &mut self,
        site: TypeSite,
        visitor: &mut V,
    ) {
        for drop in self.arms.values_mut().flatten() {
            match drop {
                PayloadDrop::Address(drop) => {
                    visitor.visit_type_mut_async(&mut drop.drop_instance, site).await;
                }
                PayloadDrop::Enum(drop) => {
                    Box::pin(drop.visit_types_mut_async(site, visitor)).await;
                }
            }
        }
    }
}

impl VisitType for Instruction {
    fn visit_types<V: TypeVisitor>(&self, site: TypeSite, visitor: &mut V) {
        match self {
            Self::ExprDiscard(discard) => visitor.visit_type(discard.drop_instance(), site),
            Self::AddressDrop(drop) => visitor.visit_type(drop.drop_instance(), site),
            Self::EnumDrop(drop) => drop.visit_types(site, visitor),

            Self::ScopePush(_) | Self::ScopePop(_) | Self::Expression(_) | Self::Store(_) => {}
        }
    }
}

impl VisitTypeMut for Instruction {
    fn visit_types_mut<V: TypeVisitorMut>(&mut self, site: TypeSite, visitor: &mut V) {
        match self {
            Self::ExprDiscard(discard) => visitor.visit_type_mut(&mut discard.drop_instance, site),
            Self::AddressDrop(drop) => visitor.visit_type_mut(&mut drop.drop_instance, site),
            Self::EnumDrop(drop) => drop.visit_types_mut(site, visitor),

            Self::ScopePush(_) | Self::ScopePop(_) | Self::Expression(_) | Self::Store(_) => {}
        }
    }
}

impl VisitTypeMutAsync for Instruction {
    async fn visit_types_mut_async<V: TypeVisitorMutAsync>(
        &mut self,
        site: TypeSite,
        visitor: &mut V,
    ) {
        match self {
            Self::ExprDiscard(discard) => {
                visitor.visit_type_mut_async(&mut discard.drop_instance, site).await;
            }
            Self::AddressDrop(drop) => {
                visitor.visit_type_mut_async(&mut drop.drop_instance, site).await;
            }
            Self::EnumDrop(drop) => drop.visit_types_mut_async(site, visitor).await,

            Self::ScopePush(_) | Self::ScopePop(_) | Self::Expression(_) | Self::Store(_) => {}
        }
    }
}
