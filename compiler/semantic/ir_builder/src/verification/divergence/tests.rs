use rayc_ir::{cfg::Terminator, ir_expr::IRExprKind};

use crate::verification::test_util::FunctionBuilder;

// input: verify
// premise: entry: u = unreachable; return u
// output: panics, the placeholder `u` is in a reachable block
#[tokio::test]
async fn reachable_placeholder_is_rejected() {
    let mut builder = FunctionBuilder::new().await;
    let entry = builder.entry();
    let placeholder = builder.define(entry, IRExprKind::Unreachable);
    builder.terminate(entry, Terminator::Return(Some(placeholder)));

    let message = builder.verification_failure().await;
    assert!(message.ends_with(&format!(
        "the dead-code placeholder {placeholder:?} is reachable in {entry:?}"
    )));
}

// input: verify
// premise: entry: unreachable
//          dead: u = unreachable; return u
// output: passes, `dead` is not reachable
#[tokio::test]
async fn placeholder_in_dead_block_is_accepted() {
    let mut builder = FunctionBuilder::new().await;
    let entry = builder.entry();
    let dead = builder.block();
    builder.terminate(entry, Terminator::Unreachable);
    let placeholder = builder.define(dead, IRExprKind::Unreachable);
    builder.terminate(dead, Terminator::Return(Some(placeholder)));

    builder.verify().await;
}
