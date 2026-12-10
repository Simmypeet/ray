use qbice::storage::intern::Interned;
use rayc_ir::cfg::Point;
use rayc_qbice::TrackedEngine;
use rayc_target::uses_effect_row_2;
use rayc_type::{
    fold::{TyFoldable, TyFolder},
    refined::LifetimeErasable,
    ty::{
        Ty,
        effect_row::{
            Comparison, Coverage, EffectLabel, EffectRow2, EntryView, ErasedLabel, Generator, Guard,
        },
        lifetime::Lifetime,
    },
    variance::Variance,
    where_clause::AgreementPredicate,
};

use super::ConstraintCollector;
use crate::diagnostic::{Diagnostic, UnsafeHandlerCapture};

/// What one entry of a performed row asks for.
enum FlowStep {
    /// The entry's generator reaches a handler of its instance, or the entry
    /// of the allowed row that covers it.
    Reach { lesser: Generator, greater: Generator },

    /// A handler may take a part of the entry, so the two must agree.
    Capture(AgreementPredicate),
}

struct Flow<'a> {
    lesser: &'a Interned<Ty>,
    handlers: Vec<(Generator, ErasedLabel)>,
    greater: &'a Interned<Ty>,
}

impl<'a> Flow<'a> {
    async fn new(
        lesser: &'a Interned<Ty>,
        handlers: &[Interned<EffectLabel>],
        greater: &'a Interned<Ty>,
        engine: &TrackedEngine,
    ) -> Self {
        let mut erased_handlers = Vec::with_capacity(handlers.len());
        for handler in handlers {
            let erased = (**handler).erase_lifetime(engine).await;
            erased_handlers.push((Generator::Label((**handler).clone()), erased));
        }

        Self { lesser, handlers: erased_handlers, greater }
    }

    /// The steps of every entry of the performed row.
    async fn replay(&self, engine: &TrackedEngine) -> Vec<FlowStep> {
        let mut steps = Vec::new();
        for entry in EffectRow2::view_of(self.lesser) {
            self.replay_entry(entry, &mut steps, engine).await;
        }

        steps
    }

    async fn replay_entry(
        &self,
        mut entry: EntryView<'_>,
        steps: &mut Vec<FlowStep>,
        engine: &TrackedEngine,
    ) {
        for (handler, erased) in &self.handlers {
            if entry.has_exclusion_in_guard(erased) {
                continue;
            }

            match entry.generator().compare(handler, engine).await {
                Comparison::SameShape => {
                    steps.push(FlowStep::Reach {
                        lesser: entry.generator().clone(),
                        greater: handler.clone(),
                    });
                    return;
                }
                Comparison::Apart => continue,

                Comparison::Blocked => {}

                Comparison::WaitForInference => {
                    panic!("inference should be over when collecting constraints")
                }
            }

            // the handler takes its instance, if the entry has it
            steps.push(FlowStep::Capture(Self::capture(&entry, handler, engine).await));
            entry.add_exclusion_without_deciding(erased.clone());
        }

        match entry.is_covered_by(self.greater, engine).await {
            Coverage::Covered(cover) => steps.push(FlowStep::Reach {
                lesser: entry.generator().clone(),
                greater: cover.into_owned(),
            }),

            Coverage::NotCovered => panic!("ill-formed IR reaches borrow-checking"),
        }
    }

    async fn capture(
        entry: &EntryView<'_>,
        handler: &Generator,
        engine: &TrackedEngine,
    ) -> AgreementPredicate {
        let entry = EffectRow2::new_effect_row([entry.clone().into_term()], engine).await;
        let handler = EffectRow2::new_effect_row(
            [(handler.clone().into_label_or_type(), Guard::new())],
            engine,
        )
        .await;

        AgreementPredicate::new(entry, handler)
    }
}

impl ConstraintCollector<'_> {
    // TODO(EffectRow2): temporary knob, will be removed
    pub(super) async fn use_effect_row_2(&self) -> bool {
        self.solver.engine().uses_effect_row_2().await
    }

    pub(super) async fn collect_effect_flow(
        &mut self,
        point: Point,
        lesser: &Interned<Ty>,
        handlers: &[Interned<EffectLabel>],
        greater: &Interned<Ty>,
    ) {
        let (lesser, lesser_outlives) = self.solver.normalize_with_outlives(lesser).await;
        let (greater, greater_outlives) = self.solver.normalize_with_outlives(greater).await;
        for constraint in lesser_outlives.iter().chain(greater_outlives.iter()) {
            self.constraints.add(point, constraint);
        }

        let engine = self.solver.engine().clone();
        let flow = Flow::new(&lesser, handlers, &greater, &engine).await;
        for step in flow.replay(&engine).await {
            match step {
                FlowStep::Reach { lesser, greater } => {
                    self.relate_generators(point, &lesser, &greater, Variance::Covariant).await;
                }
                FlowStep::Capture(agreement) => self.collect_capture(point, &agreement).await,
            }
        }
    }

    async fn relate_generators(
        &mut self,
        point: Point,
        lesser: &Generator,
        greater: &Generator,
        variance: Variance,
    ) {
        let engine = self.solver.engine().clone();
        let relations =
            lesser.relations_to(greater, variance, &engine).await.expect("should be sucessful");
        let outlives =
            self.solver.solve_without_unify(relations).await.expect("should be sucessful");

        for constraint in outlives.iter() {
            self.constraints.add(point, constraint);
        }
    }

    async fn collect_capture(&mut self, point: Point, agreement: &AgreementPredicate) {
        // An unproven agreement is for agreement checking to report.
        let Some(outlives) = self.solver.agreement_outlives(agreement).await else {
            self.report_unsafe_capture(point, agreement).await;
            return;
        };

        for constraint in outlives.iter() {
            self.constraints.add(point, constraint);
        }
    }

    /// Reports that the givens don't prove the capture `agreement`, required
    /// at `point`.
    async fn report_unsafe_capture(&mut self, point: Point, agreement: &AgreementPredicate) {
        struct RegionEraser;

        impl TyFolder for RegionEraser {
            async fn fold_ty(
                &mut self,
                ty: &Interned<Ty>,
                engine: &TrackedEngine,
            ) -> Option<Interned<Ty>> {
                if let Ty::Lifetime(lifetime) = &**ty
                    && lifetime.is_variable()
                {
                    return Some(Ty::new_lifetime(Lifetime::Erased, engine));
                }

                Ty::super_fold_with(ty, self, engine).await
            }
        }

        async fn erase_regions<T: TyFoldable + Clone>(value: &T, engine: &TrackedEngine) -> T {
            value.fold_with(&mut RegionEraser, engine).await.unwrap_or_else(|| value.clone())
        }

        let span = self
            .function
            .point_span(point)
            .expect("a capture is required by an instruction with a source");
        let engine = self.solver.engine();
        let entry = erase_regions(agreement.left(), engine).await;
        let handler = erase_regions(agreement.right(), engine).await;

        self.diagnostics.push(Diagnostic::UnsafeHandlerCapture(UnsafeHandlerCapture::new(
            span, entry, handler,
        )));
    }
}
