//! Laws of the row constructor, checked on random rows against [`model`].

use proptest::{
    collection::vec,
    prelude::*,
    sample::Index,
    test_runner::{Config, TestCaseResult, TestRunner},
};
use qbice::storage::intern::Interned;
use rayc_qbice::TrackedEngine;
use tokio::{runtime::Runtime, sync::OnceCell};

use self::model::{Arg, Atom, ENTRIES, Entry, Generator, Label, Substitution, TruthTable};
use super::{EffectLabel, EffectRow, Guard, LabelOrType};
use crate::{
    subst::{Subst, Substitutable},
    ty::{
        Primitive, Ty,
        effect_row::test::{Fixture, erased, fixture, int32, label, poly},
    },
};

mod model;

/// Translates between the model and real rows.
struct Rows {
    engine: TrackedEngine,
    fixture: Fixture,
}

impl Rows {
    fn arg(&self, arg: Arg) -> Interned<Ty> {
        match arg {
            Arg::A => poly(self.fixture.a, &self.engine),
            Arg::B => poly(self.fixture.b, &self.engine),
            Arg::Int32 => int32(&self.engine),
            Arg::Bool => Ty::new_primitive(Primitive::Bool, &self.engine),
        }
    }

    fn label(&self, model: Label) -> EffectLabel {
        match model {
            Label::Yield(arg) => label(1, [self.arg(arg)], &self.engine),
            Label::Io => label(2, [], &self.engine),
        }
    }

    fn generator(&self, generator: Generator) -> LabelOrType {
        match generator {
            Generator::Label(label) => LabelOrType::Label(self.label(label)),
            Generator::Atom(Atom::R) => LabelOrType::Type(poly(self.fixture.r, &self.engine)),
            Generator::Atom(Atom::S) => LabelOrType::Type(poly(self.fixture.s, &self.engine)),
        }
    }

    async fn terms(&self, entries: &[Entry]) -> Vec<(LabelOrType, Guard)> {
        let terms = entries.iter().map(|entry| {
            let exclusions = entry.guard.iter().map(|label| self.label(*label)).collect();
            (self.generator(entry.generator), exclusions)
        });

        erased(terms, &self.engine).await
    }

    async fn build(&self, entries: &[Entry]) -> Interned<Ty> {
        EffectRow::new_effect_row(self.terms(entries).await, &self.engine).await
    }

    async fn build_every_entry(&self) -> Vec<(&'static (Entry, TruthTable), Interned<Ty>)> {
        let mut rows = Vec::with_capacity(ENTRIES.len());
        for entry in ENTRIES.iter() {
            rows.push((entry, self.build(std::slice::from_ref(&entry.0)).await));
        }

        rows
    }

    async fn subst(&self, substitution: &Substitution) -> Subst {
        let mut subst = Subst::new_empty();

        for (var, arg) in [(self.fixture.a, substitution.a), (self.fixture.b, substitution.b)] {
            if let Some(arg) = arg {
                subst.insert(var, self.arg(arg));
            }
        }

        for (var, row) in [(self.fixture.r, &substitution.r), (self.fixture.s, &substitution.s)] {
            if let Some(row) = row {
                subst.insert(var, self.build(row).await);
            }
        }

        subst
    }

    /// The entries of `row`, which must only use what the model has.
    fn read(&self, row: &Interned<Ty>) -> Vec<Entry> {
        EffectRow::view_of(row)
            .map(|entry| {
                let own = entry.generator().clone().into_label_or_type();
                let generator = model::generators()
                    .find(|generator| self.generator(*generator) == own)
                    .expect("the generator is in the model");

                let guard = entry
                    .exclusions()
                    .into_iter()
                    .map(|exclusion| {
                        model::LABELS
                            .into_iter()
                            .find(|label| self.label(*label) == **exclusion)
                            .expect("the exclusion is in the model")
                    })
                    .collect();

                Entry { generator, guard }
            })
            .collect()
    }
}

