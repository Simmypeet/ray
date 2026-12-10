use derive_more::From;
use qbice::{Decode, Encode, StableHash, storage::intern::Interned};
use rayc_arena::{Arena, ID};
use rayc_lexical::tree::RelativeSpan;
use rayc_qbice::TrackedEngine;
use rayc_type::ty::Ty;

use crate::{
    ir_closure::CaptureOperands,
    ir_expr::{
        binary::Binary,
        call::Call,
        closure::Closure,
        coroutine::Coroutine,
        handle::{Handle, Yielded},
        literal::Literal,
        load::Load,
        perform::Perform,
        phi::Phi,
        ref_of::RefOf,
        ref_to_pointer::RefToPointer,
        run_with::{OperationHandler, RunWith},
        struct_initialization::StructInitialization,
        tuple::Tuple,
        variant::Variant,
    },
    ir_function::IRFunctionID,
    visit::{
        TypeSite, TypeVisitor, TypeVisitorMut, TypeVisitorMutAsync, VisitType, VisitTypeMut,
        VisitTypeMutAsync,
    },
};

pub mod binary;
pub mod call;
pub mod closure;
pub mod coroutine;
pub mod handle;
pub mod literal;
pub mod load;
pub mod perform;
pub mod phi;
pub mod ref_of;
pub mod ref_to_pointer;
pub mod run_with;
pub mod struct_initialization;
pub mod tuple;
pub mod variant;

/// Identifies an expression value stored in a function's expression arena.
pub type IRExprID = ID<IRExpr>;

/// Whether evaluating an expression may suspend the function; see
/// [`IRExprKind::suspension`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Suspension {
    /// The expression never suspends.
    Never,

    /// The expression always suspends: a `perform`.
    Always,

    /// The expression suspends unless this effect row is empty.
    UnlessEmpty(Interned<Ty>),
}

#[derive(Debug, Clone, PartialEq, Eq, StableHash, Encode, Decode, From)]
pub enum IRExprKind {
    Error,
    Unreachable,
    Literal(Literal),
    RefOf(RefOf),
    RefToPointer(RefToPointer),
    Load(Load),
    Phi(Phi),
    Binary(Binary),
    Call(Call),
    Perform(Perform),
    RunWith(RunWith),
    Tuple(Tuple),
    Closure(Closure),
    Coroutine(Coroutine),
    Handle(Handle),
    Yielded(Yielded),
    StructInitialization(StructInitialization),
    Variant(Variant),
}

impl IRExprKind {
    /// Returns the phi this expression is, if it is one.
    #[must_use]
    pub const fn as_phi(&self) -> Option<&Phi> {
        match self {
            Self::Phi(phi) => Some(phi),
            Self::Error
            | Self::Unreachable
            | Self::Literal(_)
            | Self::RefOf(_)
            | Self::RefToPointer(_)
            | Self::Load(_)
            | Self::Binary(_)
            | Self::Call(_)
            | Self::Perform(_)
            | Self::RunWith(_)
            | Self::Tuple(_)
            | Self::Closure(_)
            | Self::Coroutine(_)
            | Self::Yielded(_)
            | Self::Handle(_)
            | Self::StructInitialization(_)
            | Self::Variant(_) => None,
        }
    }

    /// Returns the `Coroutine` this expression is, if it is one.
    #[must_use]
    pub const fn as_coroutine(&self) -> Option<&Coroutine> {
        match self {
            Self::Coroutine(coroutine) => Some(coroutine),
            Self::Error
            | Self::Unreachable
            | Self::Literal(_)
            | Self::RefOf(_)
            | Self::RefToPointer(_)
            | Self::Load(_)
            | Self::Phi(_)
            | Self::Binary(_)
            | Self::Call(_)
            | Self::Perform(_)
            | Self::RunWith(_)
            | Self::Tuple(_)
            | Self::Closure(_)
            | Self::Handle(_)
            | Self::Yielded(_)
            | Self::StructInitialization(_)
            | Self::Variant(_) => None,
        }
    }

