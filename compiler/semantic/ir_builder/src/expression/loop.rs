use rayc_ir::cfg::{BlockID, Jump, Terminator};

use crate::builder::BodyBuilder;

mod r#break;
mod r#continue;

/// Where `break` and `continue` jump in the innermost loop.
#[derive(Clone, Copy)]
pub(crate) struct LoopTarget {
    break_target: BlockID,
    continue_target: BlockID,
    scope_depth: usize,
}

impl LoopTarget {
    pub(crate) const fn new(
        break_target: BlockID,
        continue_target: BlockID,
        scope_depth: usize,
    ) -> Self {
        Self { break_target, continue_target, scope_depth }
    }

    const fn break_target(self) -> BlockID { self.break_target }

    const fn continue_target(self) -> BlockID { self.continue_target }
}

impl BodyBuilder<'_> {
    /// Unwinds to the innermost loop and jumps to the block `target` picks.
    fn exit_loop(&mut self, target: fn(LoopTarget) -> BlockID) -> Terminator {
        // outside a loop, binding has already reported an error
        let Some(loop_target) = self.current_loop_target() else {
            return Terminator::Unreachable;
        };

        self.unwind_scopes_from(loop_target.scope_depth);
        Terminator::Jump(Jump::new(target(loop_target)))
    }
}
