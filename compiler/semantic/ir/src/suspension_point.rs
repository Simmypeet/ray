//! What a function holds at each of its suspension points.

use rayc_lexical::tree::RelativeSpan;

use crate::{
    address::Local,
    borrowed_locals::MaybeBorrowedLocals,
    cfg::{Point, Suspendable},
    ir_expr::IRExprID,
    ir_function::IRFunction,
    liveness::{expr::ExprLiveness, local::LocalLiveness},
};

/// One suspension point of a function, with what the function holds while it
/// is suspended there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SuspensionPoint<'a> {
    point: Point,
    held_locals: Vec<Local>,
    held_expressions: Vec<IRExprID>,
    borrowed: Vec<Local>,
    suspending: &'a Suspendable,
}

impl<'a> SuspensionPoint<'a> {
    /// Collects every reachable suspension point of `function`, in the order
    /// of their points.
    pub async fn collect(function: &'a IRFunction) -> Vec<Self> {
        let local_liveness = LocalLiveness::compute(function).await;
        let expr_liveness = ExprLiveness::compute(function).await;
        let borrowed_locals = MaybeBorrowedLocals::compute(function).await;

        let mut suspension_points = Vec::new();
        for (block_id, block) in function.traverse() {
            let Some(terminator) = block.terminator() else {
                continue;
            };

            let Some(suspending) = terminator.suspending() else {
                continue;
            };

            let traversed = "traversed blocks are reachable";
            let held_locals = local_liveness
                .block_exit(block_id)
                .expect(traversed)
                .live()
                .filter(|local| !matches!(local, Local::Capture(_)))
                .collect();
            let held_expressions =
                expr_liveness.block_exit(block_id).expect(traversed).live().collect();
            let borrowed = borrowed_locals.block_exit(block_id).expect(traversed).iter().collect();

            suspension_points.push(Self {
                point: Point::Terminator(block_id),
                held_locals,
                held_expressions,
                borrowed,
                suspending,
            });
        }

        suspension_points.sort_unstable_by_key(|suspension_point| suspension_point.point);
        suspension_points
    }

    /// Returns the point of the terminator that suspends.
    #[must_use]
    pub const fn point(&self) -> Point { self.point }

    /// Returns the source of what the terminator suspends on.
    #[must_use]
    pub const fn span(&self) -> RelativeSpan { self.suspending.span() }

    /// Returns the locals held across the suspension point, in order.
    #[must_use]
    pub fn held_locals(&self) -> &[Local] { &self.held_locals }

    /// Returns the expression values held across the suspension point, in
    /// order.
    #[must_use]
    pub fn held_expressions(&self) -> &[IRExprID] { &self.held_expressions }

    /// Returns the locals whose storage may be borrowed at the suspension
    /// point, in order. A local may also be held.
    #[must_use]
    pub fn borrowed(&self) -> &[Local] { &self.borrowed }

    /// Returns what the terminator suspends on.
    #[must_use]
    pub const fn suspending(&self) -> &'a Suspendable { self.suspending }
}
