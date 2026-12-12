#![allow(missing_docs)]

//! Snapshots every diagnostic of a fixture fully rendered, for the fixtures
//! whose contract is how a diagnostic reads.

use std::path::Path;

use insta::assert_snapshot;
use rayc_fixture::{Colocated, Diagnostic, Lines};

#[test_generator::test_resources("compiler/**/fixtures/render/**/main.ray")]
fn colocated(resource: &str) {
    rayc_fixture::run(resource, |file_path| {
        let fixture = Colocated::new(file_path, "render");
        fixture.validate(|_| true);
        test(file_path, fixture.source());
    });
}

/// The rewrites applied to a rendered fixture before it's compared.
const FILTERS: [(&str, &str); 3] = [
    // windows paths to unix paths
    (r"\\\\?([\w\d.])", "/$1"),
    (r"\r\n", "\n"),
    // a generic IO error message
    (r": [^(\r\n:]*\(os error (\d+)\)", ": general IO error (os error $1)"),
];

/// Renders the fixture source with every diagnostic placed right below the
/// line it points at, so the snapshot reads without the `main.ray` beside it.
/// The line is underlined with `^` where the primary highlight points at, up to
/// the end of the line when the highlight spans further. Diagnostics pointing
/// at other files or nowhere follow the source.
fn render(source: &str, diagnostics: &[Diagnostic]) -> String {
    use std::fmt::Write;

    let lines = Lines::new(source);
    let width = lines.iter().count().to_string().len();
    let anchors = diagnostics
        .iter()
        .map(|diagnostic| diagnostic.span().and_then(|span| lines.anchor(span)))
        .collect::<Vec<_>>();

    let mut rendered = String::new();
    for (index, source_line) in lines.iter().enumerate() {
        let number = index + 1;
        writeln!(rendered, "{}", format!("{number:>width$} │ {source_line}").trim_end()).unwrap();

        let anchored = diagnostics
            .iter()
            .zip(&anchors)
            .filter_map(|(diagnostic, anchor)| {
                anchor
                    .clone()
                    .filter(|(line, _)| *line == index)
                    .map(|(_, columns)| (diagnostic, columns))
            })
            .collect::<Vec<_>>();

        // underline each distinct highlight once, in the order of the
        // diagnostics
        let mut underlines = Vec::<std::ops::Range<usize>>::new();
        for (_, columns) in &anchored {
            if !underlines.contains(columns) {
                underlines.push(columns.clone());
            }
        }
        for columns in underlines {
            writeln!(
                rendered,
                "{:width$} │ {}{}",
                "",
                " ".repeat(columns.start),
                "^".repeat(columns.len())
            )
            .unwrap();
        }

        // the diagnostics follow the underlines directly, padded with an
        // empty gutter line between and below them
        for (diagnostic, _) in anchored {
            for line in diagnostic.text().lines() {
                writeln!(rendered, "{}", format!("{:width$} ┆ {line}", "").trim_end()).unwrap();
            }
            writeln!(rendered, "{:width$} ┆", "").unwrap();
        }
    }

    let others = diagnostics
        .iter()
        .zip(&anchors)
        .filter(|(_, anchor)| anchor.is_none())
        .map(|(diagnostic, _)| diagnostic);
    for (index, diagnostic) in others.enumerate() {
        rendered.push_str(if index == 0 { "\nother diagnostics:\n" } else { "\n" });
        writeln!(rendered, "{}", diagnostic.text()).unwrap();
    }

    rendered
}

fn test(file_path: &Path, source: &str) {
    let snapshot = render(source, &rayc_fixture::check(file_path));

    let mut settings = insta::Settings::clone_current();
    for (pattern, replacement) in FILTERS {
        settings.add_filter(pattern, replacement);
    }

    let full_path = std::fs::canonicalize(file_path).unwrap();
    settings.set_snapshot_path(full_path.parent().unwrap());
    settings.set_prepend_module_to_snapshot(false);
    settings.remove_snapshot_suffix();
    let _guard = settings.bind_to_scope();

    assert_snapshot!("snapshot", snapshot);
}
