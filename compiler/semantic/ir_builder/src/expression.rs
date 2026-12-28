use rayc_ir::{
    address::Address,
    ir_expr::{IRExpr, IRExprID, IRExprKind, load::Load},
};
use rayc_typed_ast::typed_expr::TypedExprID;

use crate::{builder::BodyBuilder, context::LoweringContext};

mod binary;
mod call;
mod closure;
mod coro;
mod deref;
mod errored;
mod field;
mod handle;
mod hole;
mod identifier;
mod if_else;
mod literal;
pub(crate) mod r#loop;
mod r#match;
mod r#move;
mod never_to_any;
mod panic;
mod paren;
mod ref_of;
mod r#return;
mod run_with;
mod statement_block;
mod struct_initialization;
mod tuple;
mod tuple_index;
mod typed_expr_id;
mod variant;
mod while_loop;

pub use typed_expr_id::TypedExprWithID;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum LoweredExpression {
    LValue(Address),
    RValue(IRExprID),
}

/// A trait for lowering typed expressions into IR expressions. Typically, this
/// is implemented for the [`BodyBuilder`] struct with [`TypedExprWithID`] as
/// the type parameter.
///
/// # L-Value vs R-Value Lowering Policy
///
/// Some expression nodes can be lowered into either an L-value or an R-value.
/// Those expressions must always be lowered into an L-value.
pub trait Lower<S> {
    #[allow(async_fn_in_trait)]
    async fn lower(&mut self, context: &LoweringContext<'_>, expression: S) -> LoweredExpression;
}

impl BodyBuilder<'_> {
    /// Lowers an expression into an R-Value. If the expression is an L-Value,
    /// the address will be loaded, generating an R-Value.
    pub async fn lower_rvalue_by_id(
        &mut self,
        context: &LoweringContext<'_>,
        expression_id: TypedExprID,
    ) -> IRExprID {
        let lowered = self.lower_by_id(context, expression_id).await;
        self.lowered_expression_to_rvalue(context, expression_id, lowered)
    }

    /// Lowers an expression into an L-Value. If the expression is an R-Value,
    /// an error address will be returned.
    pub async fn lower_lvalue_by_id(
        &mut self,
        context: &LoweringContext<'_>,
        expression_id: TypedExprID,
    ) -> Address {
        match self.lower_by_id(context, expression_id).await {
            LoweredExpression::LValue(address) => address,
            LoweredExpression::RValue(_) => self.error_address(),
        }
    }

    async fn lower_to_address_or_temporary2(
        &mut self,
        context: &LoweringContext<'_>,
        expression_id: TypedExprID,
    ) -> Address {
        let lowered = self.lower_by_id(context, expression_id).await;
        self.lower_to_address_or_temporary(context, expression_id, lowered)
    }

    /// Lowers an expression into an address. If the expression is an R-Value,
    /// a temporary will be created to store the value, and the address of the
    /// temporary will be returned.
    pub(crate) fn lower_to_address_or_temporary(
        &mut self,
        context: &LoweringContext<'_>,
        expression_id: TypedExprID,
        lowered: LoweredExpression,
    ) -> Address {
        match lowered {
            LoweredExpression::LValue(address) => address,
            LoweredExpression::RValue(value) => {
                // A computed operand needs storage before a projection can
                // extend its address.
                let typed_expression = context.expression(expression_id);
                let temporary =
                    self.create_temporary(typed_expression.ty().clone(), typed_expression.span());
                let address = self.variable_address(temporary);
                self.emit_store(address.clone(), value, typed_expression.span());
                address
            }
        }
    }

    pub(crate) fn lowered_expression_to_rvalue(
        &mut self,
        context: &LoweringContext<'_>,
        expression_id: TypedExprID,
        lowered: LoweredExpression,
    ) -> IRExprID {
        match lowered {
            LoweredExpression::LValue(address) => {
                let typed_expression = context.expression(expression_id);
                self.emit_expression(IRExpr::new(
                    IRExprKind::Load(Load::new(address)),
                    typed_expression.span(),
                    typed_expression.ty().clone(),
                ))
            }
            LoweredExpression::RValue(value) => value,
        }
    }
}
