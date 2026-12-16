use derive_more::From;
use qbice::{Decode, Encode, Identifiable, StableHash, storage::intern::Interned};
use rayc_arena::{Arena, ID};
use rayc_lexical::tree::RelativeSpan;
use rayc_qbice::TrackedEngine;
use rayc_type::{
    subst::{MutSubstitutable, Subst, Substitutable},
    ty::{Ty, application::View as ApplicationView},
};

use crate::{
    name_binding::NameBindingID,
    typed_expr::{
        binary::Binary, call::Call, closure::Closure, coro::Coro, deref::Deref, errored::Errored,
        field_access::FieldAccess, handle::Handle, hole::Hole, identifier::Identifier,
        if_else::IfElse, literal::Literal, r#match::Match, r#move::Move, never_to_any::NeverToAny,
        panic::Panic, paren::Paren, ref_of::RefOf, ref_to_pointer::RefToPointer, run_with::RunWith,
        statement_block::StatementBlock, struct_initialization::StructInitialization, tuple::Tuple,
        tuple_index::TupleIndex, variant::Variant, while_loop::While,
    },
};

pub mod arm;
pub mod binary;
pub mod call;
pub mod closure;
pub mod coro;
pub mod deref;
pub mod errored;
pub mod field_access;
pub mod handle;
pub mod hole;
pub mod identifier;
pub mod if_else;
pub mod literal;
pub mod r#match;
pub mod r#move;
pub mod never_to_any;
pub mod panic;
pub mod paren;
pub mod ref_of;
pub mod ref_to_pointer;
pub mod r#return;
pub mod run_with;
pub mod statement_block;
pub mod struct_initialization;
pub mod tuple;
pub mod tuple_index;
pub mod variant;
pub mod while_loop;

/// Retrieves the child expressions of the current expression node.
pub trait SubExprs {
    fn sub_exprs(&self) -> impl Iterator<Item = TypedExprID>;
}

#[derive(Debug, Clone, PartialEq, Eq, StableHash, Encode, Decode, From)]
pub enum TypedExprKind {
    Identifier(Identifier),
    Literal(Literal),
    TupleIndex(TupleIndex),
    FieldAccess(FieldAccess),
    Tuple(Tuple),
    Call(Call),
    Closure(Closure),
    Coro(Coro),
    Binary(Binary),
    IfElse(IfElse),
    While(While),
    RefOf(RefOf),
    RefToPointer(RefToPointer),
    Deref(Deref),
    Move(Move),
    Paren(Paren),
    RunWith(RunWith),
    Handle(Handle),
    StructInitialization(StructInitialization),
    Variant(Variant),
    StatementBlock(StatementBlock),
    Panic(Panic),
    NeverToAny(NeverToAny),
    Hole(Hole),
    Match(Match),
    Errored(Errored),
}

// There must be a better way to do this while doesn't require boxing the
// iterator 😭
/// The iterator of the child expressions of a [`TypedExprKind`], one variant
/// per kind of expression.
enum Iter<A, B, C, D, E, F, G, H, I, J, K, L, M, N, O, P, Q, R, S, T, U, V, W, X, Y, Z> {
    A(A),
    B(B),
    C(C),
    D(D),
    E(E),
    F(F),
    G(G),
    H(H),
    I(I),
    J(J),
    K(K),
    L(L),
    M(M),
    N(N),
    O(O),
    P(P),
    Q(Q),
    R(R),
    S(S),
    T(T),
    U(U),
    V(V),
    W(W),
    X(X),
    Y(Y),
    Z(Z), // yayyyy, we have used all the alphabet letters
}

impl<A, B, C, D, E, F, G, H, I, J, K, L, M, N, O, P, Q, R, S, T, U, V, W, X, Y, Z> Iterator
    for Iter<A, B, C, D, E, F, G, H, I, J, K, L, M, N, O, P, Q, R, S, T, U, V, W, X, Y, Z>
