#![allow(missing_docs)]

use std::{collections::BTreeMap, fmt::Write as _, ops::Range, path::Path};

use rayc_fixture::{
    Colocated, Diagnostic, Lines, ProbeError, Value,
    annotation::{Annotation, Highlight, Placement, Role},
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
            let (diagnostics, values) =
                rayc_fixture::check_with_probes(file_path, &source.probes());
            let comparison = source.compare(&diagnostics, &values);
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
        let (diagnostics, values) = rayc_fixture::check_with_probes(file_path, &source.probes());
        let comparison = source.compare(&diagnostics, &values);
        let Some(report) = comparison.report(&source) else { return };
        assert!(!comparison.has_probe_errors(), "{report}");

        let blessed = comparison.bless(&source);
        std::fs::write(file_path, &blessed).unwrap();
        text = blessed;
    }

    panic!("`{}` still differs after {BLESS_ROUNDS} rounds of bless", file_path.display());
}

/// Where a highlight is in the fixture.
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
    /// Whether an annotation at `self` accepts a highlight at `actual`.
    fn accepts(&self, actual: &Self) -> bool {
        match self {
            Self::Columns { .. } | Self::File => self == actual,
            Self::Line(line) => {
                matches!(actual, Self::Columns { line: actual, .. } | Self::Line(actual) if actual == line)
            }
        }
    }

    /// The line an annotation at `self` goes below, if any, and its text.
    fn annotate(&self, annotation: &Annotation) -> (Option<usize>, String) {
        let (line, placement) = match self {
            Self::Columns { line, columns } if columns.start > 0 => {
                (Some(*line), Placement::Carets(columns.clone()))
            }
            Self::Columns { line, .. } | Self::Line(line) => (Some(*line), Placement::Up(1)),
            Self::File => (None, Placement::File),
        };

        (line, annotation.format(&placement))
    }
}

/// An annotation and where it's written.
struct Expectation {
    /// The 0-indexed line the annotation is written on.
    line: usize,
    placement: Placement,
    anchor: Anchor,
    annotation: Annotation,
}

/// A fixture's source and the annotations in it.
struct Source<'a> {
    file_path: &'a Path,
    lines: Lines<'a>,
    is_annotation: Vec<bool>,
    expectations: Vec<Expectation>,

    /// The label expectations of each expectation's group, for a diagnostic
    /// in a group.
    labels: Vec<Vec<usize>>,
}

impl<'a> Source<'a> {
    fn new(file_path: &'a Path, text: &'a str) -> Self {
        let lines = Lines::new(text);
        let mut is_annotation = Vec::new();
        let mut expectations = Vec::new();
        let fail = |line: usize, message: &str| -> ! {
            panic!("{}:{}: {message}", file_path.display(), line + 1)
        };

        // the lines an annotation may point at, the nearest last
        let mut targets = Vec::new();
        for (index, line) in lines.iter().enumerate() {
            let parsed = Annotation::parse(line);
            is_annotation.push(parsed.is_some());
            if parsed.is_none() {
                targets.push(index);
            }
            let Some(parsed) = parsed.or_else(|| Annotation::parse_trailing(line)) else {
                continue;
            };

            let (placement, annotation) = parsed.unwrap_or_else(|message| fail(index, &message));
            let target = |up: usize| {
                targets.len().checked_sub(up).map_or_else(
                    || fail(index, "the annotation points above the first line"),
                    |target| targets[target],
                )
            };
            let anchor = match &placement {
                Placement::Carets(columns) => {
                    Anchor::Columns { line: target(1), columns: columns.clone() }
                }
                Placement::Up(count) => Anchor::Line(target(*count)),
                Placement::Trailing(_) => Anchor::Line(index),
                Placement::File => Anchor::File,
            };
            if anchor == Anchor::File && matches!(annotation.role(), Role::Probe(_)) {
                fail(index, "a probe points at a declaration, with `#~^`, `#~` or carets");
            }

            expectations.push(Expectation { line: index, placement, anchor, annotation });
        }

        let labels = Self::group(file_path, &expectations);
        Self { file_path, lines, is_annotation, expectations, labels }
    }

