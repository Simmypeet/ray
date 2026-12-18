use rayc_ir::cfg::{Conditional, Jump, Terminator};

use crate::verification::test_util::FunctionBuilder;

// input: verify
// premise: push s0; pop s1; return
// output: panics, the pop is not of the active scope
#[tokio::test]
async fn rejects_a_pop_that_is_not_the_active_scope() {
    let mut builder = FunctionBuilder::new().await;
    let entry = builder.entry();
    let (outer, inner) = (builder.scope(), builder.scope());
    builder.push_scope(entry, outer);
    let pop_point = builder.next_point(entry);
    builder.pop_scope(entry, inner);
    builder.terminate(entry, Terminator::Return(None));

    let message = builder.verification_failure().await;
    assert!(message.ends_with(&format!(
        "scope pop at {pop_point:?} popped {inner:?}, but the active scope was {:?}",
        Some(outer),
    )));
}

// input: verify
// premise: entry: if c then then_block else else_block
//          then_block: push s0; jump merge
//          else_block: jump merge
// output: panics, the merge sees both [s0] and []
#[tokio::test]
async fn rejects_different_scope_stacks_at_a_merge() {
    let mut builder = FunctionBuilder::new().await;
    let entry = builder.entry();
    let then_block = builder.block();
    let else_block = builder.block();
    let merge = builder.block();
    let scope = builder.scope();

    let condition = builder.value(entry);
    builder.terminate(
        entry,
        Terminator::Conditional(Conditional::new(condition, then_block, else_block)),
    );
    builder.push_scope(then_block, scope);
    builder.terminate(then_block, Terminator::Jump(Jump::new(merge)));
    builder.terminate(else_block, Terminator::Jump(Jump::new(merge)));
    builder.terminate(merge, Terminator::Return(None));

    // Which stack is reported first depends on the order the branches
    // are processed in, which is not part of the contract.
    let message = builder.verification_failure().await;
    let stacks = [format!("{:?} and []", [scope]), format!("[] and {:?}", [scope])];
    assert!(
        stacks.iter().any(|stacks| message
            .ends_with(&format!("control-flow merge has different active scope stacks: {stacks}")))
    );
}

// input: verify
// premise: push s0; return
// output: panics, s0 is still active at the return
#[tokio::test]
async fn rejects_active_scopes_at_a_return() {
    let mut builder = FunctionBuilder::new().await;
    let entry = builder.entry();
    let scope = builder.scope();
    builder.push_scope(entry, scope);
    builder.terminate(entry, Terminator::Return(None));

    let message = builder.verification_failure().await;
    assert!(
        message.ends_with(&format!("exit from block {entry:?} leaves active scopes {:?}", [scope]))
    );
}