where
    A: Iterator<Item = TypedExprID>,
    B: Iterator<Item = TypedExprID>,
    C: Iterator<Item = TypedExprID>,
    D: Iterator<Item = TypedExprID>,
    E: Iterator<Item = TypedExprID>,
    F: Iterator<Item = TypedExprID>,
    G: Iterator<Item = TypedExprID>,
    H: Iterator<Item = TypedExprID>,
    I: Iterator<Item = TypedExprID>,
    J: Iterator<Item = TypedExprID>,
    K: Iterator<Item = TypedExprID>,
    L: Iterator<Item = TypedExprID>,
    M: Iterator<Item = TypedExprID>,
    N: Iterator<Item = TypedExprID>,
    O: Iterator<Item = TypedExprID>,
    P: Iterator<Item = TypedExprID>,
    Q: Iterator<Item = TypedExprID>,
    R: Iterator<Item = TypedExprID>,
    S: Iterator<Item = TypedExprID>,
    T: Iterator<Item = TypedExprID>,
    U: Iterator<Item = TypedExprID>,
    V: Iterator<Item = TypedExprID>,
    W: Iterator<Item = TypedExprID>,
    X: Iterator<Item = TypedExprID>,
    Y: Iterator<Item = TypedExprID>,
    Z: Iterator<Item = TypedExprID>,
{
    type Item = TypedExprID;

    fn next(&mut self) -> Option<Self::Item> {
        match self {
            Self::A(iter) => iter.next(),
            Self::B(iter) => iter.next(),
            Self::C(iter) => iter.next(),
            Self::D(iter) => iter.next(),
            Self::E(iter) => iter.next(),
            Self::F(iter) => iter.next(),
            Self::G(iter) => iter.next(),
            Self::H(iter) => iter.next(),
            Self::I(iter) => iter.next(),
            Self::J(iter) => iter.next(),
            Self::K(iter) => iter.next(),
            Self::L(iter) => iter.next(),
            Self::M(iter) => iter.next(),
            Self::N(iter) => iter.next(),
            Self::O(iter) => iter.next(),
            Self::P(iter) => iter.next(),
            Self::Q(iter) => iter.next(),
            Self::R(iter) => iter.next(),
            Self::S(iter) => iter.next(),
            Self::T(iter) => iter.next(),
            Self::U(iter) => iter.next(),
            Self::V(iter) => iter.next(),
            Self::W(iter) => iter.next(),
            Self::X(iter) => iter.next(),
            Self::Y(iter) => iter.next(),
            Self::Z(iter) => iter.next(),
        }
    }
}

