//! The operand of a `handle`: the coroutine it resumes, and the value it
//! resumes it with.

use qbice::storage::intern::Interned;
use rayc_lexical::tree::RelativeSpan;
use rayc_source_file::SourceElement;
use rayc_symbol::core_item::{CoreItem, get_core_item};
use rayc_syntax::expression::{Leaf, Postfix, PostfixOperator};
use rayc_type::{
    trait_ref::TraitRef,
    ty::{Ty, args::Args},
};
use rayc_typed_ast::typed_expr::{TypedExprID, tuple::Tuple};

use crate::{
    bind::Bind,
    diagnostic::{
        Diagnostic, HandleOperandNotCall, HandleOperandNotContinuation, MismatchedResumeValueCount,
    },
    tast_builder::TAstBuilder,
};

/// The call that a `handle` resumes: `continuation(arguments)`.
struct ResumedCall {
    continuation: TypedExprID,
    arguments: Vec<TypedExprID>,

    /// The arguments of the call, parentheses included. For a `coro`
    /// operand, which has none, it is the operand.
    arguments_span: RelativeSpan,
}

/// The coroutine that a `handle` resumes, as its continuation tells it.
pub(super) struct ResumedCoroutine {
    pub(super) continuation: TypedExprID,

    /// The value the coroutine is resumed with, coerced to what the
    /// continuation waits for.
    pub(super) value: TypedExprID,

    /// The `Coroutine` dictionary of the coroutine behind the continuation.
    pub(super) instance: Interned<Ty>,

    /// The type the coroutine completes with.
    pub(super) return_ty: Interned<Ty>,

    /// The effects the coroutine performs.
    pub(super) effect: Interned<Ty>,
}

impl TAstBuilder {
    pub(super) async fn bind_resumed_coroutine(
        &mut self,
        operand: &Postfix,
        coroutine_ty: &Interned<Ty>,
        span: RelativeSpan,
    ) -> Result<ResumedCoroutine, TypedExprID> {
        let (continuation, value) = self.bind_resume_operands(operand, span).await?;
        Ok(self.type_resumed_coroutine(continuation, value, coroutine_ty).await)
    }

    async fn bind_resume_operands(
        &mut self,
        operand: &Postfix,
        span: RelativeSpan,
    ) -> Result<(TypedExprID, TypedExprID), TypedExprID> {
        let Some(call) = self.bind_resumed_call(operand).await else {
            return Err(self.push_handle_error(span, []));
        };
        let ResumedCall { continuation, arguments, arguments_span } = call;

        let value = match arguments.as_slice() {
            &[value] => value,

            // `continuation()` resumes with `()`, which is also what a
            // coroutine that was not started yet waits for.
            [] => {
                let unit = Ty::new_unit(self.engine());
                self.insert_expression(Tuple::new(Vec::new()), arguments_span, unit)
            }

            _ => {
                self.push_diagnostic(Diagnostic::MismatchedResumeValueCount(
                    MismatchedResumeValueCount::new(arguments.len(), arguments_span),
                ));
                self.push_error_expression_with_expression_children(arguments_span, arguments)
            }
        };

        if !self.may_be_continuation(continuation).await {
            return Err(self.push_handle_error(span, [continuation.into(), value.into()]));
        }

        Ok((continuation, value))
    }

    async fn type_resumed_coroutine(
        &mut self,
        continuation: TypedExprID,
        value: TypedExprID,
        coroutine_ty: &Interned<Ty>,
    ) -> ResumedCoroutine {
        let resume_ty = self.new_type_inference();
        let continuation_ty = self.continuation_type(&resume_ty, coroutine_ty).await;
        self.push_handle_continuation_constraint(&continuation_ty, continuation).await;

        let value = self.coerce(value, &resume_ty).await;
        self.push_handle_resume_value_constraint(&resume_ty, value).await;

        let coroutine_trait = self.engine().get_core_item(CoreItem::CoroutineTrait).await;
        let trait_ref =
            TraitRef::new(coroutine_trait, Args::new([coroutine_ty.clone()], self.engine()));
        let instance =
            self.infer_trait_instance(&trait_ref, self.span_of_expression(continuation)).await;

        let return_ty = self.coroutine_associated(CoreItem::CoroutineReturn, &instance).await;
        let effect = self.coroutine_associated(CoreItem::CoroutineEffect, &instance).await;

        ResumedCoroutine { continuation, value, instance, return_ty, effect }
    }

    async fn may_be_continuation(&mut self, expression: TypedExprID) -> bool {
        let ty = self.force_latest_head(&self.type_of_expression(expression)).await;
        let continuation_id = self.engine().get_core_item(CoreItem::ContinuationStruct).await;

        if ty.as_inference().is_some() // can still turn out to be a continuation
            || ty.as_struct_view().is_some_and(|view| view.symbol_id() == continuation_id)
        {
            return true;
        }

        if !ty.contains_error() {
            self.push_diagnostic(Diagnostic::HandleOperandNotContinuation(
                HandleOperandNotContinuation::new(ty, self.span_of_expression(expression)),
            ));
        }
        false
    }

    async fn coroutine_associated(
        &self,
        member: CoreItem,
        coroutine_instance: &Interned<Ty>,
    ) -> Interned<Ty> {
        let member = self.engine().get_core_item(member).await;
        Ty::new_instance_associated(member, coroutine_instance.clone(), [], self.engine()).await
    }

    async fn bind_resumed_call(&mut self, operand: &Postfix) -> Option<ResumedCall> {
        // NOTE: This function is a bit of a hack. It heavily relies on
        // inspecting the syntax structure of the operand to be in a certain
        // form. For instance,  `handle coro call(): ...` would work but
        // `handle (coro call()): ...` would not. Let's discuss about how we
        // could improve this, you don't have to direcly apply this suggestionn
        // yet. Also, the modification to the postfix binding that takes an
        // additional parameter to determine how many postfix operators to bind
        // is a bit of a hack too.
        let operator_count = operand.postfixes().count();

        // `coro call()` starts the coroutine it creates.
        if operator_count == 0
            && let Some(Leaf::Coro(coro)) = operand.leaf()
        {
            let continuation = Box::pin(self.bind(coro)).await;
            return Some(ResumedCall {
                continuation,
                arguments: Vec::new(),
                arguments_span: operand.span(),
            });
        }

        // `callee(arguments)` with any callee other than a bare name: the
        // last postfix operator is the call.
        if let Some(PostfixOperator::Call(call)) = operand.postfixes().last() {
            let continuation = self.bind_postfix_prefix(operand, operator_count - 1).await;
            let arguments = self.bind_call_arguments(&call).await;
            return Some(ResumedCall { continuation, arguments, arguments_span: call.span() });
        }

        // `name(arguments)` is parsed as the call of a path. A continuation
        // is a value, so only a path rooted at a local can name one: `k` or
        // `state.k`.
        if operator_count == 0
            && let Some(Leaf::DirectCall(direct_call)) = operand.leaf()
            && let Some(path) = direct_call.path()
            && let Some(call) = direct_call.call()
            && let Some(continuation) = self.bind_local_path(&path).await
        {
            let arguments = self.bind_call_arguments(&call).await;
            return Some(ResumedCall { continuation, arguments, arguments_span: call.span() });
        }

        // Anything else resumes nothing. The operand is not bound: binding a
        // call would introduce its effect, which the `handle` never performs.
        self.push_diagnostic(Diagnostic::HandleOperandNotCall(HandleOperandNotCall::new(
            operand.span(),
        )));

        None
    }
}