    /// Pairs each group's label annotations with its diagnostic.
    fn group(file_path: &Path, expectations: &[Expectation]) -> Vec<Vec<usize>> {
        let fail = |line: usize, message: &str| -> ! {
            panic!("{}:{}: {message}", file_path.display(), line + 1)
        };

        let mut diagnostics = BTreeMap::new();
        for (index, expectation) in expectations.iter().enumerate() {
            let (Role::Diagnostic(_), Some(group)) =
                (expectation.annotation.role(), expectation.annotation.group())
            else {
                continue;
            };
            if diagnostics.insert(group, index).is_some() {
                fail(expectation.line, &format!("group `[{group}]` has another diagnostic"));
            }
        }

        let mut labels = vec![Vec::new(); expectations.len()];
        for (index, expectation) in expectations.iter().enumerate() {
            let (Role::Label(_), Some(group)) =
                (expectation.annotation.role(), expectation.annotation.group())
            else {
                continue;
            };
            let diagnostic = diagnostics.get(&group).unwrap_or_else(|| {
                fail(expectation.line, &format!("group `[{group}]` has no diagnostic"))
            });
            labels[*diagnostic].push(index);
        }

        labels
    }

    /// Each probe's name and the bytes it points at, in order.
    fn probes(&self) -> Vec<(&str, Range<usize>)> {
        self.expectations
            .iter()
            .filter_map(|expectation| {
                let Role::Probe(name) = expectation.annotation.role() else { return None };
                let bytes = match &expectation.anchor {
                    Anchor::Columns { line, columns } => self.lines.bytes(*line, Some(columns)),
                    Anchor::Line(line) => self.lines.bytes(*line, None),
                    Anchor::File => unreachable!("rejected by `Source::new`"),
                };
                Some((name.as_str(), bytes))
            })
            .collect()
    }

    fn anchor(&self, span: Option<&Range<usize>>) -> Anchor {
        let Some((line, columns)) = span.and_then(|span| self.lines.anchor(span)) else {
            return Anchor::File;
        };
        if !self.is_annotation[line] {
            return Anchor::Columns { line, columns };
        }

        (0..line).rev().find(|line| !self.is_annotation[*line]).map_or(Anchor::File, Anchor::Line)
    }

