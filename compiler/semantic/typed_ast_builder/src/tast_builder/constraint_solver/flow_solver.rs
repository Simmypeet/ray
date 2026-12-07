use rayc_arena::Arena;
use rayc_hash::{FxHashMap, FxHashSet};
use rayc_type::ty::{
    effect_row::{EntryView, ErasedLabel},
    inference::Inference,
};

use crate::tast_builder::constraint_solver::flow_solver::row::{FlowingRow, MutableRow};

mod flow;
mod row;

struct LowStore {
    lows: FxHashMap<Inference, MutableRow>,
}

struct Flow {
    lesser: FlowingRow,
    greater: FlowingRow,

    handles: Vec<ErasedLabel>,

    not_allowed: FxHashSet<EntryView<'static>>,
    settled: FxHashSet<EntryView<'static>>,
}

pub(super) struct FlowSolver {
    flows: Arena<Flow>,
    store: LowStore,
}
