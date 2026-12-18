use qbice::storage::intern::Interned;
use rayc_lexical::tree::{OffsetMode, ROOT_BRANCH_ID, RelativeLocation, RelativeSpan};
use rayc_qbice::create_minimal_engine;
use rayc_source_file::GlobalSourceID;
use rayc_symbol::GlobalSymbolID;
use rayc_type::ty::{Integer, Primitive, Ty};

use super::{IRFunctionID, IRFunctionMap};
use crate::{
    cfg::{BlockID, ControlFlowEdgeKind, Jump, Terminator},
    ir_expr::{IRExpr, IRExprID},
};

/// Builds the root function of an [`IRFunctionMap`].
struct FunctionBuilder {
    functions: IRFunctionMap,
    function_id: IRFunctionID,
    ty: Interned<Ty>,
}

impl FunctionBuilder {
    async fn new() -> Self {
        let engine = create_minimal_engine().await;
        let ty = Ty::new_primitive(Primitive::Integer(Integer::Int32), &engine);
        let functions = IRFunctionMap::new(GlobalSymbolID::default(), test_span());
        let function_id = functions.root_id();
        Self { functions, function_id, ty }
    }

    fn entry(&self) -> BlockID { self.functions.entry_block(self.function_id) }

    fn block(&mut self) -> BlockID { self.functions.create_block(self.function_id) }

    /// Defines `expression` at the end of `block_id`.
    fn define(&mut self, block_id: BlockID, expression: IRExpr) -> IRExprID {
        let expression = self.functions.insert_expression(self.function_id, expression);
        self.functions.push_expression(self.function_id, block_id, expression);
        expression
    }

    /// Defines a value with no operands at the end of `block_id`.
    fn value(&mut self, block_id: BlockID) -> IRExprID {
        self.define(block_id, IRExpr::new_error(test_span(), self.ty.clone()))
    }

    /// Adds a parameter to `block_id`.
    fn param(&mut self, block_id: BlockID) -> IRExprID {
        self.functions.push_block_param(self.function_id, block_id, test_span(), self.ty.clone())
    }

    fn terminator(&self, block_id: BlockID) -> &Terminator {
        self.functions.block_terminator(self.function_id, block_id).unwrap()
    }

    fn terminate(&mut self, block_id: BlockID, terminator: Terminator) {
        self.functions.set_terminator(self.function_id, block_id, terminator);
    }

    /// Splits the edge of kind `kind` leaving `source`.
    fn split(&mut self, source: BlockID, kind: ControlFlowEdgeKind) -> BlockID {
        let edge = self
            .functions
            .get_function(self.function_id)
            .cfg
            .outgoing_edges(source)
            .find(|edge| edge.kind() == kind)
            .unwrap();
        self.functions.split_edge(self.function_id, edge)
    }
}

fn test_span() -> RelativeSpan {
    RelativeSpan {
        start: RelativeLocation { offset: 0, mode: OffsetMode::Start, relative_to: ROOT_BRANCH_ID },
        end: RelativeLocation { offset: 1, mode: OffsetMode::End, relative_to: ROOT_BRANCH_ID },
        source_id: GlobalSourceID::default(),
    }
}

// input: split the edge entry -> merge
// premise: entry: x = ..; jump merge(x)
//          merge(p): return p
// output: entry: jump split(); split: jump merge(x)
#[tokio::test]
async fn split_edge_moves_the_jump_argument_to_the_new_block() {
    let mut builder = FunctionBuilder::new().await;
    let entry = builder.entry();
    let merge = builder.block();

    let param = builder.param(merge);
    let x = builder.value(entry);
    builder.terminate(entry, Terminator::Jump(Jump::with_argument(merge, x)));
    builder.terminate(merge, Terminator::Return(Some(param)));

    let split = builder.split(entry, ControlFlowEdgeKind::Jump);

    assert_eq!(builder.terminator(entry), &Terminator::Jump(Jump::new(split)));
    assert_eq!(builder.terminator(split), &Terminator::Jump(Jump::with_argument(merge, x)));
}
