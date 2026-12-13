pub mod annotation;

use std::{ops::Range, path::Path};

use rayc_diagnostic::{ByteIndex, Highlight, Severity};
pub use rayc_driver::{ProbeError, Value};
use rayc_driver::{
    ProbeTarget, Session,
    term::{ReportTerm, render_plain},
};
use rayc_target::{Arguments, Input};
use tracing_subscriber::{EnvFilter, Layer, layer::SubscriberExt, util::SubscriberInitExt};

pub fn run(resource: &str, test: impl FnOnce(&Path)) {
    stacker::maybe_grow(3 * 1024 * 1024, 8 * 1024 * 1024, || {
        let _ = tracing_subscriber::registry()
            .with(
                tracing_subscriber::fmt::layer()
                    .with_thread_ids(true)
                    .with_thread_names(true)
                    .with_span_events(tracing_subscriber::fmt::format::FmtSpan::CLOSE)
                    .with_filter(
                        EnvFilter::try_from_env("RAYC_LOG").unwrap_or_else(|_| "ERROR".into()),
                    ),
            )
            .try_init();

        std::env::set_current_dir(env!("RAYC_CARGO_WORKSPACE_DIR")).unwrap();

        test(Path::new(resource));
    });
}

const FIXTURE: &str = "# FIXTURE:";
const LONG: &str = "# FIXTURE: long,";
const MAX_LINES: usize = 80;

#[derive(Debug)]
pub struct Colocated<'a> {
    file_path: &'a Path,
    harness: &'static str,
    source: String,
}

impl<'a> Colocated<'a> {
    #[must_use]
    pub fn new(file_path: &'a Path, harness: &'static str) -> Self {
        Self { file_path, harness, source: std::fs::read_to_string(file_path).unwrap() }
    }

    #[must_use]
    pub fn source(&self) -> &str { &self.source }

    pub fn validate(&self, counts: impl Fn(&str) -> bool) {
        self.validate_placement();
        self.validate_size(counts);
    }

    fn validate_placement(&self) {
        let components = self
            .file_path
            .components()
            .filter_map(|component| component.as_os_str().to_str())
            .collect::<Vec<_>>();
        let fixtures = components
            .windows(2)
            .position(|window| window == ["fixtures", self.harness])
            .unwrap_or_else(|| panic!("the glob only matches `fixtures/{}/`", self.harness));

        assert!(
            components[..fixtures].contains(&"src"),
            "`{}` must be under a crate's `src/`",
            self.file_path.display(),
        );
    }

    fn validate_size(&self, counts: impl Fn(&str) -> bool) {
        let mut long = false;
        for directive in
            self.source.lines().map(str::trim_start).filter(|line| line.starts_with(FIXTURE))
        {
            let reason = directive.strip_prefix(LONG).map(str::trim);
            assert!(
                reason.is_some_and(|reason| !reason.is_empty()),
                "unknown directive `{directive}`; expected `{LONG} <reason>`"
            );
            long = true;
        }

        let lines = self.source.lines().filter(|line| counts(line)).count();
        match (lines <= MAX_LINES, long) {
            (true, true) => panic!("the fixture has {lines} lines; remove `{LONG}`"),
            (false, false) => panic!(
                "the fixture has {lines} lines, over {MAX_LINES}; split it, or add `{LONG} \
                 <reason>`"
            ),
            (true, false) | (false, true) => {}
        }
    }
}

/// A diagnostic of the `check` query, rendered with its code.
#[derive(Debug)]
pub struct Diagnostic {
    span: Option<Range<usize>>,
    label: Option<String>,
    severity: Severity,
    code: String,
    message: String,
    related: Vec<Related>,
    text: String,
}

/// A secondary highlight of a [`Diagnostic`].
#[derive(Debug)]
pub struct Related {
    span: Option<Range<usize>>,
    label: Option<String>,
}

impl Related {
    /// The byte range it highlights in the fixture, or `None` when it's in
    /// another file.
    #[must_use]
    pub const fn span(&self) -> Option<&Range<usize>> { self.span.as_ref() }

    #[must_use]
    pub fn label(&self) -> Option<&str> { self.label.as_deref() }
}

impl Diagnostic {
    /// The byte range of its primary highlight in the fixture, or `None` when
    /// it points at another file or nowhere.
    #[must_use]
    pub const fn span(&self) -> Option<&Range<usize>> { self.span.as_ref() }

    /// The label of its primary highlight.
    #[must_use]
    pub fn label(&self) -> Option<&str> { self.label.as_deref() }

    #[must_use]
    pub const fn severity(&self) -> Severity { self.severity }

    #[must_use]
    pub fn code(&self) -> &str { &self.code }

    #[must_use]
    pub fn message(&self) -> &str { &self.message }

    #[must_use]
    pub fn related(&self) -> &[Related] { &self.related }

    /// The whole diagnostic, rendered as the CLI shows it, with its code.
    #[must_use]
    pub fn text(&self) -> &str { &self.text }
}