/// Checks `property` on random inputs, `scale` times `PROPTEST_CASES`.
#[track_caller]
// by value, so that closure parameters are inferred
#[allow(clippy::needless_pass_by_value)]
fn check<S: Strategy>(
    scale: u32,
    strategy: S,
    property: impl AsyncFn(&Rows, S::Value) -> TestCaseResult,
) {
    let runtime = Runtime::new().unwrap();
    // dropping the engine needs a runtime
    let _guard = runtime.enter();
    let rows = runtime.block_on(async {
        let (engine, fixture) = fixture().await;
        Rows { engine, fixture }
    });

    let config = Config::default();
    let mut runner = TestRunner::new(Config {
        cases: config.cases * scale,
        failure_persistence: None,
        ..config
    });
    let result = runner.run(&strategy, |input| runtime.block_on(property(&rows, input)));

    if let Err(error) = result {
        panic!("{error}");
    }
}

fn entries() -> impl Strategy<Value = Vec<Entry>> { model::entries(0..7) }

// input: any entries
// premise: {}
// output: a row with the labels the entries have, under any substitution
#[test]
fn construction_keeps_the_meaning() {
    check(16, entries(), async |rows, entries| {
        let row = rows.build(&entries).await;

        prop_assert_eq!(TruthTable::of(&rows.read(&row)), TruthTable::of(&entries));
        Ok(())
    });
}

// input: a + b
// premise: b <= a
// output: a itself, so rows of one truth table are one row
#[test]
fn implied_entries_change_nothing() {
    check(16, (entries(), vec(any::<Index>(), 1..6)), async |rows, (entries, picks)| {
        let table = TruthTable::of(&entries);
        let implied = ENTRIES
            .iter()
            .filter(|(_, own)| own.implies(table))
            .map(|(entry, _)| entry)
            .collect::<Vec<_>>();

        let mut extended = entries.clone();
        extended.extend(picks.iter().map(|pick| (*pick.get(&implied)).clone()));

        prop_assert_eq!(
            rows.read(&rows.build(&extended).await),
            rows.read(&rows.build(&entries).await),
            "adding {:?}",
            &extended[entries.len()..]
        );
        Ok(())
    });
}

// input: e <= a, for every entry e
// premise: {}
// output: covered exactly when a has e under every substitution
#[test]
fn cover_is_exact() {
    let lessers = OnceCell::new();

    check(8, entries(), async |rows, entries| {
        let greater = rows.build(&entries).await;
        let table = TruthTable::of(&entries);

        for ((entry, own), lesser) in lessers.get_or_init(|| rows.build_every_entry()).await {
            prop_assert_eq!(
                EffectRow::is_covered_by(lesser, &greater, &rows.engine).await,
                own.implies(table),
                "covering {:?}",
                entry
            );
        }
        Ok(())
    });
}

// input: entries added one at a time, in any order
// premise: {}
// output: the row built from all of them at once
#[test]
fn extending_agrees_with_building_at_once() {
    let orders =
        entries().prop_flat_map(|entries| (Just(entries.clone()), Just(entries).prop_shuffle()));

    check(16, orders, async |rows, (entries, shuffled)| {
        let mut extended = rows.build(&[]).await;
        for term in rows.terms(&shuffled).await {
            extended = EffectRow::extend(&extended, [term], &rows.engine).await;
        }

        prop_assert_eq!(rows.read(&extended), rows.read(&rows.build(&entries).await));
        Ok(())
    });
}

// input: a row under a substitution, which may map r to a row naming r
// premise: {}
// output: the row built from the substituted entries
#[test]
fn folding_agrees_with_building_from_folded_entries() {
    check(16, (entries(), Substitution::strategy()), async |rows, (entries, substitution)| {
        let subst = rows.subst(&substitution).await;
        let folded = rows.build(&entries).await.apply_subst_or_clone(&subst, &rows.engine).await;

        let rebuilt = rows.build(&substitution.apply(&entries)).await;
        prop_assert_eq!(rows.read(&folded), rows.read(&rebuilt));
        Ok(())
    });
}
