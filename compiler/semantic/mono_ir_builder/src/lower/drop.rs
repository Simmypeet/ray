use qbice::storage::intern::Interned;
use rayc_coroutine_frame_layout::savable::Savable;
use rayc_ir::{
    address::Local,
    cfg::{AddressDrop, ExprDiscard},
    ir_closure::CaptureID,
};
use rayc_mono_ir::{
    MonoCoroutineInstance, MonoFunctionInstance,
    layout::coroutine::FrameState,
    place::{FieldIndex, Place},
    ty::{AggregateType, MonoType},
};
use rayc_type::ty::Ty;

use super::coro::Upvars;
use crate::{
    context::Context,
    emitter::{Block, Emitter, Switch},
    resolver::InstanceCallable,
};

impl Emitter<'_> {
    pub(super) async fn lower_expr_discard(
        &mut self,
        block: Block,
        discard: &ExprDiscard,
        ctx: &Context<'_>,
    ) -> Block {
        let destination = self.new_unit_place();

        let value = ctx.expression_place(discard.expression());
        let mut block = self.lower_drop(block, value, discard.drop_instance(), destination).await;
        self.free_frame_box(&mut block, Savable::Expression(discard.expression()), ctx);

        block
    }

    pub(super) async fn lower_address_drop(
        &mut self,
        block: Block,
        drop: &AddressDrop,
        ctx: &Context<'_>,
    ) -> Block {
        let destination = self.new_unit_place();

        let value = self.lower_address(drop.address(), ctx).await;
        let mut block = self.lower_drop(block, value, drop.drop_instance(), destination).await;

        match drop.address().whole_local() {
            Some(local) => self.free_frame_box(&mut block, Savable::Local(local), ctx),
            None => assert!(
                drop.address()
                    .direct_local()
                    .is_none_or(|local| ctx.frame_box(Savable::Local(local)).is_none()),
                "a boxed local holds a frame, which is only dropped whole"
            ),
        }

        block
    }
}

