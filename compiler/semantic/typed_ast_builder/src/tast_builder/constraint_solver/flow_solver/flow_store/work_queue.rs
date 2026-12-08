use std::collections::VecDeque;

use rayc_arena::ID;
use rayc_hash::FxHashSet;

use crate::tast_builder::constraint_solver::flow_solver::Flow;

#[derive(Debug, Default)]
pub(super) struct WorkQueue {
    dirty: VecDeque<ID<Flow>>,
    queued: FxHashSet<ID<Flow>>,
}

impl WorkQueue {
    /// Queues `flow` unless it's queued already or done.
    pub(super) fn push(&mut self, id: ID<Flow>, flow: &Flow) {
        if flow.is_active() && self.queued.insert(id) {
            self.dirty.push_back(id);
        }
    }

    pub(super) fn pop(&mut self) -> Option<ID<Flow>> {
        let id = self.dirty.pop_front()?;
        self.queued.remove(&id);
        Some(id)
    }
}
