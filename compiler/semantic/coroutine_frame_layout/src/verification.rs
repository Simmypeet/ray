use std::fmt;

use rayc_hash::FxHashMap;
use rayc_ir::cfg::{BlockID, Point};
use rayc_symbol::GlobalSymbolID;

use crate::{
    frame_layout::{FrameLayout, Placement},
    layout_context::LayoutContext,
    savable::Savable,
    suspension_point::{SuspendedOn, SuspensionPointID},
};

/// When values need storage at once.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Moment {
    Point(Point),
    Suspending(SuspensionPointID),
    Resuming(SuspensionPointID),
}

fn fail(def_id: GlobalSymbolID, message: fmt::Arguments<'_>) -> ! {
    panic!("frame layout verification failed for {def_id:?}: {message}")
}

impl FrameLayout {
    pub(crate) fn verify(
        &self,
        context: &LayoutContext<'_>,
        suspensions: &FxHashMap<SuspensionPointID, SuspendedOn>,
    ) {
        self.verify_held_values(context, suspensions);

        for (block_id, _) in context.ir_function().traverse() {
            self.verify_block_storage(context, block_id);
        }
    }

    /// Panics if a value held across a suspension point is in neither the
    /// prefix nor that point's variant, the only places that survive it.
    fn verify_held_values(
        &self,
        context: &LayoutContext<'_>,
        suspensions: &FxHashMap<SuspensionPointID, SuspendedOn>,
    ) {
        for (&suspension_point, suspended_on) in suspensions {
            let child_frame =
                suspended_on.holds_child_frame().then_some(Savable::ChildFrame(suspension_point));
            let held = context
                .savables_at(suspension_point.block_id())
                .chain(suspended_on.held_value())
                .chain(child_frame);

            for savable in held {
                let placement = self.placement(savable);
                let survives = placement.is_some_and(|placement| {
                    placement == Placement::Prefix
                        || placement.suspension_point() == Some(suspension_point)
                });

                if !survives {
                    fail(
                        context.def_id(),
                        format_args!(
                            "{savable:?} is held across {suspension_point:?}, but is placed in \
                             {placement:?}"
                        ),
                    );
                }
            }
        }
    }

    /// Checks every point of `block_id` with [`Self::verify_storage`].
    fn verify_block_storage(&self, context: &LayoutContext<'_>, block_id: BlockID) {
        let function = context.ir_function();
        let live = context.live_before_each_point(block_id);
        let borrowed = context.borrowed_before_each_point(block_id);
        let terminator_idx = live.len() - 1;

        // An instruction reads, writes and keeps alive at once.
        for (point, instruction) in function.block_instructions_with_points(block_id) {
            let idx = point.instruction_idx;
            let storage = live[idx..=idx + 1]
                .iter()
                .chain(&borrowed[idx..=idx + 1])
                .flatten()
                .copied()
                .chain(Savable::written_by(instruction));

            self.verify_storage(context, Moment::Point(point.into()), storage);
        }

        let written = function
            .block_terminator(block_id)
            .into_iter()
            .flat_map(|terminator| function.successor_params(terminator).map(Savable::Expression));
        let borrowed_at_terminator = borrowed[terminator_idx].iter().copied();
        let before = live[terminator_idx].iter().copied().chain(borrowed_at_terminator.clone());
        let after = context.live_at_exit(block_id).chain(written).chain(borrowed_at_terminator);

        // The child frame is done before a result is written, so they may
        // share memory.
        let suspension_point = SuspensionPointID::new(block_id);
        if self.suspends_at(suspension_point) {
            let child_frame = Savable::ChildFrame(suspension_point);
            self.verify_storage(
                context,
                Moment::Suspending(suspension_point),
                before.chain(std::iter::once(child_frame)),
            );
            self.verify_storage(context, Moment::Resuming(suspension_point), after);
        } else {
            let moment = Moment::Point(Point::Terminator(block_id));
            self.verify_storage(context, moment, before.chain(after));
        }
    }

    /// Panics if two of the values in `storage` are in different suspension
    /// variants, which overlap.
    fn verify_storage(
        &self,
        context: &LayoutContext<'_>,
        moment: Moment,
        storage: impl Iterator<Item = Savable>,
    ) {
        let mut variants = storage.filter_map(|savable| {
            let suspension_point = self.placement(savable)?.suspension_point()?;
            Some((savable, suspension_point))
        });

        let Some(first) = variants.next() else {
            return;
        };

        if let Some(second) = variants.find(|(_, suspension_point)| *suspension_point != first.1) {
            fail(
                context.def_id(),
                format_args!(
                    "{:?} in the variant of {:?} and {:?} in the variant of {:?} both need \
                     storage at {moment:?}",
                    first.0, first.1, second.0, second.1,
                ),
            );
        }
    }
}
