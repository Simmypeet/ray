use qbice::{Decode, Encode, StableHash, storage::intern::Interned};
use rayc_hash::FxHashMap;
use rayc_ir::{
    cfg::{BlockID, Call, Invocation, Suspendable},
    ir_expr::IRExprID,
};
use rayc_symbol::linear_effect::get_effect_linearity;
use rayc_type::ty::{Ty, application::View as ApplicationView, effect_row::EffectRow};

use crate::{layout_context::LayoutContext, savable::Savable};

/// Used to identify a suspension point in the IR. Typically, it's the terminal
/// of a particular block.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
pub struct SuspensionPointID(BlockID);

impl SuspensionPointID {
    #[must_use]
    pub const fn new(block_id: BlockID) -> Self { Self(block_id) }

    #[must_use]
    pub const fn block_id(&self) -> BlockID { self.0 }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SuspendedOn {
    Handler,
    ChildFrame,
    Continuation(IRExprID),
}

impl SuspendedOn {
    pub(crate) const fn holds_child_frame(self) -> bool {
        match self {
            Self::ChildFrame => true,
            Self::Handler | Self::Continuation(_) => false,
        }
    }

    pub(crate) const fn held_value(self) -> Option<Savable> {
        match self {
            Self::Continuation(operand) => Some(Savable::Expression(operand)),
            Self::Handler | Self::ChildFrame => None,
        }
    }
}

impl LayoutContext<'_> {
    pub(crate) async fn is_still_a_suspension_point_after_subst(
        &self,
        suspending: &Suspendable,
    ) -> bool {
        let suspension = suspending.suspension(self.engine()).await;
        let effect_row = self.latest_type(suspension.ruled_out_by().effect()).await;

        !self.is_linear_concrete_row(&effect_row).await
    }

    /// Whether every effect of `effect_row` is linear. A concrete row needs no
    /// givens, and hence no solver.
    async fn is_linear_concrete_row(&self, effect_row: &Interned<Ty>) -> bool {
        for generator in EffectRow::generators_of(effect_row) {
            let label = generator.as_label().expect("should be a concrete label");

            if !self.engine().get_effect_linearity(label.effect_symbol_id()).await {
                return false;
            }
        }

        true
    }

    // NOTE: This still doesn't account for the case where a substitution is
    // applied and the effect row becomes linear
    pub(crate) fn ir_suspension_points(
        &self,
    ) -> impl Iterator<Item = (SuspensionPointID, &Suspendable)> + '_ {
        self.ir_function().traverse().filter_map(|(block_id, block)| {
            Some((SuspensionPointID(block_id), block.terminator()?.suspending()?))
        })
    }

    /// Calculates what the function is suspended on at each suspension point
    /// where it still suspends once the substitution is applied.
    pub(crate) async fn calculate_suspended_on_for_each_suspension_point(
        &self,
    ) -> FxHashMap<SuspensionPointID, SuspendedOn> {
        let mut suspensions = FxHashMap::default();

        for (suspension_point_id, suspending) in self.ir_suspension_points() {
            if self.is_still_a_suspension_point_after_subst(suspending).await {
                let suspended_on = self.suspended_on(suspending).await;
                suspensions.insert(suspension_point_id, suspended_on);
            }
        }

        suspensions
    }

    /// What the function is suspended on while it is suspended at
    /// `suspending`.
    async fn suspended_on(&self, suspending: &Suspendable) -> SuspendedOn {
        match suspending {
            Suspendable::Handle(handle) => SuspendedOn::Continuation(handle.continuation()),
            Suspendable::Invoke(invoke) => match invoke.invocation() {
                Invocation::Perform(_) => SuspendedOn::Handler,

                // `Def.call(k, arguments)` of a continuation takes it first.
                // Any other call runs its callee in a frame of its own.
                Invocation::Call(call) => {
                    if self.calls_continuation(call).await {
                        SuspendedOn::Continuation(call.arguments()[0])
                    } else {
                        SuspendedOn::ChildFrame
                    }
                }

                Invocation::RunWith(_) => SuspendedOn::ChildFrame,
            },
        }
    }

    /// Whether `call` dispatches through the `Def` dictionary of a
    /// continuation, once the substitution is applied.
    async fn calls_continuation(&self, call: &Call) -> bool {
        let Some(dictionary) = call.target().dispatch_instance() else {
            return false;
        };

        matches!(
            &*self.latest_type(dictionary).await,
            Ty::Application(application)
                if matches!(application.view(), ApplicationView::ContinuationDefInstance(_))
        )
    }
}
