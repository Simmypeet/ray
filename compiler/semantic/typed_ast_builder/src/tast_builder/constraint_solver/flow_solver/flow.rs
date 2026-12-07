use rayc_qbice::TrackedEngine;
use rayc_solver::Solver;
use rayc_type::ty::{
    effect_row::{Comparison, Coverage, EffectRow2, EntryView, ErasedLabel, Generator, Guard},
    inference::Inference,
};

use crate::tast_builder::constraint_solver::flow_solver::{Flow, FlowingRow};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Decision<'a> {
    NotAllowed,
    Settled,
    Append(EntryView<'a>, Inference),
}

pub enum FlowStatus {
    Stuck,
    Hold,
}

impl Flow {
    pub(super) async fn flow(
        &mut self,
        solver: &mut Solver,
    ) -> (FlowStatus, Vec<(EntryView<'static>, Inference)>) {
        self.lesser.flush(solver).await;
        self.greater.flush(solver).await;

        // in our first version, we'll simply skip any flow if the greater
        // contains any inference variable for simplicity.
        if !self.greater.is_stable()
            || self.handles.iter().any(|x| x.contains_non_lifetime_inference())
        {
            return (FlowStatus::Stuck, Vec::new());
        }

        let mut found_stuck = false;
        let mut add = Vec::new();

        for entry in EffectRow2::view_of(self.lesser.present()) {
            if entry.contains_non_lifetime_inference() {
                found_stuck = true;
                continue;
            }

            // this entry has already been settled, so we don't need to flow it
            // again.
            if self.settled.contains(&entry) || self.not_allowed.contains(&entry) {
                continue;
            }

            match Self::flow_through_handler(
                entry.clone(),
                &self.handles,
                &self.greater,
                solver.engine(),
            )
            .await
            {
                Decision::NotAllowed => {
                    self.not_allowed.insert(entry.into_owned_entry_view());
                }

                Decision::Settled => {
                    self.settled.insert(entry.into_owned_entry_view());
                }

                Decision::Append(entry_view, inference) => {
                    add.push((entry_view.into_owned_entry_view(), inference));
                }
            }
        }

        (if found_stuck { FlowStatus::Stuck } else { FlowStatus::Hold }, add)
    }

    async fn flow_through_handler<'a>(
        mut lesser_entry: EntryView<'a>,
        handlers: &[ErasedLabel],
        greater: &FlowingRow,
        engine: &TrackedEngine,
    ) -> Decision<'a> {
        'next_exlusion: for flow_exclusion in handlers {
            for lesser_exclusion in lesser_entry.exclusions() {
                match flow_exclusion.compare(lesser_exclusion, engine).await {
                    Comparison::Apart | Comparison::Blocked => {}

                    Comparison::SameShape => continue 'next_exlusion,

                    // inference can change the outcome, wait fo it
                    Comparison::WaitForInference => panic!("flexible term isn't allowed here"),
                }
            }

            match lesser_entry.generator() {
                Generator::Label(effect_label) => {
                    match effect_label.compare(flow_exclusion, engine).await {
                        // don't bother adding the exclusion
                        Comparison::Apart => {}
                        Comparison::Blocked => {
                            lesser_entry.add_exclusion_without_deciding(flow_exclusion.clone());
                        }
                        Comparison::SameShape => return Decision::Settled,
                        Comparison::WaitForInference => panic!("flexible term isn't allowed here"),
                    }
                }

                Generator::Atom(_) => {
                    lesser_entry.add_exclusion_without_deciding(flow_exclusion.clone());
                }
            }
        }

        Self::flow_into_greater_after_handlers(lesser_entry, greater, engine).await
    }

    async fn flow_into_greater_after_handlers<'a>(
        lesser_entry: EntryView<'a>,
        greater: &FlowingRow,
        engine: &TrackedEngine,
    ) -> Decision<'a> {
        let coverage = lesser_entry.is_covered_by(greater.present(), engine).await;

        match coverage {
            // once settled, the greater row can only grow
            Coverage::Covered(_) => Decision::Settled,

            Coverage::NotCovered => match greater.sole_infer_variable() {
                Some((v, guard)) => {
                    if Self::guard_may_be_in(&guard, &lesser_entry, engine).await {
                        Decision::NotAllowed
                    } else {
                        Decision::Append(lesser_entry, v)
                    }
                }

                None => Decision::NotAllowed,
            },
        }
    }

    async fn guard_may_be_in(
        guard: &Guard,
        lesser_entry: &EntryView<'_>,
        engine: &TrackedEngine,
    ) -> bool {
        for exclusion in guard.exclusions() {
            if lesser_entry.has_exclusion_in_guard(exclusion) {
                continue;
            }

            match lesser_entry.generator() {
                Generator::Label(label) => match label.compare(exclusion, engine).await {
                    Comparison::Apart => {}

                    // may have
                    Comparison::Blocked | Comparison::SameShape => return true,

                    Comparison::WaitForInference => panic!("flexible term isn't allowed here"),
                },

                Generator::Atom(_) => return true,
            }
        }

        false
    }
}
