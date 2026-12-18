use qbice::storage::intern::Interned;
use rayc_coroutine_frame_layout::savable::Savable;
use rayc_ir::{
    address::Local,
    cfg::{AddressDrop, EnumDrop, ExprDiscard, PayloadDrop},
    ir_closure::CaptureID,
};
use rayc_mono_ir::{
    MonoCoroutineInstance, MonoFunctionInstance,
    cfg::{Switch, Terminator},
    layout::{TagType, VariantIndex, coroutine::FrameState},
    operand::Operand,
    place::{FieldIndex, Place},
    rvalue::Rvalue,
    ty::{AggregateType, MonoType},
};
use rayc_type::ty::Ty;

use super::coro::Upvars;
use crate::{context::Context, emitter::Emitter, resolver::InstanceCallable};

impl Emitter<'_> {
    pub(super) async fn lower_expr_discard(&mut self, discard: &ExprDiscard, ctx: &Context<'_>) {
        let destination = self.new_unit_place();

        let value = ctx.expression_place(discard.expression());
        self.lower_drop(value, discard.drop_instance(), destination).await;
        self.free_frame_box(Savable::Expression(discard.expression()), ctx);
    }

    pub(super) async fn lower_address_drop(&mut self, drop: &AddressDrop, ctx: &Context<'_>) {
        let destination = self.new_unit_place();

        let value = self.lower_address(drop.address(), ctx).await;
        self.lower_drop(value, drop.drop_instance(), destination).await;

        match drop.address().whole_local() {
            Some(local) => self.free_frame_box(Savable::Local(local), ctx),
            None => assert!(
                drop.address()
                    .direct_local()
                    .is_none_or(|local| ctx.frame_box(Savable::Local(local)).is_none()),
                "a boxed local holds a frame, which is only dropped whole"
            ),
        }
    }

    /// Runs the drops of the arm of the variant the enum holds.
    ///
    /// ```c
    ///     d = discriminant(e);
    ///     switch (d) { case 0: goto arm_0; ...; default: goto after; }
    /// arm_0:
    ///     drop(e.variant0...);
    ///     goto after;
    /// after:
    /// ```
    pub(super) async fn lower_enum_drop(&mut self, drop: &EnumDrop, ctx: &Context<'_>) {
        let engine = self.engine();
        let (first_variant, _) = drop.arms().next().expect("an enum drop has an arm");
        let discriminant_type = TagType::of_variant_enum(first_variant, engine).await;
        let enum_place = self.lower_address(drop.address(), ctx).await;
        let discriminant = self.new_temporary_place(engine.intern(discriminant_type.mono_type()));
        self.assign(discriminant.clone(), Rvalue::Discriminant(enum_place));

        let switch_block = self.selected_block();
        let after = self.create_block();
        let mut targets = Vec::with_capacity(drop.arms().len());
        for (variant_id, drops) in drop.arms() {
            let arm = self.create_block();
            self.select_block(arm);
            for drop in drops {
                match drop {
                    PayloadDrop::Address(drop) => self.lower_address_drop(drop, ctx).await,
                    PayloadDrop::Enum(drop) => Box::pin(self.lower_enum_drop(drop, ctx)).await,
                }
            }
            self.set_terminator(Terminator::Goto(after));

            let index = VariantIndex::of_variant(variant_id, engine).await;
            targets.push((discriminant_type.constant(u64::from(index.index())), arm));
        }

        self.select_block(switch_block);
        let discriminant = Operand::Copy(discriminant);
        self.set_terminator(Terminator::Switch(Switch::new(discriminant, targets, after)));
        self.select_block(after);
    }
}

