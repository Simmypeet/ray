use qbice::storage::intern::Interned;
use rayc_ir::{
    cfg::Invocation,
    ir_expr::{
        IRExprID, IRExprKind,
        binary::{Binary as IRBinary, BinaryOp as IRBinaryOperator},
        literal::Literal,
        struct_initialization::StructInitialization,
        tuple::Tuple,
        variant::Variant,
    },
};
use rayc_mono_ir::{
    operand::Constant,
    place::{Place, Projection},
    rvalue::{AddressOf, Binary, BinaryOperator, Rvalue},
    ty::MonoType,
};

use crate::{
    context::Context,
    emitter::{Block, Emitter},
};

impl Emitter<'_> {
    /// Continues in a new block after a typed hole, which ends the block.
    pub(super) async fn lower_expression(
        &mut self,
        mut block: Block,
        expression_id: IRExprID,
        ctx: &Context<'_>,
    ) -> Block {
        let destination = ctx.expression_place(expression_id);

        match ctx.source_expression(expression_id).kind() {
            IRExprKind::Error => {
                panic!("compiler-internal invariant violation: error expression reached MonoIR")
            }
            IRExprKind::Unreachable => {
                unreachable!("an unreachable expression is only emitted into a dead block")
            }
            IRExprKind::Hole(hole) => {
                let message = format!("reached typed hole `?{}`", &**hole.name());
                let message = self.engine().intern_unsized(message);
                self.panic(block, Some(message));

                return self.new_block();
            }
            IRExprKind::Literal(literal) => {
                let constant = lower_literal(literal, ctx.expression_type(expression_id));
                self.store(&mut block, destination, constant);
            }
            IRExprKind::RefOf(reference) => {
                let ty = ctx.expression_type(expression_id).assert_as_pointer();
                let address = self.lower_address(reference.address(), ctx).await;
                let value = Rvalue::AddressOf(AddressOf::new(address, ty.mutability()));
                self.assign(&mut block, destination, value);
            }
            IRExprKind::Load(load) => {
                let source = self.lower_address(load.address(), ctx).await;
                self.store(&mut block, destination, source);
            }
            IRExprKind::BlockParam => {}
            IRExprKind::Binary(binary) => self.lower_binary(&mut block, binary, destination, ctx),
            IRExprKind::Tuple(tuple) => self.lower_tuple(&mut block, tuple, expression_id, ctx),
            IRExprKind::StructInitialization(st) => {
                self.lower_struct(&mut block, st, expression_id, ctx).await;
            }
            IRExprKind::Variant(variant) => {
                self.lower_variant(&mut block, *variant, expression_id, ctx).await;
            }
            IRExprKind::Closure(closure) => {
                self.lower_closure(&mut block, closure, expression_id, ctx).await;
            }
            IRExprKind::Coroutine(coroutine) => {
                self.lower_coro(&mut block, coroutine, expression_id, ctx).await;
            }
        }

        block
    }

    /// Lowers `invocation` in direct form, where it returns its value into
    /// `result`.
    pub(super) async fn lower_invocation(
        &mut self,
        mut block: Block,
        invocation: &Invocation,
        result: IRExprID,
        ctx: &Context<'_>,
    ) -> Block {
        match invocation {
            Invocation::Call(call) => {
                self.lower_call_in_callback_style(block, call, result, ctx).await
            }
            Invocation::Perform(perform) => {
                self.lower_callback_perform(&mut block, perform, result, ctx).await;
                block
            }
            Invocation::RunWith(run_with) => {
                self.lower_callback_run_with(block, run_with, result, ctx).await
            }
        }
    }

    fn lower_binary(
        &mut self,
        block: &mut Block,
        binary: &IRBinary,
        destination: Place,
        ctx: &Context<'_>,
    ) {
        let value = Binary::new(
            ctx.expression_operand(binary.left()),
            lower_binary_operator(binary.operator()),
            ctx.expression_operand(binary.right()),
        );
        self.assign(block, destination, Rvalue::Binary(value));
    }

    async fn lower_struct(
        &mut self,
        block: &mut Block,
        st: &StructInitialization,
        expression_id: IRExprID,
        ctx: &Context<'_>,
    ) {
        let ty = ctx.expression_type(expression_id).assert_as_struct();
        let layout = self.resolver().struct_layout(ty).await;

        assert_eq!(layout.fields().len(), st.initializers().len());

        let destination = ctx.expression_place(expression_id);
        self.initialize_aggregate(
            block,
            &destination,
            st.initializers().iter().map(|(field_id, field)| {
                (Projection::StructFieldIndex(*field_id), ctx.expression_operand(*field))
            }),
        );
    }

    /// Writes the payload of the variant, if it has one, then selects the
    /// variant, which may store the discriminant in the payload's bytes.
    async fn lower_variant(
        &mut self,
        block: &mut Block,
        variant: Variant,
        expression_id: IRExprID,
        ctx: &Context<'_>,
    ) {
        let ty = ctx.expression_type(expression_id).assert_as_enum();
        let layout = self.resolver().enum_layout(ty).await;
        let index = layout.variant_index(variant.variant_id());
        let destination = ctx.expression_place(expression_id);

        if let Some(payload) = variant.payload() {
            let payload_place = self.project(&destination).variant_payload(index);
            self.store(block, payload_place, ctx.expression_operand(payload));
        }
        self.set_discriminant(block, destination, index);
    }

    fn lower_tuple(
        &mut self,
        block: &mut Block,
        tuple: &Tuple,
        expression_id: IRExprID,
        ctx: &Context<'_>,
    ) {
        let destination = ctx.expression_place(expression_id);

        self.initialize_tuple(
            block,
            &destination,
            tuple.elements().iter().map(|element| ctx.expression_operand(*element)),
        );
    }
}

