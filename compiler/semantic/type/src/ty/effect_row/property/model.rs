//! Rows as Boolean formulas, an oracle sharing no code with the constructor.

use std::{collections::BTreeSet, fmt, slice, sync::LazyLock};

use proptest::{
    collection::{SizeRange, vec},
    option,
    prelude::*,
    sample::{select, subsequence},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Arg {
    A,
    B,
    Int32,
    Bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Label {
    Yield(Arg),
    Io,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Atom {
    R,
    S,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Generator {
    Label(Label),
    Atom(Atom),
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Entry {
    pub generator: Generator,
    pub guard: BTreeSet<Label>,
}

/// The variables to replace; `None` leaves one out of the substitution.
#[derive(Debug, Clone)]
pub struct Substitution {
    pub a: Option<Arg>,
    pub b: Option<Arg>,
    pub r: Option<Vec<Entry>>,
    pub s: Option<Vec<Entry>>,
}

pub const LABELS: [Label; 5] = [
    Label::Yield(Arg::A),
    Label::Yield(Arg::B),
    Label::Yield(Arg::Int32),
    Label::Yield(Arg::Bool),
    Label::Io,
];

pub const ATOMS: [Atom; 2] = [Atom::R, Atom::S];

/// Every entry there is, with its own truth table.
pub static ENTRIES: LazyLock<Vec<(Entry, TruthTable)>> = LazyLock::new(|| {
    generators()
        .flat_map(|generator| {
            subsets(&LABELS).into_iter().map(move |guard| Entry { generator, guard })
        })
        .map(|entry| {
            let table = TruthTable::of(slice::from_ref(&entry));
            (entry, table)
        })
        .collect()
});

static ASSIGNMENTS: LazyLock<Vec<TruthAssignment>> = LazyLock::new(|| {
    subsets(&LABELS)
        .into_iter()
        .filter(|labels| labels.iter().all(|l| labels.iter().all(|r| !l.is_apart_from(*r))))
        .flat_map(|labels| {
            subsets(&ATOMS)
                .into_iter()
                .map(move |atoms| TruthAssignment { labels: labels.clone(), atoms })
        })
        .collect()
});

/// Which labels an effect equals and which atoms have it: one row of a truth
/// table.
struct TruthAssignment {
    labels: BTreeSet<Label>,
    atoms: BTreeSet<Atom>,
}

impl TruthAssignment {
    fn is_in(&self, entry: &Entry) -> bool {
        let is_generated = match entry.generator {
            Generator::Label(label) => self.labels.contains(&label),
            Generator::Atom(atom) => self.atoms.contains(&atom),
        };

        is_generated && self.labels.is_disjoint(&entry.guard)
    }
}

/// The assignments under which a row has the effect, one bit each.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TruthTable(u64);

impl TruthTable {
    pub fn of(entries: &[Entry]) -> Self {
        assert!(ASSIGNMENTS.len() <= 64, "an assignment needs a bit");

        Self(ASSIGNMENTS.iter().enumerate().fold(0, |bits, (index, assignment)| {
            let has_effect = entries.iter().any(|entry| assignment.is_in(entry));
            bits | (u64::from(has_effect) << index)
        }))
    }

    pub const fn implies(self, other: Self) -> bool { self.0 & !other.0 == 0 }
}

impl Label {
    /// Whether no substitution makes the labels equal.
    fn is_apart_from(self, other: Self) -> bool {
        match (self, other) {
            (Self::Yield(left), Self::Yield(right)) => {
                left.is_closed() && right.is_closed() && left != right
            }
            (Self::Io, Self::Io) => false,
            (Self::Yield(_), Self::Io) | (Self::Io, Self::Yield(_)) => true,
        }
    }
}

impl Arg {
    const fn is_closed(self) -> bool {
        match self {
            Self::A | Self::B => false,
            Self::Int32 | Self::Bool => true,
        }
    }
}

// keeps counterexamples on one line per entry
impl fmt::Debug for Entry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} - {{", self.generator)?;
        for (index, label) in self.guard.iter().enumerate() {
            let separator = if index == 0 { "" } else { ", " };
            write!(f, "{separator}{label}")?;
        }
        write!(f, "}}")
    }
}

impl fmt::Display for Generator {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Label(label) => write!(f, "{label}"),
            Self::Atom(atom) => write!(f, "{atom:?}"),
        }
    }
}

impl fmt::Display for Label {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Yield(arg) => write!(f, "Yield[{arg:?}]"),
            Self::Io => write!(f, "Io"),
        }
    }
}

/// A few entries sharing generators, so that families have several guards.
pub fn entries(count: impl Into<SizeRange>) -> impl Strategy<Value = Vec<Entry>> {
    let count = count.into();

    subsequence(generators().collect::<Vec<_>>(), 1..=3).prop_flat_map(move |generators| {
        let entry = (select(generators), subsequence(LABELS.to_vec(), 0..=3))
            .prop_map(|(generator, guard)| Entry { generator, guard: guard.into_iter().collect() });

        vec(entry, count.clone())
    })
}

impl Substitution {
    pub fn strategy() -> impl Strategy<Value = Self> {
        let arg = || option::of(select(vec![Arg::A, Arg::B, Arg::Int32, Arg::Bool]));
        let row = || option::of(entries(0..4));

        (arg(), arg(), row(), row()).prop_map(|(a, b, r, s)| Self { a, b, r, s })
    }

    pub fn apply(&self, entries: &[Entry]) -> Vec<Entry> {
        entries.iter().flat_map(|entry| self.apply_to_entry(entry)).collect()
    }

    fn apply_to_entry(&self, entry: &Entry) -> Vec<Entry> {
        let guard = entry.guard.iter().map(|label| self.apply_to_label(*label)).collect();

        let image = match entry.generator {
            Generator::Label(label) => {
                let generator = Generator::Label(self.apply_to_label(label));
                return vec![Entry { generator, guard }];
            }
            Generator::Atom(Atom::R) => &self.r,
            Generator::Atom(Atom::S) => &self.s,
        };

        let Some(image) = image else {
            return vec![Entry { generator: entry.generator, guard }];
        };

        image
            .iter()
            .map(|inner| Entry {
                generator: inner.generator,
                guard: inner.guard.union(&guard).copied().collect(),
            })
            .collect()
    }

    fn apply_to_label(&self, label: Label) -> Label {
        match label {
            Label::Yield(Arg::A) => Label::Yield(self.a.unwrap_or(Arg::A)),
            Label::Yield(Arg::B) => Label::Yield(self.b.unwrap_or(Arg::B)),
            Label::Yield(Arg::Int32 | Arg::Bool) | Label::Io => label,
        }
    }
}

pub fn generators() -> impl Iterator<Item = Generator> {
    LABELS.into_iter().map(Generator::Label).chain(ATOMS.into_iter().map(Generator::Atom))
}

fn subsets<T: Copy + Ord>(items: &[T]) -> Vec<BTreeSet<T>> {
    (0..1_usize << items.len())
        .map(|bits| {
            items
                .iter()
                .enumerate()
                .filter(|(index, _)| bits >> index & 1 == 1)
                .map(|(_, item)| *item)
                .collect()
        })
        .collect()
}