    /// Returns the `Handle` this expression is, if it is one.
    #[must_use]
    pub const fn as_handle(&self) -> Option<&Handle> {
        match self {
            Self::Handle(handle) => Some(handle),
            Self::Error
            | Self::Unreachable
            | Self::Literal(_)
            | Self::RefOf(_)
            | Self::RefToPointer(_)
            | Self::Load(_)
            | Self::Phi(_)
            | Self::Binary(_)
            | Self::Call(_)
            | Self::Perform(_)
            | Self::RunWith(_)
            | Self::Tuple(_)
            | Self::Closure(_)
            | Self::Coroutine(_)
            | Self::Yielded(_)
            | Self::StructInitialization(_)
            | Self::Variant(_) => None,
        }
    }

    /// Returns the phi this expression is, if it is one, for rewiring its
    /// incoming blocks.
    pub(crate) const fn as_phi_mut(&mut self) -> Option<&mut Phi> {
        match self {
            Self::Phi(phi) => Some(phi),
            Self::Error
            | Self::Unreachable
            | Self::Literal(_)
            | Self::RefOf(_)
            | Self::RefToPointer(_)
            | Self::Load(_)
            | Self::Binary(_)
            | Self::Call(_)
            | Self::Perform(_)
            | Self::RunWith(_)
            | Self::Tuple(_)
            | Self::Closure(_)
            | Self::Coroutine(_)
            | Self::Yielded(_)
            | Self::Handle(_)
            | Self::StructInitialization(_)
            | Self::Variant(_) => None,
        }
    }

    /// Returns whether evaluating this expression is a suspension point: the
    /// function may be suspended there, so a [`Terminator::Suspend`] has to
    /// evaluate it.
    ///
    /// That is every `perform`, every call whose callee has an effect, and
    /// every `run ... with` that has an effect of its own. Whether a row is
    /// empty is left to the caller: the row is returned as written, and may
    /// only reduce to `{}` under the givens of the function, such as the
    /// `Effect` of a closure's `Def` instance.
    ///
    /// The effect of a `run ... with` is its residual effect, which is also the
    /// effect of the function creating it. A `run ... with` whose body and
    /// handlers perform nothing, in a function that has an effect, is
    /// therefore still a suspension point.
    ///
    /// [`Terminator::Suspend`]: crate::cfg::Terminator::Suspend
    pub async fn suspension(&self, engine: &TrackedEngine) -> Suspension {
        match self {
            Self::Perform(_) => Suspension::Always,
            Self::Call(call) => Suspension::UnlessEmpty(call.callee_effect_row(engine).await),
            Self::RunWith(run_with) => Suspension::UnlessEmpty(run_with.residual_effect().clone()),

            // Resuming a coroutine suspends the function when it forwards an
            // operation, which only happens when there is one to forward.
            Self::Handle(handle) => Suspension::UnlessEmpty(handle.forwarded_effect().clone()),

            Self::Error
            | Self::Unreachable
            | Self::Literal(_)
            | Self::RefOf(_)
            | Self::RefToPointer(_)
            | Self::Load(_)
            | Self::Phi(_)
            | Self::Binary(_)
            | Self::Tuple(_)
            | Self::Closure(_)
            | Self::Coroutine(_)
            | Self::Yielded(_)
            | Self::StructInitialization(_)
            | Self::Variant(_) => Suspension::Never,
        }
    }

