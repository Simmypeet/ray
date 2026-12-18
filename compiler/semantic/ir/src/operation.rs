use derive_more::From;
use qbice::{Decode, Encode, StableHash, storage::intern::Interned};
use rayc_qbice::TrackedEngine;
use rayc_type::ty::Ty;

use crate::{
    ir_closure::CaptureOperands,
    ir_expr::IRExprID,
    ir_function::IRFunctionID,
    operation::{
        call::Call,
        perform::Perform,
        run_with::{OperationHandler, RunWith},
    },
    visit::{
        TypeSite, TypeVisitor, TypeVisitorMut, TypeVisitorMutAsync, VisitType, VisitTypeMut,
        VisitTypeMutAsync,
    },
};

pub mod call;
pub mod perform;
pub mod run_with;

/// Whether an operation may suspend the function
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Suspension {
    /// It always suspends: a `perform`.
    Always,

    /// It suspends unless this effect row is empty.
    UnlessEmpty(Interned<Ty>),
}

#[derive(Debug, Clone, PartialEq, Eq, StableHash, Encode, Decode, From)]
pub enum Operation {
    Call(Call),
    Perform(Perform),
    RunWith(RunWith),
}

impl Operation {
    pub async fn suspension(&self, engine: &TrackedEngine) -> Suspension {
        match self {
            Self::Perform(_) => Suspension::Always,
            Self::Call(call) => Suspension::UnlessEmpty(call.callee_effect_row(engine).await),
            Self::RunWith(run_with) => Suspension::UnlessEmpty(run_with.residual_effect().clone()),
        }
    }

    /// Iterates over the values the operation consumes.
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

    /// Iterates over the operands that the operation stores into captures.
    pub fn capture_operands(&self) -> impl Iterator<Item = IRExprID> + '_ {
        let captures = match self {
            Self::RunWith(run_with) => Some([run_with.captures(), run_with.handler_captures()]),
            Self::Call(_) | Self::Perform(_) => None,
        };

        captures.into_iter().flatten().flat_map(CaptureOperands::operands)
    }

    /// Iterates over the nested functions the operation creates.
    pub fn created_functions(&self) -> impl Iterator<Item = IRFunctionID> + '_ {
        let (function, handlers): (Option<IRFunctionID>, &[OperationHandler]) = match self {
            Self::RunWith(run_with) => (Some(run_with.body().function_id()), run_with.handlers()),
            Self::Call(_) | Self::Perform(_) => (None, &[]),
        };

        function.into_iter().chain(handlers.iter().map(OperationHandler::function_id))
    }
}

impl VisitType for Operation {
    fn visit_types<V: TypeVisitor>(&self, site: TypeSite, visitor: &mut V) {
        match self {
            Self::Call(call) => call.visit_types(site, visitor),
            Self::Perform(perform) => perform.visit_types(site, visitor),
            Self::RunWith(run_with) => run_with.visit_types(site, visitor),
        }
    }
}

impl VisitTypeMut for Operation {
    fn visit_types_mut<V: TypeVisitorMut>(&mut self, site: TypeSite, visitor: &mut V) {
        match self {
            Self::Call(call) => call.visit_types_mut(site, visitor),
            Self::Perform(perform) => perform.visit_types_mut(site, visitor),
            Self::RunWith(run_with) => run_with.visit_types_mut(site, visitor),
        }
    }
}

impl VisitTypeMutAsync for Operation {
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
