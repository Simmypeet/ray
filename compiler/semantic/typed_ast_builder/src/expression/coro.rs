use qbice::storage::intern::Interned;
use rayc_lexical::tree::RelativeSpan;
use rayc_source_file::SourceElement;
use rayc_symbol::core_item::{CoreItem, get_core_item};
use rayc_syntax::expression::{Coro as CoroSyntax, Leaf, PostfixOperator};
use rayc_type::ty::{Mutability, Ty, TyKind, args::Args, lifetime::Lifetime};
use rayc_typed_ast::typed_expr::{TypedExprID, coro::Coro, errored::Errored};

use crate::{
    bind::Bind,
    diagnostic::{CoroOperandNotCall, Diagnostic, UnsupportedCoroCallee},
    expression::call::Invocation,
    tast_builder::TAstBuilder,
};

impl Bind<CoroSyntax> for TAstBuilder {
    async fn bind(&mut self, syn: CoroSyntax) -> TypedExprID {
        let span = syn.span();
        let Some(operand) = syn.operand() else {
            return self.push_error_expression(span);
        };

        let last_postfix = operand.postfixes().last();
        if last_postfix.is_none()
            && let Some(Leaf::DirectCall(call)) = operand.leaf()
        {
            return self.build_path_direct_call(&call, Invocation::Coroutine { span }).await;
        }

        if let Some(PostfixOperator::MethodCall(method_call)) = &last_postfix {
            let receiver_count = operand.postfixes().count() - 1;
            let receiver = Box::pin(self.bind_postfix_prefix(&operand, receiver_count)).await;
            let invocation = Invocation::Coroutine { span };
            return self.build_postfix_method_call(receiver, method_call, invocation).await;
        }

        let is_call = matches!(last_postfix, Some(PostfixOperator::Call(_)));
        self.reject_coro_operand(operand.span(), is_call, [], span)
    }
}

impl TAstBuilder {
    pub(super) fn reject_coro_operand(
        &mut self,
        operand_span: RelativeSpan,
        is_call: bool,
        children: impl IntoIterator<Item = TypedExprID>,
        span: RelativeSpan,
    ) -> TypedExprID {
        self.push_diagnostic(if is_call {
            Diagnostic::UnsupportedCoroCallee(UnsupportedCoroCallee::new(operand_span))
        } else {
            Diagnostic::CoroOperandNotCall(CoroOperandNotCall::new(operand_span))
        });

        let children = children.into_iter().map(Into::into).collect();
        let ty = Ty::new_error(TyKind::Star, self.engine());
        self.insert_expression(Errored::new(children), span, ty)
    }

    pub(super) async fn build_coro(
        &mut self,
        coroutine_ty: Interned<Ty>,
        arguments: Vec<TypedExprID>,
        span: RelativeSpan,
    ) -> TypedExprID {
        let storage_ty = Ty::new_reference(
            Ty::new_lifetime(Lifetime::Erased, self.engine()),
            coroutine_ty.clone(),
            Mutability::Mutable,
            self.engine(),
        );

        // A new coroutine is always resumed with the unit value.
        let continuation_id = self.engine().get_core_item(CoreItem::ContinuationStruct).await;
        let continuation_ty = Ty::new_struct(
            continuation_id,
            Args::new([Ty::new_unit(self.engine()), storage_ty], self.engine()),
            self.engine(),
        );

        self.insert_expression(Coro::new(coroutine_ty, arguments), span, continuation_ty)
    }
}