    /// The highlights a group annotates: the primary one when it has a label,
    /// and every secondary one.
    fn labels<'d>(&self, diagnostic: &'d Diagnostic) -> Vec<(Highlight, Anchor, Option<&'d str>)> {
        let primary = diagnostic
            .label()
            .map(|label| (Highlight::Primary, self.anchor(diagnostic.span()), Some(label)));
        let secondaries = diagnostic
            .related()
            .iter()
            .map(|related| (Highlight::Secondary, self.anchor(related.span()), related.label()));

        primary.into_iter().chain(secondaries).collect()
    }

    /// Whether the label expectations `labels` are exactly the labelled
    /// highlights of `diagnostic`.
    fn labels_match(&self, labels: &[usize], diagnostic: &Diagnostic) -> bool {
        let actual = self.labels(diagnostic);
        if labels.len() != actual.len() {
            return false;
        }

        let mut taken = vec![false; actual.len()];
        let mut order = labels.to_vec();
        order.sort_by_key(|index| {
            std::cmp::Reverse(self.expectations[*index].annotation.message().len())
        });

        order.into_iter().all(|index| {
            let expectation = &self.expectations[index];
            let found =
                actual.iter().enumerate().position(|(candidate, (highlight, anchor, label))| {
                    !taken[candidate]
                        && expectation.anchor.accepts(anchor)
                        && expectation.annotation.matches_label(*highlight, *label)
                });
            found.inspect(|found| taken[*found] = true).is_some()
        })
    }

    /// Pairs the annotations with the diagnostics, each used at most once,
    /// and the probe annotations with `values`, read in their order.
    fn compare<'d>(
        &self,
        diagnostics: &'d [Diagnostic],
        values: &'d [Result<Value, ProbeError>],
    ) -> Comparison<'d> {
        let anchors =
            diagnostics.iter().map(|diagnostic| self.anchor(diagnostic.span())).collect::<Vec<_>>();
        let mut used = vec![false; diagnostics.len()];
        let mut matched = vec![false; self.expectations.len()];

        // the longer messages first, so a shorter one can't take their
        // diagnostic
        let mut order = (0..self.expectations.len())
            .filter(|index| {
                matches!(self.expectations[*index].annotation.role(), Role::Diagnostic(_))
            })
            .collect::<Vec<_>>();
        order.sort_by_key(|index| {
            std::cmp::Reverse(self.expectations[*index].annotation.message().len())
        });

        for index in order {
            let expectation = &self.expectations[index];
            let in_group = expectation.annotation.group().is_some();
            let found = (0..diagnostics.len()).find(|candidate| {
                let diagnostic = &diagnostics[*candidate];
                !used[*candidate]
                    && expectation.anchor.accepts(&anchors[*candidate])
                    && expectation
                        .annotation
                        .matches_diagnostic(diagnostic.severity(), diagnostic.message())
                    && (!in_group || self.labels_match(&self.labels[index], diagnostic))
            });

            if let Some(found) = found {
                used[found] = true;
                matched[index] = true;
                for label in &self.labels[index] {
                    matched[*label] = true;
                }
            }
        }

        let probes = (0..self.expectations.len())
            .filter(|index| matches!(self.expectations[*index].annotation.role(), Role::Probe(_)))
            .zip(values)
            .collect::<BTreeMap<_, _>>();
        for (index, value) in &probes {
            matched[*index] = value
                .as_ref()
                .is_ok_and(|value| self.expectations[*index].annotation.matches_probe(value));
        }

        // new groups follow the ones kept
        let mut next_group = 1 + self
            .expectations
            .iter()
            .zip(&matched)
            .filter_map(|(expectation, matched)| {
                expectation.annotation.group().filter(|_| *matched)
            })
            .max()
            .unwrap_or_default();

        let unexpected = diagnostics
            .iter()
            .zip(anchors)
            .zip(used)
            .filter(|(_, used)| !used)
            .map(|((diagnostic, anchor), _)| {
                // a label repeating the message isn't worth a group
                let labels = self.labels(diagnostic);
                let grouped = labels.iter().any(|(highlight, _, label)| {
                    *highlight == Highlight::Secondary
                        || label.is_some_and(|label| !diagnostic.message().contains(label))
                });
                let group = grouped.then(|| {
                    next_group += 1;
                    next_group - 1
                });

                let message =
                    Annotation::diagnostic(diagnostic.severity(), group, diagnostic.message());
                let mut annotations = vec![anchor.annotate(&message)];
                for (group, (highlight, anchor, label)) in group
                    .into_iter()
                    .flat_map(|group| labels.iter().map(move |label| (group, label)))
                {
                    let label = Annotation::label(*highlight, group, *label);
                    annotations.push(anchor.annotate(&label));
                }

                Unexpected { diagnostic, annotations }
            })
            .collect();

        Comparison { matched, unexpected, probes }
    }
}

/// A diagnostic no annotation matched.
struct Unexpected<'d> {
    diagnostic: &'d Diagnostic,

    /// The annotations bless writes for it, with the line each goes below.
    annotations: Vec<(Option<usize>, String)>,
}

/// The annotations of a fixture against its diagnostics.
struct Comparison<'d> {
    /// Whether each expectation found its diagnostic.
    matched: Vec<bool>,
    unexpected: Vec<Unexpected<'d>>,

    /// What each probe expectation read, by its index.
    probes: BTreeMap<usize, &'d Result<Value, ProbeError>>,
}