impl Emitter<'_> {
    pub(crate) async fn lower_drop(
        &mut self,
        value: Place,
        dictionary: &Interned<Ty>,
        destination: Place,
    ) {
        match self.resolver().resolve_drop_call(dictionary).await {
            InstanceCallable::Definition(callee) => {
                let arguments = vec![Operand::Copy(value)];
                self.lower_call_with_args(callee.into(), arguments, Vec::new(), destination).await;
            }
            InstanceCallable::TupleDrop(element_instances) => {
                Box::pin(self.lower_tuple_drop(&value, &element_instances, destination)).await;
            }
            InstanceCallable::ClosureDrop(captures) => {
                Box::pin(self.lower_closure_drop(&value, &captures, destination)).await;
            }
            InstanceCallable::NominalDrop(instance) => {
                self.lower_nominal_drop_call(instance, vec![Operand::Copy(value)], destination);
            }
            InstanceCallable::CoroutineDrop { coroutine, upvars } => {
                Box::pin(self.lower_coroutine_drop_call(&value, &coroutine, &upvars, destination))
                    .await;
            }
            InstanceCallable::NoOp => {}
            InstanceCallable::Closure(_, _) | InstanceCallable::Continuation(_) => {
                panic!("a Drop dictionary cannot call a closure or a continuation")
            }
        }
    }

    pub(crate) async fn lower_tuple_drop(
        &mut self,
        tuple: &Place,
        element_instances: &[Interned<Ty>],
        destination: Place,
    ) {
        for (index, element_instance) in element_instances.iter().enumerate().rev() {
            let field = self.project(tuple).tuple_field(FieldIndex::from_usize(index));
            self.lower_drop(field, element_instance, destination.clone()).await;
        }
    }

    pub(crate) async fn lower_closure_drop(
        &mut self,
        closure: &Place,
        captures: &[(CaptureID, Interned<Ty>)],
        destination: Place,
    ) {
        for (capture, capture_instance) in captures.iter().rev() {
            let capture = self.project(closure).environment_capture(*capture);
            self.lower_drop(capture, capture_instance, destination.clone()).await;
        }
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
    /// done:                               // left selected
    /// ```
    pub(crate) async fn lower_coroutine_drop_call(
        &mut self,
        frame: &Place,
        coroutine: &MonoCoroutineInstance,
        upvars: &[Interned<Ty>],
        destination: Place,
    ) {
        let layout = self.resolver().frame_layout(coroutine).await;
        let state = Operand::Copy(self.project(frame).coroutine_frame_state());
        let not_started = FrameState::NotStarted.tag(&layout);

        let drop_upvars = self.create_block();
        let drop_started = self.create_block();
        let done = self.create_block();
        let targets = vec![(not_started, drop_upvars)];
        self.set_terminator(Terminator::Switch(Switch::new(state, targets, drop_started)));

        self.select_block(drop_upvars);
        self.drop_not_started_upvars(frame, coroutine, upvars, destination.clone()).await;
        self.set_terminator(Terminator::Goto(done));

        // A frame that has started drops what it holds by itself.
        self.select_block(drop_started);
        self.call_coroutine_drop(frame, coroutine, destination).await;
        self.set_terminator(Terminator::Goto(done));

        self.select_block(done);
    }

    /// ```c
    ///     frame_pointer = &frame;
    ///     coroutine_drop(frame_pointer);
    /// ```
    pub(super) async fn call_coroutine_drop(
        &mut self,
        frame: &Place,
        coroutine: &MonoCoroutineInstance,
        destination: Place,
    ) {
        let frame_type = MonoType::new_aggregate(
            AggregateType::CoroutineFrame(coroutine.clone()),
            self.engine(),
        );
        let frame_pointer = self.take_frame_address(frame.clone(), frame_type);

        let callee = MonoFunctionInstance::CoroutineDrop(coroutine.clone());
        let arguments = vec![Operand::Copy(frame_pointer)];
        self.lower_call_with_args(callee, arguments, Vec::new(), destination).await;
    }

    async fn drop_not_started_upvars(
        &mut self,
        frame: &Place,
        coroutine: &MonoCoroutineInstance,
        upvars: &[Interned<Ty>],
        destination: Place,
    ) {
        match Upvars::of(coroutine, self.engine()).await {
            Upvars::Definition(parameters) => {
                assert_eq!(
                    parameters.len(),
                    upvars.len(),
                    "a coroutine of a definition has a `Drop` dictionary per parameter"
                );
                for (local, dictionary) in parameters.into_iter().zip(upvars).rev() {
                    let field = self.upvar_field(frame, local);
                    self.lower_drop(field, dictionary, destination.clone()).await;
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
                    self.lower_drop(field, dictionary, destination.clone()).await;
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
                    self.lower_drop(field, dictionary, destination.clone()).await;
                }
            }
        }
    }
}
