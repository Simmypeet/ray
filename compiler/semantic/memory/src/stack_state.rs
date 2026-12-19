use std::collections::BTreeMap;

use rayc_hash::FxHashMap;
use rayc_ir::{
    address::{Address, Local, Projection},
    cfg::Point,
    ir_expr::IRExprID,
    scope::ScopeID,
};
use rayc_symbol::GlobalSymbolID;

use crate::{PlaceState, StackStateProblem};

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct StackSlots {
    states: FxHashMap<Local, PlaceState>,
    active_scopes: Vec<ScopeID>,
    unused_exprs_in_scope: BTreeMap<IRExprID, ScopeID>,
}

impl StackSlots {
    #[must_use]
    pub fn new() -> Self { Self::default() }

    /// Inserts or replaces the state of a stack allocation.
    pub fn set(&mut self, root: Local, state: PlaceState) {
        let _ = self.states.insert(root, state);
    }

    /// Returns the state of a stack allocation.
    #[must_use]
    pub fn state(&self, root: Local) -> Option<&PlaceState> { self.states.get(&root) }

    pub(crate) fn state_mut(&mut self, root: Local) -> Option<&mut PlaceState> {
        self.states.get_mut(&root)
    }

    pub(crate) fn remove(&mut self, root: Local) { self.states.remove(&root); }

    pub(crate) fn push_scope(&mut self, scope_id: ScopeID) { self.active_scopes.push(scope_id); }

    pub(crate) fn pop_scope(
        &mut self,
        scope_id: ScopeID,
        mut is_used_later: impl FnMut(IRExprID) -> bool,
    ) {
        let popped = self.active_scopes.pop();
        assert_eq!(popped, Some(scope_id), "only the innermost active scope can end");

        let enclosing = self.active_scopes.last().copied().unwrap_or(scope_id);
        self.unused_exprs_in_scope.retain(|value, owner| {
            if *owner != scope_id {
                return true;
            }

            let used_later = is_used_later(*value);
            if used_later {
                *owner = enclosing;
            }
            used_later
        });
    }

    pub(crate) fn define_value(&mut self, value: IRExprID) {
        let owner = *self.active_scopes.last().expect("a value is evaluated inside a scope");
        self.unused_exprs_in_scope.insert(value, owner);
    }

    pub(crate) fn consume_value(&mut self, value: IRExprID) {
        self.unused_exprs_in_scope.remove(&value);
    }

    #[must_use]
    pub fn is_value_unconsumed(&self, value: IRExprID) -> bool {
        self.unused_exprs_in_scope.contains_key(&value)
    }

    pub fn unconsumed_values(&self) -> impl Iterator<Item = IRExprID> + '_ {
        self.unused_exprs_in_scope.keys().rev().copied()
    }

    pub fn unconsumed_values_owned_by(
        &self,
        scope_id: ScopeID,
    ) -> impl Iterator<Item = IRExprID> + '_ {
        self.unused_exprs_in_scope
            .iter()
            .rev()
            .filter(move |(_, owner)| **owner == scope_id)
            .map(|(value, _)| *value)
    }

    pub(crate) fn join_in_place(&mut self, incoming: &Self) -> bool {
        assert_eq!(
            self.states.len(),
            incoming.states.len(),
            "incoming stack states have different live allocation counts",
        );
        assert_eq!(
            self.active_scopes, incoming.active_scopes,
            "incoming stack states have different scopes"
        );

        let pending_count = self.unused_exprs_in_scope.len();
        self.unused_exprs_in_scope.retain(|value, owner| {
            if let Some(other_owner) = incoming.unused_exprs_in_scope.get(value) {
                assert_eq!(
                    owner, other_owner,
                    "incoming stack states have different owners for the same value",
                );
                return true;
            }

            false
        });
        let mut changed = pending_count != self.unused_exprs_in_scope.len();

        // Scope verification guarantees matching live roots and place shapes,
        // so update each state directly in place.
        for (root, current) in &mut self.states {
            let incoming = incoming.state(*root).expect("incoming stack state is missing a root");
            changed |= current.join_in_place(incoming);
        }
        changed
    }
}

