use qbice::storage::intern::Interned;
use rayc_lexical::tree::RelativeSpan;
use rayc_source_file::SourceElement;
use rayc_symbol::core_item::{CoreItem, get_core_item};
use rayc_syntax::expression::Handle as HandleSyntax;
use rayc_type::ty::{Ty, TyKind, args::Args};
use rayc_typed_ast::typed_expr::{
    TypedExprID,
    errored::{Errored, ErroredChild},
    handle::Handle,
};

use crate::tast_builder::{Position, TAstBuilder};

mod clause;
mod operand;

impl TAstBuilder {
    pub(crate) async fn bind_handle(
        &mut self,
        syn: HandleSyntax,
        position: Position,
    ) -> TypedExprID {
        let span = syn.span();
        let Some(operand) = syn.operand() else {
            return self.push_error_expression(span);
        };

        let coroutine_ty = self.new_type_inference();
        let resumed = self.bind_resumed_coroutine(&operand, &coroutine_ty, span).await;

        // The clauses are bound even for a rejected operand, to report their
        // errors too.
        let return_ty = resumed
            .as_ref()
            .map_or_else(|_| self.new_type_inference(), |coroutine| coroutine.return_ty.clone());
        let clauses = self.bind_clauses(&syn, &coroutine_ty, &return_ty, position).await;

        let coroutine = match resumed {
            Ok(coroutine) => coroutine,
            Err(errored) => {
                let children = std::iter::once(ErroredChild::from(errored))
                    .chain(clauses.into_errored_children());
                return self.push_handle_error(span, children);
            }
        };

        // The handled labels are taken out of the coroutine's effect at once.
        let forwarded_effect =
            self.forward_unhandled_effects(coroutine.effect, clauses.handled_labels, span);
        let handle = Handle::new(
            coroutine.continuation,
            coroutine.value,
            coroutine.instance,
            clauses.handled_effects,
            clauses.return_clause,
            forwarded_effect,
        );
        let ty = self.type_handle(&handle, &coroutine.return_ty, span).await;
        self.insert_handle_and_forward_effect_to_ambient(handle, span, ty)
    }

    async fn type_handle(
        &mut self,
        handle: &Handle,
        coroutine_return_ty: &Interned<Ty>,
        span: RelativeSpan,
    ) -> Interned<Ty> {
        let mut converging = Vec::new();
        for arm in handle.arms() {
            if let Some(arm_ty) = self.converging_type(arm).await {
                converging.push((arm_ty, self.span_of_expression(arm)));
            }
        }
        if handle.return_clause().is_none() {
            converging.push((coroutine_return_ty.clone(), span));
        }

        // control never leaves a `handle` with no converging path
        if converging.is_empty() {
            return Ty::new_never(self.engine());
        }

        let ty = self.new_type_inference();
        for (actual_ty, span) in converging {
            self.push_handle_clause_constraint(&actual_ty, &ty, span).await;
        }

        ty
    }

    fn insert_handle_and_forward_effect_to_ambient(
        &mut self,
        handle: Handle,
        span: RelativeSpan,
        ty: Interned<Ty>,
    ) -> TypedExprID {
        let forwarded_effect = handle.forwarded_effect().clone();
        let expression = self.insert_expression(handle, span, ty);

        self.push_effect_introduction(expression, &forwarded_effect);

        expression
    }

    /// `core.Continuation[resume_ty, coroutine_ty]`.
    async fn continuation_type(
        &self,
        resume_ty: &Interned<Ty>,
        coroutine_ty: &Interned<Ty>,
    ) -> Interned<Ty> {
        let continuation_id = self.engine().get_core_item(CoreItem::ContinuationStruct).await;
        Ty::new_struct(
            continuation_id,
            Args::new([resume_ty.clone(), coroutine_ty.clone()], self.engine()),
            self.engine(),
        )
    }

    fn push_handle_error(
        &mut self,
        span: RelativeSpan,
        children: impl IntoIterator<Item = ErroredChild>,
    ) -> TypedExprID {
        let children = children.into_iter().collect();
        let ty = Ty::new_error(TyKind::Star, self.engine());
        self.insert_expression(Errored::new(children), span, ty)
    }
}
