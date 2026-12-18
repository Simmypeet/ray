use derive_more::From;
use qbice::{Decode, Encode, StableHash};
use rayc_lexical::tree::RelativeSpan;
use rayc_qbice::TrackedEngine;

use crate::{
    cfg::{BlockID, Suspension},
    ir_closure::CaptureOperands,
    ir_expr::IRExprID,
    ir_function::IRFunctionID,
    visit::{
        TypeSite, TypeVisitor, TypeVisitorMut, TypeVisitorMutAsync, VisitType, VisitTypeMut,
        VisitTypeMutAsync,
    },
};

mod call;
mod perform;
mod run_with;

pub use call::{Call, CallTarget};
pub use perform::Perform;
pub use run_with::{HandledFunction, OperationHandler, RunWith};

/// Ends a block with an invocation, which may suspend the function. The
/// resume block's parameter receives its value.
#[derive(Debug, Clone, PartialEq, Eq, StableHash, Encode, Decode)]
pub struct Invoke {
    invocation: Invocation,
    span: RelativeSpan,
    pub(in crate::cfg::terminator) resume: BlockID,

    /// Present exactly when the invocation may suspend.
    pub(in crate::cfg::terminator) abandon: Option<BlockID>,
}

impl Invoke {
    /// # Panics
    ///
    /// Panics if `invocation` is a `perform` without an abandon block: it
    /// always suspends.
    #[must_use]
    pub const fn new(
        invocation: Invocation,
        span: RelativeSpan,
        resume: BlockID,
        abandon: Option<BlockID>,
    ) -> Self {
        assert!(
            abandon.is_some() || !matches!(invocation, Invocation::Perform(_)),
            "a `perform` always suspends"
        );
        Self { invocation, span, resume, abandon }
    }

    #[must_use]
    pub const fn invocation(&self) -> &Invocation { &self.invocation }

    #[must_use]
    pub const fn span(&self) -> RelativeSpan { self.span }

    #[must_use]
    pub const fn resume_block(&self) -> BlockID { self.resume }

    /// Returns the block taken when the function is dropped while it is
    /// suspended here, if the invocation may suspend.
    #[must_use]
    pub const fn abandon_block(&self) -> Option<BlockID> { self.abandon }
}

#[derive(Debug, Clone, PartialEq, Eq, StableHash, Encode, Decode, From)]
pub enum Invocation {
    Call(Call),
    Perform(Perform),
    RunWith(RunWith),
}

impl Invocation {
    pub async fn suspension(&self, engine: &TrackedEngine) -> Suspension {
        match self {
            Self::Perform(_) => Suspension::Always,
            Self::Call(call) => Suspension::UnlessEmpty(call.callee_effect_row(engine).await),
            Self::RunWith(run_with) => Suspension::UnlessEmpty(run_with.residual_effect().clone()),
        }
    }

    /// Iterates over the values it consumes.
    pub fn operands(&self) -> impl Iterator<Item = IRExprID> + '_ {
        let (arguments, run_with) = match self {
            Self::Call(call) => (call.arguments(), None),
            Self::Perform(perform) => (perform.arguments(), None),
            Self::RunWith(run_with) => (&[][..], Some(run_with)),
        };

        arguments.iter().copied().chain(run_with.into_iter().flat_map(|run_with| {
            run_with.captures().operands().chain(run_with.handler_captures().operands())
        }))
    }

    /// Iterates over the operands it stores into captures.
    pub fn capture_operands(&self) -> impl Iterator<Item = IRExprID> + '_ {
        let captures = match self {
            Self::RunWith(run_with) => Some([run_with.captures(), run_with.handler_captures()]),
            Self::Call(_) | Self::Perform(_) => None,
        };

        captures.into_iter().flatten().flat_map(CaptureOperands::operands)
    }

    /// Iterates over the nested functions it creates.
    pub fn created_functions(&self) -> impl Iterator<Item = IRFunctionID> + '_ {
        let (function, handlers): (Option<IRFunctionID>, &[OperationHandler]) = match self {
            Self::RunWith(run_with) => (Some(run_with.body().function_id()), run_with.handlers()),
            Self::Call(_) | Self::Perform(_) => (None, &[]),
        };

        function.into_iter().chain(handlers.iter().map(OperationHandler::function_id))
    }
}

impl VisitType for Invocation {
    fn visit_types<V: TypeVisitor>(&self, site: TypeSite, visitor: &mut V) {
        match self {
            Self::Call(call) => call.visit_types(site, visitor),
            Self::Perform(perform) => perform.visit_types(site, visitor),
            Self::RunWith(run_with) => run_with.visit_types(site, visitor),
        }
    }
}

impl VisitTypeMut for Invocation {
    fn visit_types_mut<V: TypeVisitorMut>(&mut self, site: TypeSite, visitor: &mut V) {
        match self {
            Self::Call(call) => call.visit_types_mut(site, visitor),
            Self::Perform(perform) => perform.visit_types_mut(site, visitor),
            Self::RunWith(run_with) => run_with.visit_types_mut(site, visitor),
        }
    }
}

impl VisitTypeMutAsync for Invocation {
    async fn visit_types_mut_async<V: TypeVisitorMutAsync>(
        &mut self,
        site: TypeSite,
        visitor: &mut V,
    ) {
        match self {
            Self::Call(call) => call.visit_types_mut_async(site, visitor).await,
            Self::Perform(perform) => perform.visit_types_mut_async(site, visitor).await,
            Self::RunWith(run_with) => run_with.visit_types_mut_async(site, visitor).await,
        }
    }
}

impl VisitType for Invoke {
    fn visit_types<V: TypeVisitor>(&self, site: TypeSite, visitor: &mut V) {
        self.invocation.visit_types(site, visitor);
    }
}

impl VisitTypeMut for Invoke {
    fn visit_types_mut<V: TypeVisitorMut>(&mut self, site: TypeSite, visitor: &mut V) {
        self.invocation.visit_types_mut(site, visitor);
    }
}

impl VisitTypeMutAsync for Invoke {
    async fn visit_types_mut_async<V: TypeVisitorMutAsync>(
        &mut self,
        site: TypeSite,
        visitor: &mut V,
    ) {
        self.invocation.visit_types_mut_async(site, visitor).await;
    }
}
