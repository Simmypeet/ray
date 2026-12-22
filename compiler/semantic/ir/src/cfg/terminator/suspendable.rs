use derive_more::From;
use qbice::{Decode, Encode, StableHash, storage::intern::Interned};
use rayc_lexical::tree::RelativeSpan;
use rayc_qbice::TrackedEngine;
use rayc_type::{ty::Ty, where_clause::LinearEffectPredicate};

use crate::{
    cfg::BlockID,
    ir_expr::IRExprID,
    ir_function::IRFunctionID,
    visit::{
        TypeSite, TypeVisitor, TypeVisitorMut, TypeVisitorMutAsync, VisitType, VisitTypeMut,
        VisitTypeMutAsync,
    },
};

mod handle;
mod invoke;

pub use handle::{Handle, HandledEffect};
pub use invoke::{
    Call, CallTarget, HandledFunction, Invocation, Invoke, OperationHandler, Perform, RunWith,
};

/// When a [`Suspendable`] may suspend the function: unless the effect row it
/// leaves to the function is linear, as the empty row is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suspension {
    unless: LinearEffectPredicate,
}

impl Suspension {
    #[must_use]
    pub const fn unless_linear(effect_row: Interned<Ty>) -> Self {
        Self { unless: LinearEffectPredicate::new(effect_row) }
    }

    /// Returns the predicate that rules the suspension out when it holds.
    #[must_use]
    pub const fn ruled_out_by(&self) -> &LinearEffectPredicate { &self.unless }
}

/// Ends a block with code that may suspend the function. It is a suspension
/// point exactly when it has an abandon block.
#[derive(Debug, Clone, PartialEq, Eq, StableHash, Encode, Decode, From)]
pub enum Suspendable {
    Invoke(Invoke),
    Handle(Handle),
}

impl Suspendable {
    #[must_use]
    pub const fn span(&self) -> RelativeSpan {
        match self {
            Self::Invoke(invoke) => invoke.span(),
            Self::Handle(handle) => handle.span(),
        }
    }

    /// Returns the block whose first parameter receives the result.
    #[must_use]
    pub const fn result_block(&self) -> BlockID {
        match self {
            Self::Invoke(invoke) => invoke.resume_block(),
            Self::Handle(handle) => handle.return_block(),
        }
    }

    /// Returns the block taken when the function is dropped while it is
    /// suspended here, if it may suspend.
    #[must_use]
    pub const fn abandon_block(&self) -> Option<BlockID> {
        match self {
            Self::Invoke(invoke) => invoke.abandon_block(),
            Self::Handle(handle) => handle.abandon_block(),
        }
    }

    pub async fn suspension(&self, engine: &TrackedEngine) -> Suspension {
        match self {
            Self::Invoke(invoke) => invoke.invocation().suspension(engine).await,
            Self::Handle(handle) => Suspension::unless_linear(handle.forwarded_effect().clone()),
        }
    }

    /// Iterates over the values it consumes.
    pub fn operands(&self) -> impl Iterator<Item = IRExprID> + '_ {
        let (handle, invocation) = match self {
            Self::Handle(handle) => (Some([handle.continuation(), handle.value()]), None),
            Self::Invoke(invoke) => (None, Some(invoke.invocation())),
        };

        handle.into_iter().flatten().chain(invocation.into_iter().flat_map(Invocation::operands))
    }

    /// Iterates over the operands it stores into captures.
    pub fn capture_operands(&self) -> impl Iterator<Item = IRExprID> + '_ {
        self.invocation().into_iter().flat_map(Invocation::capture_operands)
    }

    /// Iterates over the nested functions it creates.
    pub fn created_functions(&self) -> impl Iterator<Item = IRFunctionID> + '_ {
        self.invocation().into_iter().flat_map(Invocation::created_functions)
    }

    /// Returns what it invokes, unless it is a `handle`.
    #[must_use]
    pub const fn invocation(&self) -> Option<&Invocation> {
        match self {
            Self::Invoke(invoke) => Some(invoke.invocation()),
            Self::Handle(_) => None,
        }
    }
}

impl VisitType for Suspendable {
    fn visit_types<V: TypeVisitor>(&self, site: TypeSite, visitor: &mut V) {
        match self {
            Self::Invoke(invoke) => invoke.visit_types(site, visitor),
            Self::Handle(handle) => handle.visit_types(site, visitor),
        }
    }
}

impl VisitTypeMut for Suspendable {
    fn visit_types_mut<V: TypeVisitorMut>(&mut self, site: TypeSite, visitor: &mut V) {
        match self {
            Self::Invoke(invoke) => invoke.visit_types_mut(site, visitor),
            Self::Handle(handle) => handle.visit_types_mut(site, visitor),
        }
    }
}

impl VisitTypeMutAsync for Suspendable {
    async fn visit_types_mut_async<V: TypeVisitorMutAsync>(
        &mut self,
        site: TypeSite,
        visitor: &mut V,
    ) {
        match self {
            Self::Invoke(invoke) => invoke.visit_types_mut_async(site, visitor).await,
            Self::Handle(handle) => handle.visit_types_mut_async(site, visitor).await,
        }
    }
}
