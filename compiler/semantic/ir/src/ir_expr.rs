use derive_more::From;
use qbice::{Decode, Encode, StableHash, storage::intern::Interned};
use rayc_arena::{Arena, ID};
use rayc_lexical::tree::RelativeSpan;
use rayc_type::ty::Ty;

use crate::{
    ir_expr::{
        binary::Binary, closure::Closure, coroutine::Coroutine, hole::Hole, literal::Literal,
        load::Load, ref_of::RefOf, ref_to_pointer::RefToPointer,
        struct_initialization::StructInitialization, tuple::Tuple, variant::Variant,
    },
    ir_function::IRFunctionID,
    visit::{
        TypeSite, TypeVisitor, TypeVisitorMut, TypeVisitorMutAsync, VisitType, VisitTypeMut,
        VisitTypeMutAsync,
    },
};

pub mod binary;
pub mod closure;
pub mod coroutine;
pub mod hole;
pub mod literal;
pub mod load;
pub mod ref_of;
pub mod ref_to_pointer;
pub mod struct_initialization;
pub mod tuple;
pub mod variant;

/// Identifies an expression value stored in a function's expression arena.
pub type IRExprID = ID<IRExpr>;

#[derive(Debug, Clone, PartialEq, Eq, StableHash, Encode, Decode, From)]
pub enum IRExprKind {
    Error,
    Unreachable,
    Hole(Hole),
    Literal(Literal),
    RefOf(RefOf),
    RefToPointer(RefToPointer),
    Load(Load),
    BlockParam,
    Binary(Binary),
    Tuple(Tuple),
    Closure(Closure),
    Coroutine(Coroutine),
    StructInitialization(StructInitialization),
    Variant(Variant),
}

impl IRExprKind {
    #[must_use]
    pub const fn is_block_param(&self) -> bool { matches!(self, Self::BlockParam) }

    /// Returns the `Coroutine` this expression is, if it is one.
    #[must_use]
    pub const fn as_coroutine(&self) -> Option<&Coroutine> {
        match self {
            Self::Coroutine(coroutine) => Some(coroutine),
            Self::Error
            | Self::Unreachable
            | Self::Hole(_)
            | Self::Literal(_)
            | Self::RefOf(_)
            | Self::RefToPointer(_)
            | Self::Load(_)
            | Self::BlockParam
            | Self::Binary(_)
            | Self::Tuple(_)
            | Self::Closure(_)
            | Self::StructInitialization(_)
            | Self::Variant(_) => None,
        }
    }

    pub fn capture_operands(&self) -> impl Iterator<Item = IRExprID> + '_ {
        self.as_closure().into_iter().flat_map(|closure| closure.captures().operands())
    }

    pub fn created_functions(&self) -> impl Iterator<Item = IRFunctionID> + '_ {
        self.as_closure().map(Closure::function_id).into_iter()
    }

    /// Returns the `Closure` this expression is, if it is one.
    #[must_use]
    pub const fn as_closure(&self) -> Option<&Closure> {
        match self {
            Self::Closure(closure) => Some(closure),
            Self::Error
            | Self::Unreachable
            | Self::Hole(_)
            | Self::Literal(_)
            | Self::RefOf(_)
            | Self::RefToPointer(_)
            | Self::Load(_)
            | Self::BlockParam
            | Self::Binary(_)
            | Self::Tuple(_)
            | Self::Coroutine(_)
            | Self::StructInitialization(_)
            | Self::Variant(_) => None,
        }
    }

    pub fn operands(&self) -> impl Iterator<Item = IRExprID> + '_ {
        // One variant per shape of operand list, which avoids boxing the
        // iterator.
        enum Iter<A, B, C, E, F, G, H> {
            None(A),
            Optional(H),
            Single(F),
            Pair(B),
            Slice(C),
            Captures(G),
            Fields(E),
        }

        impl<A, B, C, E, F, G, H> Iterator for Iter<A, B, C, E, F, G, H>
        where
            A: Iterator<Item = IRExprID>,
            B: Iterator<Item = IRExprID>,
            C: Iterator<Item = IRExprID>,
            E: Iterator<Item = IRExprID>,
            F: Iterator<Item = IRExprID>,
            G: Iterator<Item = IRExprID>,
            H: Iterator<Item = IRExprID>,
        {
            type Item = IRExprID;

            fn next(&mut self) -> Option<Self::Item> {
                match self {
                    Self::None(iter) => iter.next(),
                    Self::Optional(iter) => iter.next(),
                    Self::Single(iter) => iter.next(),
                    Self::Pair(iter) => iter.next(),
                    Self::Slice(iter) => iter.next(),
                    Self::Captures(iter) => iter.next(),
                    Self::Fields(iter) => iter.next(),
                }
            }
        }

        match self {
            Self::Error
            | Self::Unreachable
            | Self::Hole(_)
            | Self::Literal(_)
            | Self::RefOf(_)
            | Self::Load(_)
            | Self::BlockParam => Iter::None(std::iter::empty()),
            Self::Binary(binary) => Iter::Pair([binary.left(), binary.right()].into_iter()),
            Self::Tuple(tuple) => Iter::Slice(tuple.elements().iter().copied()),
            Self::RefToPointer(coercion) => Iter::Single(std::iter::once(coercion.reference())),
            Self::Closure(closure) => Iter::Captures(closure.captures().operands()),
            Self::Coroutine(coroutine) => Iter::Slice(coroutine.arguments().iter().copied()),
            Self::StructInitialization(initialization) => {
                Iter::Fields(initialization.initializers().values().copied())
            }
            Self::Variant(variant) => Iter::Optional(variant.payload().into_iter()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, StableHash, Encode, Decode)]