/// Memory-checker facts at a point in the control-flow graph.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StackState {
    /// Lattice bottom: no control-flow path reaches this point.
    Unreachable,

    /// States propagated by paths which reach this point.
    Reachable(StackSlots),
}

impl StackState {
    /// Creates reachable state with no registered stack allocations.
    #[must_use]
    pub fn new_reachable() -> Self { Self::Reachable(StackSlots::new()) }

    /// Returns whether at least one control-flow path reaches this state.
    #[must_use]
    pub const fn is_reachable(&self) -> bool {
        match self {
            Self::Unreachable => false,
            Self::Reachable(_) => true,
        }
    }

    /// Moves from `address` and records `point` as its most recent move.
    pub async fn move_out(
        &mut self,
        address: &Address,
        point: Point,
        dataflow_problem_ctx: &StackStateProblem<'_>,
    ) -> bool {
        let Some(root) = address.direct_local() else {
            return false;
        };

        self.move_place(root, address.projections(), point, dataflow_problem_ctx).await
    }

    /// Returns the current state of the place selected by `address`.
    #[must_use]
    pub fn place_state(&self, address: &Address) -> Option<&PlaceState> {
        let root = address.direct_local()?;
        let Self::Reachable(slots) = self else {
            return None;
        };

        let mut selected = slots.state(root)?;
        for projection in address.projections() {
            if let PlaceState::Uniform(_) = selected {
                return Some(selected);
            }
            selected = selected.component(*projection)?;
        }

        Some(selected)
    }

    /// Moves from a stack root and projection path.
    pub async fn move_place(
        &mut self,
        root: Local,
        projections: &[Projection],
        point: Point,
        dataflow_problem_ctx: &StackStateProblem<'_>,
    ) -> bool {
        let Self::Reachable(slots) = self else {
            return false;
        };
        let ty = dataflow_problem_ctx.binding_type(root).await;
        let state = slots.state_mut(root).expect("tracked stack root must have a state");

        state.move_at(projections, ty, point, dataflow_problem_ctx).await
    }

    /// Records which variant the enum at `address` holds as control leaves a
    /// switch on it, by `may_hold`. Untracked places are skipped.
    pub(crate) async fn refine_variant(
        &mut self,
        address: &Address,
        may_hold: impl Fn(GlobalSymbolID) -> bool,
        dataflow_problem_ctx: &StackStateProblem<'_>,
    ) {
        let (Self::Reachable(slots), Some(root)) = (self, address.direct_local()) else {
            return;
        };
        let ty = dataflow_problem_ctx.binding_type(root).await;
        let state = slots.state_mut(root).expect("tracked stack root must have a state");

        state.refine_variant(address.projections(), ty, may_hold, dataflow_problem_ctx).await;
    }

    /// Restores `address` to the initialized state after assigning to it.
    pub async fn restore(
        &mut self,
        address: &Address,
        dataflow_problem_ctx: &StackStateProblem<'_>,
    ) -> bool {
        let Some(root) = address.direct_local() else {
            return false;
        };

        self.restore_place(root, address.projections(), dataflow_problem_ctx).await
    }

    /// Restores a stack root and projection path after assigning to it.
    pub async fn restore_place(
        &mut self,
        root: Local,
        projections: &[Projection],
        dataflow_problem_ctx: &StackStateProblem<'_>,
    ) -> bool {
        let Self::Reachable(slots) = self else {
            return false;
        };
        let ty = dataflow_problem_ctx.binding_type(root).await;
        let state = slots.state_mut(root).expect("tracked stack root must have a state");

        state.restore_at(projections, ty, dataflow_problem_ctx).await
    }
}
