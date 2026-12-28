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
    is_solved::IsSolved,
    name_binding::NameBindingID,
    typed_expr::{
        binary::Binary, r#break::Break, call::Call, closure::Closure, r#continue::Continue,
        coro::Coro, deref::Deref, errored::Errored, field_access::FieldAccess, handle::Handle,
        hole::Hole, identifier::Identifier, if_else::IfElse, literal::Literal, r#match::Match,
        r#move::Move, never_to_any::NeverToAny, panic::Panic, paren::Paren, ref_of::RefOf,
        r#return::Return, run_with::RunWith, statement_block::StatementBlock,
        struct_initialization::StructInitialization, tuple::Tuple, tuple_index::TupleIndex,
        variant::Variant, while_loop::While,
    },
    typed_function::TypedFunctionID,
};

pub mod binary;
pub mod r#break;
pub mod call;
pub mod closure;
pub mod r#continue;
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
    fn sub_exprs(&self) -> impl Iterator<Item = SubExpr>;
}

/// Whether a child expression runs every time its parent runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Evaluation {
    Unconditional,
    Conditional,
}

/// A child expression and whether it always runs with its parent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SubExpr {
    id: TypedExprID,
    evaluation: Evaluation,
}

impl SubExpr {
    #[must_use]
    pub const fn unconditional(id: TypedExprID) -> Self {
        Self { id, evaluation: Evaluation::Unconditional }
    }

    #[must_use]
    pub const fn conditional(id: TypedExprID) -> Self {
        Self { id, evaluation: Evaluation::Conditional }
    }

    #[must_use]
    pub const fn id(self) -> TypedExprID { self.id }

    #[must_use]
    pub const fn evaluation(self) -> Evaluation { self.evaluation }

    #[must_use]
    pub const fn is_unconditional(self) -> bool {
        match self.evaluation {
            Evaluation::Unconditional => true,
            Evaluation::Conditional => false,
        }
    }

    /// Marks the child as one that runs only on some paths of its parent.
    #[must_use]
    pub const fn into_conditional(self) -> Self { Self::conditional(self.id) }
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
    Return(Return),
    Break(Break),
    Continue(Continue),
    Errored(Errored),
}

// There must be a better way to do this while doesn't require boxing the
// iterator 😭
/// The iterator of the child expressions of a [`TypedExprKind`], one variant
/// per kind of expression.
enum Iter<A, B, C, D, E, F, G, H, I, J, K, L, M, N, O, P, Q, R, S, T, U, V, W, X, Y, Z, AA, AB> {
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
    AA(AA),
    AB(AB),
}

impl<A, B, C, D, E, F, G, H, I, J, K, L, M, N, O, P, Q, R, S, T, U, V, W, X, Y, Z, AA, AB> Iterator
    for Iter<A, B, C, D, E, F, G, H, I, J, K, L, M, N, O, P, Q, R, S, T, U, V, W, X, Y, Z, AA, AB>
where
    A: Iterator<Item = SubExpr>,
    B: Iterator<Item = SubExpr>,
    C: Iterator<Item = SubExpr>,
    D: Iterator<Item = SubExpr>,
    E: Iterator<Item = SubExpr>,
    F: Iterator<Item = SubExpr>,
    G: Iterator<Item = SubExpr>,
    H: Iterator<Item = SubExpr>,
    I: Iterator<Item = SubExpr>,
    J: Iterator<Item = SubExpr>,
    K: Iterator<Item = SubExpr>,
    L: Iterator<Item = SubExpr>,
    M: Iterator<Item = SubExpr>,
    N: Iterator<Item = SubExpr>,
    O: Iterator<Item = SubExpr>,
    P: Iterator<Item = SubExpr>,
    Q: Iterator<Item = SubExpr>,
    R: Iterator<Item = SubExpr>,
    S: Iterator<Item = SubExpr>,
    T: Iterator<Item = SubExpr>,
    U: Iterator<Item = SubExpr>,
    V: Iterator<Item = SubExpr>,
    W: Iterator<Item = SubExpr>,
    X: Iterator<Item = SubExpr>,
    Y: Iterator<Item = SubExpr>,
    Z: Iterator<Item = SubExpr>,
    AA: Iterator<Item = SubExpr>,
    AB: Iterator<Item = SubExpr>,
{
    type Item = SubExpr;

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
            Self::AA(iter) => iter.next(),
            Self::AB(iter) => iter.next(),
        }
    }
}