/// Checks the fixture on a runtime of its own.
#[must_use]
pub fn check(file_path: &Path) -> Vec<Diagnostic> { check_with_probes(file_path, &[]).0 }

/// Checks the fixture, then reads each probe of `probes`, a name and the
/// byte range of the fixture holding the probed symbol's name.
#[must_use]
pub fn check_with_probes(
    file_path: &Path,
    probes: &[(&str, Range<usize>)],
) -> (Vec<Diagnostic>, Vec<Result<Value, ProbeError>>) {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .thread_stack_size(if cfg!(debug_assertions) {
            // the debug build doesn't shrink futures well
            8 * 1024 * 1024
        } else {
            2 * 1024 * 1024
        })
        .build()
        .expect("Failed to create Tokio runtime")
        .block_on(check_async(file_path, probes))
}

async fn check_async(
    file_path: &Path,
    probes: &[(&str, Range<usize>)],
) -> (Vec<Diagnostic>, Vec<Result<Value, ProbeError>>) {
    let input =
        Input::builder().path(file_path.to_path_buf()).target_seed(0).verify_ir(true).build();
    let arguments = Arguments::new_check(input);

    let mut err_writer = Vec::new();
    let session = Session::new(&arguments, &mut ReportTerm::new(&mut err_writer, false))
        .await
        .unwrap_or_else(|| panic!("{}", String::from_utf8_lossy(&err_writer)));

    let source_map = session.source_map().await;
    let fixture_path = dunce::canonicalize(file_path).unwrap();

    let diagnostics = session
        .check()
        .await
        .iter()
        .map(|diagnostic| {
            let in_fixture = |highlight: &Highlight<ByteIndex>| {
                let span = highlight.span();
                let source_file = source_map.0.get(&span.source_id)?;

                (dunce::canonicalize(source_file.path()).ok()? == fixture_path)
                    .then_some(span.start..span.end)
            };
            let related = diagnostic
                .related()
                .iter()
                .map(|highlight| Related {
                    span: in_fixture(highlight),
                    label: highlight.message().map(str::to_owned),
                })
                .collect();

            let text = render_plain(diagnostic, &source_map);
            Diagnostic {
                span: diagnostic.primary_highlight().and_then(in_fixture),
                label: diagnostic
                    .primary_highlight()
                    .and_then(|highlight| highlight.message().map(str::to_owned)),
                severity: diagnostic.severity(),
                code: diagnostic.code().to_owned(),
                message: diagnostic.message().to_owned(),
                related,
                text: with_code(text.trim_end(), diagnostic.code()),
            }
        })
        .collect();

    let mut values = Vec::with_capacity(probes.len());
    for (name, range) in probes {
        let target = ProbeTarget::Name { path: file_path, range: range.clone() };
        values.push(session.probe(target, name).await);
    }

    (diagnostics, values)
}

/// Shows the diagnostic's code after its severity, which the CLI hides from
/// users while the fixtures assert it.
fn with_code(text: &str, code: &str) -> String {
    let (severity, rest) =
        text.split_once(']').expect("a rendered diagnostic starts with its severity");

    format!("{severity}][{code}]{rest}")
}

/// The lines of a fixture's source, to place diagnostics on.
#[derive(Debug)]
pub struct Lines<'a> {
    /// The byte offset each line starts at, with the line without its break.
    lines: Vec<(usize, &'a str)>,
}

impl<'a> Lines<'a> {
    #[must_use]
    pub fn new(source: &'a str) -> Self {
        let lines = source
            .split_inclusive('\n')
            .scan(0, |start, line| {
                let line_start = *start;
                *start += line.len();
                Some((line_start, line.trim_end_matches(['\n', '\r'])))
            })
            .collect();

        Self { lines }
    }

    /// Each line without its break.
    pub fn iter(&self) -> impl Iterator<Item = &'a str> + '_ {
        self.lines.iter().map(|(_, line)| *line)
    }

    /// The bytes of `line`, or of its character `columns`.
    #[must_use]
    pub fn bytes(&self, line: usize, columns: Option<&Range<usize>>) -> Range<usize> {
        let (start, text) = self.lines[line];
        let Some(columns) = columns else { return start..start + text.len() };

        let byte = |column: usize| {
            start + text.char_indices().nth(column).map_or(text.len(), |(byte, _)| byte)
        };
        byte(columns.start)..byte(columns.end)
    }

    /// The 0-indexed line `span` starts on and the character columns it
    /// covers there, up to the end of that line.
    ///
    /// A span past the end of the fixture, such as at its end of file, is
    /// placed past the end of its last line.
    #[must_use]
    pub fn anchor(&self, span: &Range<usize>) -> Option<(usize, Range<usize>)> {
        let index = self.lines.partition_point(|(start, _)| *start <= span.start).checked_sub(1)?;
        let (line_start, line) = self.lines[index];

        let column = |byte: usize| {
            line.get(..byte - line_start)
                .map_or(line.chars().count(), |prefix| prefix.chars().count())
        };
        let start = column(span.start);
        let end = column(span.end.max(span.start)).max(start + 1);

        Some((index, start..end))
    }
}