impl SubExprs for TypedExprKind {
    fn sub_exprs(&self) -> impl Iterator<Item = TypedExprID> {
        match self {
            Self::Literal(x) => Iter::A(x.sub_exprs()),
            Self::Identifier(x) => Iter::B(x.sub_exprs()),
            Self::TupleIndex(x) => Iter::C(x.sub_exprs()),
            Self::Tuple(x) => Iter::D(x.sub_exprs()),
            Self::Call(x) => Iter::E(x.sub_exprs()),
            Self::Closure(x) => Iter::N(x.sub_exprs()),
            Self::Binary(x) => Iter::G(x.sub_exprs()),
            Self::IfElse(x) => Iter::H(x.sub_exprs()),
            Self::While(x) => Iter::F(x.sub_exprs()),
            Self::RefOf(x) => Iter::I(x.sub_exprs()),
            Self::Deref(x) => Iter::J(x.sub_exprs()),
            Self::Paren(x) => Iter::K(x.sub_exprs()),
            Self::RunWith(x) => Iter::L(x.sub_exprs()),
            Self::Errored(x) => Iter::M(x.sub_exprs()),
            Self::StructInitialization(x) => Iter::O(x.sub_exprs()),
            Self::FieldAccess(x) => Iter::P(x.sub_exprs()),
            Self::Move(x) => Iter::Q(x.sub_exprs()),
            Self::StatementBlock(x) => Iter::R(x.sub_exprs()),
            Self::RefToPointer(x) => Iter::S(x.sub_exprs()),
            Self::Coro(x) => Iter::T(x.sub_exprs()),
            Self::Handle(x) => Iter::U(x.sub_exprs()),
            Self::Variant(x) => Iter::V(x.sub_exprs()),
            Self::Panic(x) => Iter::W(x.sub_exprs()),
            Self::NeverToAny(x) => Iter::X(x.sub_exprs()),
            Self::Hole(x) => Iter::Y(x.sub_exprs()),
            Self::Match(x) => Iter::Z(x.sub_exprs()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LvalueRoot {
    NameBinding(NameBindingID),
    Dereference(TypedExprID),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LvalueClassification {
    Lvalue(LvalueRoot),
    NotLvalue,
    Errored,
}

#[derive(Debug, Clone, PartialEq, Eq, StableHash, Encode, Decode, Identifiable)]
pub struct TypedExpr {
    kind: TypedExprKind,
    span: RelativeSpan,
    ty: Interned<Ty>,
}

impl TypedExpr {
    #[must_use]
    pub const fn new(kind: TypedExprKind, span: RelativeSpan, ty: Interned<Ty>) -> Self {
        Self { kind, span, ty }
    }

    #[must_use]
    pub const fn new_error(span: RelativeSpan, ty: Interned<Ty>) -> Self {
        Self { kind: TypedExprKind::Errored(Errored::new_empty()), span, ty }
    }

    #[must_use]
    pub const fn new_error_with_children(
        children: Vec<errored::ErroredChild>,
        span: RelativeSpan,
        ty: Interned<Ty>,
    ) -> Self {
        Self { kind: TypedExprKind::Errored(Errored::new(children)), span, ty }
    }

    #[must_use]
    pub const fn span(&self) -> RelativeSpan { self.span }

    #[must_use]
    pub const fn ty(&self) -> &Interned<Ty> { &self.ty }

    #[must_use]
    pub const fn kind(&self) -> &TypedExprKind { &self.kind }
}

impl MutSubstitutable for TypedExpr {
    async fn apply_mut_subst(&mut self, subst: &Subst, engine: &TrackedEngine) {
        self.ty.apply_in_place(subst, engine).await;

        match &mut self.kind {
            TypedExprKind::Call(call) => call.apply_mut_subst(subst, engine).await,
            TypedExprKind::Coro(coro) => coro.apply_mut_subst(subst, engine).await,
            TypedExprKind::RunWith(run_with) => run_with.apply_mut_subst(subst, engine).await,
            TypedExprKind::Handle(handle) => handle.apply_mut_subst(subst, engine).await,
            TypedExprKind::IfElse(if_else) => if_else.apply_mut_subst(subst, engine).await,
            TypedExprKind::While(while_loop) => while_loop.apply_mut_subst(subst, engine).await,
            TypedExprKind::StatementBlock(block) => block.apply_mut_subst(subst, engine).await,
            TypedExprKind::Match(m) => m.apply_mut_subst(subst, engine).await,
            TypedExprKind::Errored(errored) => errored.apply_mut_subst(subst, engine).await,
            TypedExprKind::Identifier(_)
            | TypedExprKind::Literal(_)
            | TypedExprKind::TupleIndex(_)
            | TypedExprKind::FieldAccess(_)
            | TypedExprKind::Tuple(_)
            | TypedExprKind::Closure(_)
            | TypedExprKind::Binary(_)
            | TypedExprKind::RefOf(_)
            | TypedExprKind::RefToPointer(_)
            | TypedExprKind::Deref(_)
            | TypedExprKind::Move(_)
            | TypedExprKind::Paren(_)
            | TypedExprKind::StructInitialization(_)
            | TypedExprKind::Panic(_)
            | TypedExprKind::NeverToAny(_)
            | TypedExprKind::Hole(_)
            | TypedExprKind::Variant(_) => {}
        }
    }
}

pub type TypedExprID = ID<TypedExpr>;

#[derive(Debug, Clone, PartialEq, Eq, StableHash, Encode, Decode, Default)]
pub struct TypedExprMap {
    typed_exprs: Arena<TypedExpr>,
}

impl TypedExprMap {
    #[must_use]
    pub fn get_expression(&self, id: TypedExprID) -> &TypedExpr {
        self.typed_exprs.get(id).expect("TypedExprID should be valid")
    }

    #[must_use]
    pub fn insert_expression(&mut self, expression: TypedExpr) -> TypedExprID {
        self.typed_exprs.insert(expression)
    }

    /// Iterates over all expressions and their IDs.
    ///
    /// The iteration order is not stable.
    #[must_use]
    pub fn expressions(&self) -> impl ExactSizeIterator<Item = (TypedExprID, &TypedExpr)> {
        self.typed_exprs.iter()
    }

    #[must_use]
    pub fn classify_lvalue(&self, id: TypedExprID) -> LvalueClassification {
        let expression = self.get_expression(id);

        if matches!(
            &*expression.ty,
            Ty::Application(application) if application.view() == ApplicationView::Error
        ) {
            return LvalueClassification::Errored;
        }

        match &expression.kind {
            TypedExprKind::Identifier(identifier) => {
                LvalueClassification::Lvalue(LvalueRoot::NameBinding(identifier.name_binding_id()))
            }
            TypedExprKind::TupleIndex(tuple_index) => self.classify_lvalue(tuple_index.operand()),
            TypedExprKind::FieldAccess(field_access) => {
                self.classify_lvalue(field_access.operand())
            }
            TypedExprKind::Deref(deref) => {
                LvalueClassification::Lvalue(LvalueRoot::Dereference(deref.pointee()))
            }
            TypedExprKind::Paren(paren) => self.classify_lvalue(paren.expression()),
            TypedExprKind::Errored(_) => LvalueClassification::Errored,
            TypedExprKind::Literal(_)
            | TypedExprKind::Tuple(_)
            | TypedExprKind::Call(_)
            | TypedExprKind::Closure(_)
            | TypedExprKind::Coro(_)
            | TypedExprKind::Binary(_)
            | TypedExprKind::IfElse(_)
            | TypedExprKind::While(_)
            | TypedExprKind::StatementBlock(_)
            | TypedExprKind::RefOf(_)
            | TypedExprKind::RefToPointer(_)
            | TypedExprKind::Move(_)
            | TypedExprKind::RunWith(_)
            | TypedExprKind::Handle(_)
            | TypedExprKind::StructInitialization(_)
            | TypedExprKind::Panic(_)
            | TypedExprKind::NeverToAny(_)
            | TypedExprKind::Hole(_)
            | TypedExprKind::Match(_)
            | TypedExprKind::Variant(_) => LvalueClassification::NotLvalue,
        }
    }
}

impl MutSubstitutable for TypedExprMap {
    async fn apply_mut_subst(&mut self, subst: &Subst, engine: &TrackedEngine) {
        for expression in self.typed_exprs.items_mut() {
            expression.apply_mut_subst(subst, engine).await;
        }
    }
}