impl SubExprs for TypedExprKind {
    fn sub_exprs(&self) -> impl Iterator<Item = SubExpr> {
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
            Self::Coro(x) => Iter::T(x.sub_exprs()),
            Self::Handle(x) => Iter::U(x.sub_exprs()),
            Self::Variant(x) => Iter::V(x.sub_exprs()),
            Self::Panic(x) => Iter::W(x.sub_exprs()),
            Self::NeverToAny(x) => Iter::X(x.sub_exprs()),
            Self::Hole(x) => Iter::Y(x.sub_exprs()),
            Self::Match(x) => Iter::Z(x.sub_exprs()),
            Self::Return(x) => Iter::S(x.sub_exprs()),
            Self::Break(x) => Iter::AA(x.sub_exprs()),
            Self::Continue(x) => Iter::AB(x.sub_exprs()),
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

    pub fn created_typed_function_id(&self) -> impl Iterator<Item = TypedFunctionID> {
        std::iter::from_coroutine(
            #[coroutine]
            || match &self.kind {
                TypedExprKind::Closure(c) => yield c.function_id(),
                TypedExprKind::RunWith(rw) => {
                    yield rw.body();
                    for handler in rw.operation_handlers() {
                        yield handler;
                    }
                }

                TypedExprKind::Identifier(_)
                | TypedExprKind::Literal(_)
                | TypedExprKind::TupleIndex(_)
                | TypedExprKind::FieldAccess(_)
                | TypedExprKind::Tuple(_)
                | TypedExprKind::Call(_)
                | TypedExprKind::Coro(_)
                | TypedExprKind::Binary(_)
                | TypedExprKind::IfElse(_)
                | TypedExprKind::While(_)
                | TypedExprKind::RefOf(_)
                | TypedExprKind::Deref(_)
                | TypedExprKind::Move(_)
                | TypedExprKind::Paren(_)
                | TypedExprKind::Handle(_)
                | TypedExprKind::StructInitialization(_)
                | TypedExprKind::Variant(_)
                | TypedExprKind::StatementBlock(_)
                | TypedExprKind::Panic(_)
                | TypedExprKind::NeverToAny(_)
                | TypedExprKind::Hole(_)
                | TypedExprKind::Match(_)
                | TypedExprKind::Return(_)
                | TypedExprKind::Break(_)
                | TypedExprKind::Continue(_)
                | TypedExprKind::Errored(_) => {}
            },
        )
    }

    #[must_use]
    pub const fn is_errored(&self) -> bool {
        match self.kind {
            TypedExprKind::Errored(_) => true,
            TypedExprKind::Identifier(_)
            | TypedExprKind::Literal(_)
            | TypedExprKind::TupleIndex(_)
            | TypedExprKind::FieldAccess(_)
            | TypedExprKind::Tuple(_)
            | TypedExprKind::Call(_)
            | TypedExprKind::Closure(_)
            | TypedExprKind::Coro(_)
            | TypedExprKind::Binary(_)
            | TypedExprKind::IfElse(_)
            | TypedExprKind::While(_)
            | TypedExprKind::RefOf(_)
            | TypedExprKind::Deref(_)
            | TypedExprKind::Move(_)
            | TypedExprKind::Paren(_)
            | TypedExprKind::RunWith(_)
            | TypedExprKind::Handle(_)
            | TypedExprKind::StructInitialization(_)
            | TypedExprKind::Variant(_)
            | TypedExprKind::StatementBlock(_)
            | TypedExprKind::Panic(_)
            | TypedExprKind::NeverToAny(_)
            | TypedExprKind::Hole(_)
            | TypedExprKind::Match(_)
            | TypedExprKind::Return(_)
            | TypedExprKind::Break(_)
            | TypedExprKind::Continue(_) => false,
        }
    }
}

impl MutSubstitutable for TypedExpr {
    async fn apply_mut_subst(&mut self, subst: &Subst, engine: &TrackedEngine) {
        self.ty.apply_in_place(subst, engine).await;

        match &mut self.kind {
            TypedExprKind::Call(call) => call.apply_mut_subst(subst, engine).await,
            TypedExprKind::Coro(coro) => coro.apply_mut_subst(subst, engine).await,
            TypedExprKind::RunWith(run_with) => run_with.apply_mut_subst(subst, engine).await,
            TypedExprKind::Handle(handle) => handle.apply_mut_subst(subst, engine).await,
            TypedExprKind::While(while_loop) => while_loop.apply_mut_subst(subst, engine).await,
            TypedExprKind::StatementBlock(block) => block.apply_mut_subst(subst, engine).await,
            TypedExprKind::Errored(errored) => errored.apply_mut_subst(subst, engine).await,
            TypedExprKind::IfElse(_)
            | TypedExprKind::Match(_)
            | TypedExprKind::Identifier(_)
            | TypedExprKind::Literal(_)
            | TypedExprKind::TupleIndex(_)
            | TypedExprKind::FieldAccess(_)
            | TypedExprKind::Tuple(_)
            | TypedExprKind::Closure(_)
            | TypedExprKind::Binary(_)
            | TypedExprKind::RefOf(_)
            | TypedExprKind::Deref(_)
            | TypedExprKind::Move(_)
            | TypedExprKind::Paren(_)
            | TypedExprKind::StructInitialization(_)
            | TypedExprKind::Panic(_)
            | TypedExprKind::NeverToAny(_)
            | TypedExprKind::Hole(_)
            | TypedExprKind::Return(_)
            | TypedExprKind::Break(_)
            | TypedExprKind::Continue(_)
            | TypedExprKind::Variant(_) => {}
        }
    }
}

impl IsSolved for TypedExpr {
    fn is_solved(&self) -> bool {
        self.ty.is_solved()
            && match &self.kind {
                TypedExprKind::Call(call) => call.is_solved(),
                TypedExprKind::Coro(coro) => coro.is_solved(),
                TypedExprKind::RunWith(run_with) => run_with.is_solved(),
                TypedExprKind::Handle(handle) => handle.is_solved(),
                TypedExprKind::While(while_loop) => while_loop.is_solved(),
                TypedExprKind::StatementBlock(block) => block.is_solved(),
                TypedExprKind::Errored(errored) => errored.is_solved(),
                TypedExprKind::IfElse(_)
                | TypedExprKind::Match(_)
                | TypedExprKind::Identifier(_)
                | TypedExprKind::Literal(_)
                | TypedExprKind::TupleIndex(_)
                | TypedExprKind::FieldAccess(_)
                | TypedExprKind::Tuple(_)
                | TypedExprKind::Closure(_)
                | TypedExprKind::Binary(_)
                | TypedExprKind::RefOf(_)
                | TypedExprKind::Deref(_)
                | TypedExprKind::Move(_)
                | TypedExprKind::Paren(_)
                | TypedExprKind::StructInitialization(_)
                | TypedExprKind::Panic(_)
                | TypedExprKind::NeverToAny(_)
                | TypedExprKind::Hole(_)
                | TypedExprKind::Return(_)
                | TypedExprKind::Break(_)
                | TypedExprKind::Continue(_)
                | TypedExprKind::Variant(_) => true,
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
    pub fn expressions(&self) -> impl ExactSizeIterator<Item = (TypedExprID, &TypedExpr)> {
        self.typed_exprs.iter()
    }

    /// Iterates over `root` and every expression nested in it, in pre-order.
    #[must_use]
    pub fn descendants(&self, root: TypedExprID) -> Descendants<'_> {
        Descendants { map: self, stack: vec![root] }
    }

    /// Whether `root` or any expression nested in it is errored.
    #[must_use]
    pub fn contains_errored(&self, root: TypedExprID) -> bool {
        self.descendants(root).any(|(_, expression)| expression.is_errored())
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
            | TypedExprKind::Move(_)
            | TypedExprKind::RunWith(_)
            | TypedExprKind::Handle(_)
            | TypedExprKind::StructInitialization(_)
            | TypedExprKind::Panic(_)
            | TypedExprKind::NeverToAny(_)
            | TypedExprKind::Hole(_)
            | TypedExprKind::Match(_)
            | TypedExprKind::Return(_)
            | TypedExprKind::Break(_)
            | TypedExprKind::Continue(_)
            | TypedExprKind::Variant(_) => LvalueClassification::NotLvalue,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Descendants<'a> {
    map: &'a TypedExprMap,
    stack: Vec<TypedExprID>,
}

impl<'a> Iterator for Descendants<'a> {
    type Item = (TypedExprID, &'a TypedExpr);

    fn next(&mut self) -> Option<Self::Item> {
        let id = self.stack.pop()?;
        let expression = self.map.get_expression(id);

        self.stack.extend(expression.kind.sub_exprs().map(SubExpr::id));

        Some((id, expression))
    }
}

impl MutSubstitutable for TypedExprMap {
    async fn apply_mut_subst(&mut self, subst: &Subst, engine: &TrackedEngine) {
        for expression in self.typed_exprs.items_mut() {
            expression.apply_mut_subst(subst, engine).await;
        }
    }
}

impl IsSolved for TypedExprMap {
    fn is_solved(&self) -> bool { self.typed_exprs.items().all(IsSolved::is_solved) }
}
