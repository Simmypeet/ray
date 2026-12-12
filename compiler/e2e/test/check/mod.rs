#![allow(missing_docs)]

//! Checks a fixture's diagnostics against the annotations written below the
//! lines they point at. `RAYC_BLESS=1` rewrites the annotations instead.

use std::{fmt::Write as _, ops::Range, path::Path};

use rayc_fixture::{
    Colocated, Diagnostic, Lines,
    annotation::{Annotation, Placement},
};

#[test_generator::test_resources("compiler/**/fixtures/check/**/main.ray")]
fn colocated(resource: &str) {
    rayc_fixture::run(resource, |file_path| {
        let fixture = Colocated::new(file_path, "check");
        fixture.validate(|line| Annotation::parse(line).is_none());

        if std::env::var_os("RAYC_BLESS").is_some() {
            bless(file_path, fixture.source().to_owned());
        } else {
            let source = Source::new(file_path, fixture.source());
            let diagnostics = rayc_fixture::check(file_path);
            let comparison = source.compare(&diagnostics);
            if let Some(report) = comparison.report(&source) {
                panic!("{report}");
            }
        }
    });
}

/// How many times bless rewrites a fixture before giving up, as a diagnostic
/// at the end of file moves with the annotations appended after it.
const BLESS_ROUNDS: usize = 3;

fn bless(file_path: &Path, mut text: String) {
    for _ in 0..BLESS_ROUNDS {
        let source = Source::new(file_path, &text);
        let diagnostics = rayc_fixture::check(file_path);
        let comparison = source.compare(&diagnostics);
        if comparison.report(&source).is_none() {
            return;
        }

        let blessed = comparison.bless(&source);
        std::fs::write(file_path, &blessed).unwrap();
        text = blessed;
    }

    panic!("`{}` still differs after {BLESS_ROUNDS} rounds of bless", file_path.display());
}

/// Where a diagnostic's primary highlight is in the fixture.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Anchor {
    Columns {
        line: usize,
        columns: Range<usize>,
    },

    /// On an annotation, such as the end of file, so placed on the line the
    /// annotation is below.
    Line(usize),

    /// In another file or nowhere.
    File,
}

impl Anchor {
    /// Whether an annotation at `self` accepts a diagnostic at `actual`.
    fn accepts(&self, actual: &Self) -> bool {
        match self {
            Self::Columns { .. } | Self::File => self == actual,
            Self::Line(line) => {
                matches!(actual, Self::Columns { line: actual, .. } | Self::Line(actual) if actual == line)
            }
        }
    }
}

/// An annotation and where it's written.
struct Expectation {
    /// The 0-indexed line the annotation is written on.
    line: usize,
    anchor: Anchor,
    annotation: Annotation,
}

/// A fixture's source and the annotations in it.
struct Source<'a> {
    file_path: &'a Path,
    lines: Lines<'a>,
    is_annotation: Vec<bool>,
    expectations: Vec<Expectation>,
}

impl<'a> Source<'a> {
    fn new(file_path: &'a Path, text: &'a str) -> Self {
        let lines = Lines::new(text);
        let mut is_annotation = Vec::new();
        let mut expectations = Vec::new();

        // the lines an annotation may point at, the nearest last
        let mut targets = Vec::new();
        for (index, line) in lines.iter().enumerate() {
            let Some(parsed) = Annotation::parse(line) else {
                is_annotation.push(false);
                targets.push(index);
                continue;
            };

            let fail =
                |message: &str| -> ! { panic!("{}:{}: {message}", file_path.display(), index + 1) };
            let (placement, annotation) = parsed.unwrap_or_else(|message| fail(&message));
            let target = |up: usize| {
                targets.len().checked_sub(up).map_or_else(
                    || fail("the annotation points above the first line"),
                    |target| targets[target],
                )
            };
            let anchor = match placement {
                Placement::Carets(columns) => Anchor::Columns { line: target(1), columns },
                Placement::Up(count) => Anchor::Line(target(count)),
                Placement::File => Anchor::File,
            };

            is_annotation.push(true);
            expectations.push(Expectation { line: index, anchor, annotation });
        }

        Self { file_path, lines, is_annotation, expectations }
    }

    fn anchor(&self, diagnostic: &Diagnostic) -> Anchor {
        let Some((line, columns)) = diagnostic.span().and_then(|span| self.lines.anchor(span))
        else {
            return Anchor::File;
        };
        if !self.is_annotation[line] {
            return Anchor::Columns { line, columns };
        }

        (0..line).rev().find(|line| !self.is_annotation[*line]).map_or(Anchor::File, Anchor::Line)
    }