pub struct IRExpr {
    kind: IRExprKind,
    span: RelativeSpan,
    ty: Interned<Ty>,
}

impl IRExpr {
    #[must_use]
    pub fn new(kind: impl Into<IRExprKind>, span: RelativeSpan, ty: Interned<Ty>) -> Self {
        Self { kind: kind.into(), span, ty }
    }

    #[must_use]
    pub fn new_error(span: RelativeSpan, ty: Interned<Ty>) -> Self {
        Self::new(IRExprKind::Error, span, ty)
    }

    #[must_use]
    pub fn new_unreachable(span: RelativeSpan, ty: Interned<Ty>) -> Self {
        Self::new(IRExprKind::Unreachable, span, ty)
    }

    #[must_use]
    pub const fn kind(&self) -> &IRExprKind { &self.kind }

    #[must_use]
    pub const fn span(&self) -> RelativeSpan { self.span }

    #[must_use]
    pub const fn ty(&self) -> &Interned<Ty> { &self.ty }
}

#[derive(Debug, Clone, PartialEq, Eq, StableHash, Encode, Decode, Default)]
pub struct IRExpressionMap {
    expressions: Arena<IRExpr>,
}

impl IRExpressionMap {
    #[must_use]
    pub fn new() -> Self { Self::default() }

    #[must_use]
    pub fn get_expression(&self, id: IRExprID) -> &IRExpr { self.expressions.get(id).unwrap() }

    pub fn insert_expression(&mut self, expression: IRExpr) -> IRExprID {
        self.expressions.insert(expression)
    }

    pub(crate) fn expressions(&self) -> impl ExactSizeIterator<Item = (IRExprID, &IRExpr)> {
        self.expressions.iter()
    }
}

impl VisitType for IRExpr {
    fn visit_types<V: TypeVisitor>(&self, site: TypeSite, visitor: &mut V) {
        visitor.visit_type(&self.ty, site);
        self.kind.visit_types(site, visitor);
    }
}

// No kind holds a type yet; the matches make a new kind decide whether it does.
impl VisitType for IRExprKind {
    fn visit_types<V: TypeVisitor>(&self, _site: TypeSite, _visitor: &mut V) {
        match self {
            Self::Error
            | Self::Unreachable
            | Self::Hole(_)
            | Self::Literal(_)
            | Self::RefOf(_)
            | Self::RefToPointer(_)
            | Self::Load(_)
            | Self::BlockParam
            | Self::Binary(_)
            | Self::Tuple(_)
            | Self::Closure(_)
            | Self::Coroutine(_)
            | Self::StructInitialization(_)
            | Self::Variant(_) => {}
        }
    }
}

impl VisitTypeMut for IRExprKind {
    fn visit_types_mut<V: TypeVisitorMut>(&mut self, _site: TypeSite, _visitor: &mut V) {
        match self {
            Self::Error
            | Self::Unreachable
            | Self::Hole(_)
            | Self::Literal(_)
            | Self::RefOf(_)
            | Self::RefToPointer(_)
            | Self::Load(_)
            | Self::BlockParam
            | Self::Binary(_)
            | Self::Tuple(_)
            | Self::Closure(_)
            | Self::Coroutine(_)
            | Self::StructInitialization(_)
            | Self::Variant(_) => {}
        }
    }
}

impl VisitTypeMutAsync for IRExprKind {
    async fn visit_types_mut_async<V: TypeVisitorMutAsync>(
        &mut self,
        _site: TypeSite,
        _visitor: &mut V,
    ) {
        match self {
            Self::Error
            | Self::Unreachable
            | Self::Hole(_)
            | Self::Literal(_)
            | Self::RefOf(_)
            | Self::RefToPointer(_)
            | Self::Load(_)
            | Self::BlockParam
            | Self::Binary(_)
            | Self::Tuple(_)
            | Self::Closure(_)
            | Self::Coroutine(_)
            | Self::StructInitialization(_)
            | Self::Variant(_) => {}
        }
    }
}

impl VisitType for IRExpressionMap {
    fn visit_types<V: TypeVisitor>(&self, site: TypeSite, visitor: &mut V) {
        for (_, expression) in self.expressions() {
            expression.visit_types(site, visitor);
        }
    }
}

impl VisitTypeMut for IRExpr {
    fn visit_types_mut<V: TypeVisitorMut>(&mut self, site: TypeSite, visitor: &mut V) {
        visitor.visit_type_mut(&mut self.ty, site);
        self.kind.visit_types_mut(site, visitor);
    }
}

impl VisitTypeMutAsync for IRExpr {
    async fn visit_types_mut_async<V: TypeVisitorMutAsync>(
        &mut self,
        site: TypeSite,
        visitor: &mut V,
    ) {
        visitor.visit_type_mut_async(&mut self.ty, site).await;
        self.kind.visit_types_mut_async(site, visitor).await;
    }
}

impl VisitTypeMut for IRExpressionMap {
    fn visit_types_mut<V: TypeVisitorMut>(&mut self, site: TypeSite, visitor: &mut V) {
        for (_, expression) in self.expressions.iter_mut() {
            expression.visit_types_mut(site, visitor);
        }
    }
}

impl VisitTypeMutAsync for IRExpressionMap {
    async fn visit_types_mut_async<V: TypeVisitorMutAsync>(
        &mut self,
        site: TypeSite,
        visitor: &mut V,
    ) {
        for (_, expression) in self.expressions.iter_mut() {
            expression.visit_types_mut_async(site, visitor).await;
        }
    }
}
