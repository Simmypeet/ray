#![feature(coroutines, iter_from_coroutine)]

pub mod address;
pub mod borrowed_locals;
pub mod cfg;
pub mod dataflow;
pub mod ir_closure;
pub mod ir_expr;
pub mod ir_function;
pub mod ir_operation_handler;
pub mod ir_variable;
pub mod liveness;
pub mod scope;
pub mod suspension_point;
pub mod visit;

use qbice::{Decode, Encode, Query, StableHash, storage::intern::Interned};
use rayc_symbol::GlobalSymbolID;

use crate::ir_function::IRFunctionMap;

/// Retrieves the completed control-flow IR functions for a source function
/// definition.
///
/// This IR still carries its lifetimes, which only the borrow checker reads.
/// Nothing erases them here: a later consumer, like the lowering to `MonoIR`,
/// erases the lifetimes of the types it takes out of the IR.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode, Query,
)]
#[value(Interned<IRFunctionMap>)]
#[extend(by_val, name = get_ir)]
pub struct Key {
    pub def_id: GlobalSymbolID,
}