    /// Returns the operands this expression stores in the capture layout of
    /// a nested function it creates: the captures of a closure, or those of
    /// the handled body and of the operation handlers of a `run ... with`.
    pub fn capture_operands(&self) -> impl Iterator<Item = IRExprID> + '_ {
        let (captures, handler_captures) = match self {
            Self::Closure(closure) => (Some(closure.captures()), None),
            Self::RunWith(run_with) => {
                (Some(run_with.captures()), Some(run_with.handler_captures()))
            }
            Self::Error
            | Self::Unreachable
            | Self::Literal(_)
            | Self::RefOf(_)
            | Self::RefToPointer(_)
            | Self::Load(_)
            | Self::Phi(_)
            | Self::Binary(_)
            | Self::Call(_)
            | Self::Perform(_)
            | Self::Tuple(_)
            | Self::Coroutine(_)
            | Self::Yielded(_)
            | Self::Handle(_)
            | Self::StructInitialization(_)
            | Self::Variant(_) => (None, None),
        };

        captures.into_iter().chain(handler_captures).flat_map(CaptureOperands::operands)
    }

    /// Returns the nested functions this expression creates: the body of a
    /// closure, or the handled body and the operation handlers of a `run ...
    /// with`.
    pub fn created_functions(&self) -> impl Iterator<Item = IRFunctionID> + '_ {
        let (function, handlers): (Option<IRFunctionID>, &[OperationHandler]) = match self {
            Self::Closure(closure) => (Some(closure.function_id()), &[]),
            Self::RunWith(run_with) => (Some(run_with.body().function_id()), run_with.handlers()),
            Self::Error
            | Self::Unreachable
            | Self::Literal(_)
            | Self::RefOf(_)
            | Self::RefToPointer(_)
            | Self::Load(_)
            | Self::Phi(_)
            | Self::Binary(_)
            | Self::Call(_)
            | Self::Perform(_)
            | Self::Tuple(_)
            | Self::Coroutine(_)
            | Self::Yielded(_)
            | Self::Handle(_)
            | Self::StructInitialization(_)
            | Self::Variant(_) => (None, &[]),
        };

        function.into_iter().chain(handlers.iter().map(OperationHandler::function_id))
    }

    /// Returns the expressions this expression takes as operands, including
    /// the incoming values of a phi, in unspecified order.
    pub fn operands(&self) -> impl Iterator<Item = IRExprID> + '_ {
        // One variant per shape of operand list, which avoids boxing the
        // iterator.
        enum Iter<A, B, C, D, E, F, G, H, I> {
            None(A),
            Optional(I),
            Single(G),
            Pair(B),
            Slice(C),
            Captures(H),
            RunWithCaptures(D),
            Phi(E),
            Fields(F),
        }

        impl<A, B, C, D, E, F, G, H, I> Iterator for Iter<A, B, C, D, E, F, G, H, I>
        where
            A: Iterator<Item = IRExprID>,
            B: Iterator<Item = IRExprID>,
            C: Iterator<Item = IRExprID>,
            D: Iterator<Item = IRExprID>,
            E: Iterator<Item = IRExprID>,
            F: Iterator<Item = IRExprID>,
            G: Iterator<Item = IRExprID>,
            H: Iterator<Item = IRExprID>,
            I: Iterator<Item = IRExprID>,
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
                    Self::RunWithCaptures(iter) => iter.next(),
                    Self::Phi(iter) => iter.next(),
                    Self::Fields(iter) => iter.next(),
                }
            }
        }

        match self {
            Self::Error
            | Self::Unreachable
            | Self::Literal(_)
            | Self::RefOf(_)
            | Self::Load(_)
            | Self::Yielded(_) => Iter::None(std::iter::empty()),
            Self::Handle(handle) => Iter::Pair([handle.continuation(), handle.value()].into_iter()),
            Self::Phi(phi) => Iter::Phi(phi.incoming().map(|(_, value)| value)),
            Self::Binary(binary) => Iter::Pair([binary.left(), binary.right()].into_iter()),
            Self::Call(call) => Iter::Slice(call.arguments().iter().copied()),
            Self::Perform(perform) => Iter::Slice(perform.arguments().iter().copied()),
            Self::Tuple(tuple) => Iter::Slice(tuple.elements().iter().copied()),
            Self::RefToPointer(coercion) => Iter::Single(std::iter::once(coercion.reference())),
            Self::Closure(closure) => Iter::Captures(closure.captures().operands()),
            Self::Coroutine(coroutine) => Iter::Slice(coroutine.arguments().iter().copied()),
            Self::RunWith(run_with) => Iter::RunWithCaptures(
                run_with.captures().operands().chain(run_with.handler_captures().operands()),
            ),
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

    /// Returns the phi the expression `id` is, if it is one.
    pub(crate) fn phi_mut(&mut self, id: IRExprID) -> Option<&mut Phi> {
        self.expressions.get_mut(id).unwrap().kind.as_phi_mut()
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

/// Visits the types the operation itself uses, such as the substitution of a
/// call, but not the type of the value it produces; see [`IRExpr::ty`].
impl VisitType for IRExprKind {
    fn visit_types<V: TypeVisitor>(&self, site: TypeSite, visitor: &mut V) {
        match self {
            Self::Call(call) => call.visit_types(site, visitor),
            Self::Perform(perform) => perform.visit_types(site, visitor),
            Self::RunWith(run_with) => run_with.visit_types(site, visitor),
            Self::Handle(handle) => handle.visit_types(site, visitor),

            Self::Error
            | Self::Unreachable
            | Self::Literal(_)
            | Self::RefOf(_)
            | Self::RefToPointer(_)
            | Self::Load(_)
            | Self::Phi(_)
            | Self::Binary(_)
            | Self::Tuple(_)
            | Self::StructInitialization(_)
            | Self::Variant(_)
            | Self::Coroutine(_)
            | Self::Yielded(_)
            | Self::Closure(_) => {}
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

        match &mut self.kind {
            IRExprKind::Call(call) => call.visit_types_mut(site, visitor),
            IRExprKind::Perform(perform) => perform.visit_types_mut(site, visitor),
            IRExprKind::RunWith(run_with) => run_with.visit_types_mut(site, visitor),
            IRExprKind::Handle(handle) => handle.visit_types_mut(site, visitor),

            IRExprKind::Error
            | IRExprKind::Unreachable
            | IRExprKind::Literal(_)
            | IRExprKind::RefOf(_)
            | IRExprKind::RefToPointer(_)
            | IRExprKind::Load(_)
            | IRExprKind::Phi(_)
            | IRExprKind::Binary(_)
            | IRExprKind::Tuple(_)
            | IRExprKind::StructInitialization(_)
            | IRExprKind::Variant(_)
            | IRExprKind::Coroutine(_)
            | IRExprKind::Yielded(_)
            | IRExprKind::Closure(_) => {}
        }
    }
}

impl VisitTypeMutAsync for IRExpr {
    async fn visit_types_mut_async<V: TypeVisitorMutAsync>(
        &mut self,
        site: TypeSite,
        visitor: &mut V,
    ) {
        visitor.visit_type_mut_async(&mut self.ty, site).await;

        match &mut self.kind {
            IRExprKind::Call(call) => call.visit_types_mut_async(site, visitor).await,
            IRExprKind::Perform(perform) => perform.visit_types_mut_async(site, visitor).await,
            IRExprKind::RunWith(run_with) => run_with.visit_types_mut_async(site, visitor).await,
            IRExprKind::Handle(handle) => handle.visit_types_mut_async(site, visitor).await,

            IRExprKind::Error
            | IRExprKind::Unreachable
            | IRExprKind::Literal(_)
            | IRExprKind::RefOf(_)
            | IRExprKind::RefToPointer(_)
            | IRExprKind::Load(_)
            | IRExprKind::Phi(_)
            | IRExprKind::Binary(_)
            | IRExprKind::Tuple(_)
            | IRExprKind::StructInitialization(_)
            | IRExprKind::Variant(_)
            | IRExprKind::Coroutine(_)
            | IRExprKind::Yielded(_)
            | IRExprKind::Closure(_) => {}
        }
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