impl Comparison<'_> {
    /// Whether a probe failed to read, which bless can't fix.
    fn has_probe_errors(&self) -> bool { self.probes.values().any(|value| value.is_err()) }

    /// Describes every mismatch, or `None` when there's none.
    fn report(&self, source: &Source) -> Option<String> {
        if self.matched.iter().all(|matched| *matched) && self.unexpected.is_empty() {
            return None;
        }
        let missing = source
            .expectations
            .iter()
            .enumerate()
            .zip(&self.matched)
            .filter(|((index, _), matched)| !**matched && !self.probes.contains_key(index))
            .map(|((_, expectation), _)| expectation);

        let hint = if self.has_probe_errors() {
            "fix the probes that fail to read, which bless can't"
        } else {
            "rerun with RAYC_BLESS=1 to accept its diagnostics and probes"
        };
        let mut report =
            format!("`{}` doesn't match its annotations; {hint}\n", source.file_path.display());
        let lines = source.lines.iter().collect::<Vec<_>>();

        for expectation in missing {
            let number = expectation.line + 1;
            write!(report, "\nmissing at line {number}:\n  {}\n", lines[expectation.line]).unwrap();
        }

        for (index, value) in self.probes.iter().filter(|(index, _)| !self.matched[**index]) {
            let line = source.expectations[*index].line;
            let found = match value {
                Ok(value) => format!("found: {value}"),
                Err(error) => format!("error: {error}"),
            };
            write!(report, "\nprobe at line {}:\n  {}\n  {found}\n", line + 1, lines[line])
                .unwrap();
        }

        for unexpected in &self.unexpected {
            report.push_str("\nunexpected:\n");
            for (line, written) in &unexpected.annotations {
                match line {
                    Some(line) => writeln!(report, "  below line {}: {}", line + 1, lines[*line]),
                    None => writeln!(report, "  in another file or nowhere:"),
                }
                .unwrap();
                writeln!(report, "  {written}").unwrap();
            }
            for rendered in unexpected.diagnostic.text().lines() {
                writeln!(report, "    {rendered}").unwrap();
            }
        }

        Some(report)
    }

    /// Keeps the annotations that matched as written, drops the rest, and
    /// annotates each unexpected diagnostic below its lines, or at the end.
    fn bless(&self, source: &Source) -> String {
        let mut added = vec![Vec::new(); source.lines.iter().count()];
        let mut at_end = Vec::new();
        for (line, written) in self.unexpected.iter().flat_map(|unexpected| &unexpected.annotations)
        {
            match line {
                Some(line) => added[*line].push(written.as_str()),
                None => at_end.push(written.as_str()),
            }
        }

        let mut kept = source.expectations.iter().enumerate().peekable();
        let mut blessed = String::new();

        // the annotations added below a line follow the ones already there
        let mut pending: &[&str] = &[];
        for (index, line) in source.lines.iter().enumerate() {
            let expectation = kept.next_if(|(_, expectation)| expectation.line == index);
            if source.is_annotation[index] {
                let (expectation_index, _) = expectation.expect("an annotation per line");
                if let Some(written) = self.rewrite(expectation_index, source, line) {
                    writeln!(blessed, "{written}").unwrap();
                }
                continue;
            }

            for written in pending {
                writeln!(blessed, "{written}").unwrap();
            }
            match expectation {
                Some((
                    expectation_index,
                    Expectation { placement: Placement::Trailing(column), .. },
                )) => {
                    let start = line.char_indices().nth(*column).map_or(line.len(), |(at, _)| at);
                    let (code, written) = line.split_at(start);
                    match self.rewrite(expectation_index, source, written) {
                        Some(written) => writeln!(blessed, "{code}{written}"),
                        None => writeln!(blessed, "{}", code.trim_end()),
                    }
                    .unwrap();
                }
                Some(_) => unreachable!("only a trailing annotation shares a line with code"),
                None => writeln!(blessed, "{line}").unwrap(),
            }
            pending = &added[index];
        }
        for written in pending.iter().chain(&at_end) {
            writeln!(blessed, "{written}").unwrap();
        }

        blessed
    }

    /// The annotation `written` for an expectation, as bless keeps it, or
    /// `None` to drop it.
    fn rewrite(&self, index: usize, source: &Source, written: &str) -> Option<String> {
        if self.matched[index] {
            return Some(written.to_owned());
        }

        let expectation = &source.expectations[index];
        let (Role::Probe(name), Some(Ok(value))) =
            (expectation.annotation.role(), self.probes.get(&index))
        else {
            return None;
        };
        Some(Annotation::probe(name, value).format(&expectation.placement))
    }
}
