use rayc_ir::{
    cfg::{Instruction, Suspendable, Terminator},
    ir_expr::IRExprKind,
    ir_function::IRFunction,
};

use super::Site;

#[cfg(test)]
mod tests;

/// Checks that control never continues past a value of type `!`.
pub(super) fn verify(site: &Site, function: &IRFunction) {
    for block_id in function.reachables().blocks() {
        for instruction in function.block_instructions(block_id) {
            if let Instruction::Expression(expression_id) = instruction
                && matches!(function.get_expression(*expression_id).kind(), IRExprKind::Unreachable)
            {
                site.fail(format_args!(
                    "the dead-code placeholder {expression_id:?} is reachable in {block_id:?}"
                ));
            }
        }

        let Some(Terminator::Suspendable(Suspendable::Invoke(invoke))) =
            function.block_terminator(block_id)
        else {
            continue;
        };

        let resume = invoke.resume_block();
        let returns_never = function
            .block_params(resume)
            .iter()
            .any(|param| function.get_expression(*param).ty().is_never());
        let ends_at_once = function.block_instructions(resume).is_empty()
            && matches!(function.block_terminator(resume), Some(Terminator::Unreachable));

        if returns_never && !ends_at_once {
            site.fail(format_args!(
                "block {resume:?} receives a value of type `!`, but does not end at once"
            ));
        }
    }
}
