use rayc_ir::{
    cfg::{Conditional, Jump, Point, Terminator},
    ir_expr::tuple::Tuple,
};

use crate::verification::test_util::FunctionBuilder;

// input: verify
// premise: entry: c = ..; if c then then_block else else_block
//          then_block: x = ..; jump merge
//          else_block: jump merge
//          merge: return x
// output: panics, `x` is used at the return before its definition
#[tokio::test]
async fn value_defined_on_one_path_is_undefined_after_the_merge() {
    let mut builder = FunctionBuilder::new().await;
    let entry = builder.entry();
    let then_block = builder.block();
    let else_block = builder.block();
    let merge = builder.block();

    let condition = builder.value(entry);
    builder.terminate(
        entry,
        Terminator::Conditional(Conditional::new(condition, then_block, else_block)),
    );
    let x = builder.value(then_block);
    builder.terminate(then_block, Terminator::Jump(Jump::new(merge)));
    builder.terminate(else_block, Terminator::Jump(Jump::new(merge)));
    builder.terminate(merge, Terminator::Return(Some(x)));

    let message = builder.verification_failure().await;
    assert!(message.ends_with(&format!(
        "value {x:?} is used at {:?}, but not defined on every path there",
        Point::Terminator(merge)
    )));
}

// input: verify
// premise: v = ..; t = (v, v); return t
// output: panics, `v` is used twice at `t`
#[tokio::test]
async fn value_used_twice_is_rejected() {
    let mut builder = FunctionBuilder::new().await;
    let entry = builder.entry();
    let v = builder.value(entry);
    let t_point = builder.next_point(entry);
    let t = builder.define(entry, Tuple::new(vec![v, v]));
    builder.terminate(entry, Terminator::Return(Some(t)));

    let message = builder.verification_failure().await;
    assert!(message.ends_with(&format!(
        "value {v:?} is used at {t_point:?}, but already used on some path there"
    )));
}

// input: verify
// premise: entry: v = ..; c = ..; if c then then_block else else_block
//          then_block: discard v; jump merge
//          else_block: jump merge
//          merge: return v
// output: panics, `v` is used again at the return after `then_block`
//         consumed it
#[tokio::test]
async fn value_consumed_on_one_path_cannot_be_used_after_the_merge() {
    let mut builder = FunctionBuilder::new().await;
    let entry = builder.entry();
    let then_block = builder.block();
    let else_block = builder.block();
    let merge = builder.block();

    let v = builder.value(entry);
    let condition = builder.value(entry);
    builder.terminate(
        entry,
        Terminator::Conditional(Conditional::new(condition, then_block, else_block)),
    );
    builder.discard(then_block, v);
    builder.terminate(then_block, Terminator::Jump(Jump::new(merge)));
    builder.terminate(else_block, Terminator::Jump(Jump::new(merge)));
    builder.terminate(merge, Terminator::Return(Some(v)));

    let message = builder.verification_failure().await;
    assert!(message.ends_with(&format!(
        "value {v:?} is used at {:?}, but already used on some path there",
        Point::Terminator(merge)
    )));
}

// input: verify
// premise: entry: jump head
//          head: c = ..; if c then body else exit
//          body: v = ..; discard v; jump head
//          exit: return
// output: no panic, each iteration defines `v` afresh before using it
#[tokio::test]
async fn value_defined_in_a_loop_is_used_once_per_iteration() {
    let mut builder = FunctionBuilder::new().await;
    let entry = builder.entry();
    let head = builder.block();
    let body = builder.block();
    let exit = builder.block();

    builder.terminate(entry, Terminator::Jump(Jump::new(head)));
    let condition = builder.value(head);
    builder.terminate(head, Terminator::Conditional(Conditional::new(condition, body, exit)));
    let v = builder.value(body);
    builder.discard(body, v);
    builder.terminate(body, Terminator::Jump(Jump::new(head)));
    builder.terminate(exit, Terminator::Return(None));

    builder.verify().await;
}
