use rayc_ir::address::{Address, AddressRoot, Projection as IRProjection};
use rayc_mono_ir::{
    layout::VariantIndex,
    place::{FieldIndex, Place},
};

use crate::{context::Context, emitter::Emitter};

impl Emitter<'_> {
    pub(super) async fn lower_address(&self, address: &Address, ctx: &Context<'_>) -> Place {
        let mut place = match address.root() {
            AddressRoot::Error => {
                panic!("compiler-internal invariant violation: error address reached MonoIR")
            }
            AddressRoot::Variable(variable) => ctx.variable_place(variable),
            AddressRoot::Parameter(parameter) => ctx.parameter_place(parameter),
            AddressRoot::ClosureParameter(parameter) => ctx.closure_parameter_place(parameter),
            AddressRoot::OperationHandlerParameter(parameter) => {
                ctx.operation_parameter_place(parameter)
            }
            AddressRoot::Capture(capture) => ctx.capture_place(capture),
        };
        for projection in address.projections() {
            let projector = self.project(&place);
            place = match projection {
                IRProjection::Tuple(index) => projector.tuple_field(FieldIndex::from_usize(*index)),
                IRProjection::Field(id) => projector.struct_field(*id),
                IRProjection::VariantPayload(variant_id) => projector
                    .variant_payload(VariantIndex::of_variant(*variant_id, self.engine()).await),
                // References and raw pointers have the same representation.
                IRProjection::Deref | IRProjection::RawDeref => projector.dereference(),
            };
        }
        place
    }
}