    /// Pairs the annotations with the diagnostics, each used at most once.
    fn compare<'d>(&self, diagnostics: &'d [Diagnostic]) -> Comparison<'d> {
        let anchors =
            diagnostics.iter().map(|diagnostic| self.anchor(diagnostic)).collect::<Vec<_>>();
        let mut used = vec![false; diagnostics.len()];
        let mut matched = vec![false; self.expectations.len()];

        // the longer messages first, so a shorter one can't take their
        // diagnostic
        let mut order = (0..self.expectations.len()).collect::<Vec<_>>();
        order.sort_by_key(|index| {
            std::cmp::Reverse(self.expectations[*index].annotation.message().len())
        });

        for index in order {
            let expectation = &self.expectations[index];
            let found = (0..diagnostics.len()).find(|candidate| {
                let diagnostic = &diagnostics[*candidate];
                !used[*candidate]
                    && expectation.anchor.accepts(&anchors[*candidate])
                    && expectation.annotation.matches(diagnostic.severity(), diagnostic.message())
            });

            if let Some(found) = found {
                used[found] = true;
                matched[index] = true;
            }
        }

        let unexpected = diagnostics
            .iter()
            .zip(anchors)
            .zip(used)
            .filter(|(_, used)| !used)
            .map(|((diagnostic, anchor), _)| (anchor, diagnostic))
            .collect();

        Comparison { matched, unexpected }
    }
}

/// The annotations of a fixture against its diagnostics.
struct Comparison<'d> {
    /// Whether each expectation found its diagnostic.
    matched: Vec<bool>,
    unexpected: Vec<(Anchor, &'d Diagnostic)>,
}

impl Comparison<'_> {
    /// Describes every mismatch, or `None` when there's none.
    fn report(&self, source: &Source) -> Option<String> {
        let missing =
            source.expectations.iter().zip(&self.matched).filter(|(_, matched)| !**matched);
        if missing.clone().next().is_none() && self.unexpected.is_empty() {
            return None;
        }

        let mut report = format!(
            "`{}` doesn't match its annotations; rerun with RAYC_BLESS=1 to accept its \
             diagnostics\n",
            source.file_path.display()
        );
        let lines = source.lines.iter().collect::<Vec<_>>();

        for (expectation, _) in missing {
            let number = expectation.line + 1;
            write!(report, "\nmissing at line {number}:\n  {}\n", lines[expectation.line]).unwrap();
        }

        for (anchor, diagnostic) in &self.unexpected {
            let (line, written) = Self::annotate(anchor, diagnostic);
            match line {
                Some(line) => {
                    write!(report, "\nunexpected below line {}:\n  {}\n", line + 1, lines[line])
                }
                None => write!(report, "\nunexpected in another file or nowhere:\n"),
            }
            .unwrap();
            writeln!(report, "  {written}").unwrap();
            for rendered in diagnostic.text().lines() {
                writeln!(report, "    {rendered}").unwrap();
            }
        }

        Some(report)
    }

    /// The line an annotation of `diagnostic` goes below, if any, and its text.
    fn annotate(anchor: &Anchor, diagnostic: &Diagnostic) -> (Option<usize>, String) {
        let annotation = Annotation::new(diagnostic.severity(), diagnostic.message());
        let (line, placement) = match anchor {
            Anchor::Columns { line, columns } if columns.start > 0 => {
                (Some(*line), Placement::Carets(columns.clone()))
            }
            Anchor::Columns { line, .. } | Anchor::Line(line) => (Some(*line), Placement::Up(1)),
            Anchor::File => (None, Placement::File),
        };

        (line, annotation.format(&placement))
    }

    /// Keeps the annotations that matched as written, drops the rest, and
    /// annotates each unexpected diagnostic below its line, or at the end.
    fn bless(&self, source: &Source) -> String {
        let mut added = vec![Vec::new(); source.lines.iter().count()];
        let mut at_end = Vec::new();
        for (anchor, diagnostic) in &self.unexpected {
            match Self::annotate(anchor, diagnostic) {
                (Some(line), written) => added[line].push(written),
                (None, written) => at_end.push(written),
            }
        }

        let mut kept = source.expectations.iter().zip(&self.matched);
        let mut blessed = String::new();

        // the annotations added below a line follow the ones already there
        let mut pending: &[String] = &[];
        for (index, line) in source.lines.iter().enumerate() {
            if source.is_annotation[index] {
                let (expectation, matched) = kept.next().expect("an annotation per line");
                debug_assert_eq!(expectation.line, index);
                if *matched {
                    writeln!(blessed, "{line}").unwrap();
                }
                continue;
            }

            for written in pending {
                writeln!(blessed, "{written}").unwrap();
            }
            writeln!(blessed, "{line}").unwrap();
            pending = &added[index];
        }
        for written in pending.iter().chain(&at_end) {
            writeln!(blessed, "{written}").unwrap();
        }

        blessed
    }
}