impl Emitter<'_> {
    pub(crate) async fn lower_drop(
        &mut self,
        mut block: Block,
        value: Place,
        dictionary: &Interned<Ty>,
        destination: Place,
    ) -> Block {
        match self.resolver().resolve_drop_call(dictionary).await {
            InstanceCallable::Definition(callee) => {
                let arguments = vec![value.into()];
                self.lower_call_with_args(
                    &mut block,
                    callee.into(),
                    arguments,
                    Vec::new(),
                    destination,
                )
                .await;
                block
            }
            InstanceCallable::TupleDrop(element_instances) => {
                Box::pin(self.lower_tuple_drop(block, &value, &element_instances, destination))
                    .await
            }
            InstanceCallable::ClosureDrop(captures) => {
                Box::pin(self.lower_closure_drop(block, &value, &captures, destination)).await
            }
            InstanceCallable::NominalDrop(instance) => {
                self.lower_nominal_drop_call(&mut block, instance, vec![value.into()], destination);
                block
            }
            InstanceCallable::CoroutineDrop { coroutine, upvars } => {
                Box::pin(self.lower_coroutine_drop_call(
                    block,
                    &value,
                    &coroutine,
                    &upvars,
                    destination,
                ))
                .await
            }
            InstanceCallable::NoOp => block,
            InstanceCallable::Closure(_, _) | InstanceCallable::Continuation(_) => {
                panic!("a Drop dictionary cannot call a closure or a continuation")
            }
        }
    }

    pub(crate) async fn lower_tuple_drop(
        &mut self,
        mut block: Block,
        tuple: &Place,
        element_instances: &[Interned<Ty>],
        destination: Place,
    ) -> Block {
        for (index, element_instance) in element_instances.iter().enumerate().rev() {
            let field = self.project(tuple).tuple_field(FieldIndex::from_usize(index));
            block = self.lower_drop(block, field, element_instance, destination.clone()).await;
        }

        block
    }

    pub(crate) async fn lower_closure_drop(
        &mut self,
        mut block: Block,
        closure: &Place,
        captures: &[(CaptureID, Interned<Ty>)],
        destination: Place,
    ) -> Block {
        for (capture, capture_instance) in captures.iter().rev() {
            let capture = self.project(closure).environment_capture(*capture);
            block = self.lower_drop(block, capture, capture_instance, destination.clone()).await;
        }

        block
    }

    /// ```c
    ///     switch (frame.state) {
    ///     case NOT_STARTED: goto drop_upvars;
    ///     default:          goto drop_started;
    ///     }
    ///
    /// drop_upvars:
    ///     d1.drop(frame.param1);          // the last argument first
    ///     d0.drop(frame.param0);
    ///     goto done;
    ///
    /// drop_started:
    ///     frame_pointer = &frame;
    ///     coroutine_drop(frame_pointer);
    ///     goto done;
    ///
    /// done:                               // returned
    /// ```
    pub(crate) async fn lower_coroutine_drop_call(
        &mut self,
        block: Block,
        frame: &Place,
        coroutine: &MonoCoroutineInstance,
        upvars: &[Interned<Ty>],
        destination: Place,
    ) -> Block {
        let layout = self.resolver().frame_layout(coroutine).await;
        let mut switch = Switch::new(block, self.project(frame).coroutine_frame_state());
        let not_started = switch.add_new_block_to_case(self, FrameState::NotStarted.tag(&layout));
        let mut started = self.new_block();
        let done = self.new_block();
        switch.finish_or(self, started.label());

        let not_started = self
            .drop_not_started_upvars(not_started, frame, coroutine, upvars, destination.clone())
            .await;
        self.goto(not_started, done.label());

        // A frame that has started drops what it holds by itself.
        self.call_coroutine_drop(&mut started, frame, coroutine, destination).await;
        self.goto(started, done.label());

        done
    }

    /// ```c
    ///     frame_pointer = &frame;
    ///     coroutine_drop(frame_pointer);
    /// ```
    pub(super) async fn call_coroutine_drop(
        &mut self,
        block: &mut Block,
        frame: &Place,
        coroutine: &MonoCoroutineInstance,
        destination: Place,
    ) {
        let frame_type = MonoType::new_aggregate(
            AggregateType::CoroutineFrame(coroutine.clone()),
            self.engine(),
        );
        let frame_pointer = self.take_frame_address(block, frame.clone(), frame_type);

        let callee = MonoFunctionInstance::CoroutineDrop(coroutine.clone());
        let arguments = vec![frame_pointer.into()];
        self.lower_call_with_args(block, callee, arguments, Vec::new(), destination).await;
    }

    async fn drop_not_started_upvars(
        &mut self,
        mut block: Block,
        frame: &Place,
        coroutine: &MonoCoroutineInstance,
        upvars: &[Interned<Ty>],
        destination: Place,
    ) -> Block {
        match Upvars::of(coroutine, self.engine()).await {
            Upvars::Definition(parameters) => {
                assert_eq!(
                    parameters.len(),
                    upvars.len(),
                    "a coroutine of a definition has a `Drop` dictionary per parameter"
                );
                for (local, dictionary) in parameters.into_iter().zip(upvars).rev() {
                    let field = self.upvar_field(frame, local);
                    block = self.lower_drop(block, field, dictionary, destination.clone()).await;
                }
            }

            // The dictionaries are those of the closure and of the argument
            // tuple, whose captures and elements the frame holds as fields of
            // their own. The tuple is the last argument, so the parameters go
            // before the captures.
            Upvars::Closure { captures, parameters } => {
                let [closure, tuple] = upvars else {
                    panic!("`Def.call` takes the closure and a tuple of the arguments")
                };

                let InstanceCallable::TupleDrop(elements) =
                    self.resolver().resolve_drop_call(tuple).await
                else {
                    panic!("an argument tuple is dropped by the built-in tuple instance")
                };
                assert_eq!(
                    parameters.len(),
                    elements.len(),
                    "the argument tuple has an element per parameter of the closure"
                );
                for (local, dictionary) in parameters.into_iter().zip(&elements).rev() {
                    let field = self.upvar_field(frame, local);
                    block = self.lower_drop(block, field, dictionary, destination.clone()).await;
                }

                let InstanceCallable::ClosureDrop(capture_drops) =
                    self.resolver().resolve_drop_call(closure).await
                else {
                    panic!("a closure is dropped by the built-in closure instance")
                };
                assert!(
                    capture_drops.iter().map(|(capture, _)| *capture).eq(captures),
                    "the closure instance drops the captures that the frame holds"
                );
                for (capture, dictionary) in capture_drops.iter().rev() {
                    let field = self.upvar_field(frame, Local::Capture(*capture));
                    block = self.lower_drop(block, field, dictionary, destination.clone()).await;
                }
            }
        }

        block
    }
}