const fn lower_binary_operator(operator: IRBinaryOperator) -> BinaryOperator {
    match operator {
        IRBinaryOperator::Equal => BinaryOperator::Equal,
        IRBinaryOperator::NotEqual => BinaryOperator::NotEqual,
        IRBinaryOperator::Less => BinaryOperator::Less,
        IRBinaryOperator::LessEqual => BinaryOperator::LessEqual,
        IRBinaryOperator::Greater => BinaryOperator::Greater,
        IRBinaryOperator::GreaterEqual => BinaryOperator::GreaterEqual,
        IRBinaryOperator::Plus => BinaryOperator::Add,
        IRBinaryOperator::Minus => BinaryOperator::Subtract,
        IRBinaryOperator::Multiply => BinaryOperator::Multiply,
        IRBinaryOperator::Divide => BinaryOperator::Divide,
    }
}

#[allow(clippy::cast_precision_loss)]
fn lower_literal(literal: &Literal, ty: &Interned<MonoType>) -> Constant {
    match literal {
        Literal::Numeric(value) => match &**ty {
            MonoType::Int8 => Constant::Int8(fit(*value)),
            MonoType::Int16 => Constant::Int16(fit(*value)),
            MonoType::Int32 => Constant::Int32(fit(*value)),
            MonoType::Int64 => Constant::Int64(fit(*value)),
            MonoType::Isize => Constant::Isize(fit(*value)),
            MonoType::Uint8 => Constant::Uint8(fit(*value)),
            MonoType::Uint16 => Constant::Uint16(fit(*value)),
            MonoType::Uint32 => Constant::Uint32(fit(*value)),
            MonoType::Uint64 => Constant::Uint64(fit(*value)),
            MonoType::Usize => Constant::Usize(fit(*value)),
            MonoType::Float32 => Constant::new_float32(*value as f32),
            MonoType::CInt => Constant::CInt(fit(*value)),
            MonoType::Bool
            | MonoType::CStr
            | MonoType::OpaquePointer(_)
            | MonoType::Pointer(_)
            | MonoType::Aggregate(_)
            | MonoType::FunctionPointer(_) => {
                panic!("numeric literal has a non-numeric MonoIR type")
            }
        },
        Literal::Bool(value) => Constant::Bool(*value),
        Literal::String(value) => Constant::CStr(value.clone()),
    }
}

/// Converts a numeric literal to the representation of its type. The typed AST
/// builder rejects every literal that does not fit in its type.
fn fit<T: TryFrom<u128>>(value: u128) -> T {
    T::try_from(value)
        .unwrap_or_else(|_| panic!("numeric literal `{value}` should fit in its type"))
}
