#![allow(missing_docs)]

use std::{any::Any, fmt::Write as _, ops::Range, path::Path};

use insta::assert_snapshot;
use rayc_driver::{
    Session,
    term::{ReportTerm, render_plain},
};
use rayc_target::{Arguments, Input};
use tracing_subscriber::{EnvFilter, Layer, layer::SubscriberExt, util::SubscriberInitExt};

/// The directive marking a fixture whose flag-on output is the future
/// expected output.
const INTENDED: &str = "# EFFECT_ROW2: intended";

/// How a fixture's output with `use_effect_row_2` compares to its output
/// without.
enum EffectRow2 {
    Same,
    Differs(String),
    Intended(String),
    Panics(String),
}

impl EffectRow2 {
    /// Checks the fixture with the flag on and compares it to `legacy`.
    fn of(file_path: &Path, source: &str, legacy: &str) -> Self {
        let intended = Self::is_intended(source);
        let result = std::panic::catch_unwind(|| check_blocking(file_path, true));

        match result {
            Ok(diagnostics) => {
                let rendered = render(source, &diagnostics);
                match (rendered == legacy, intended) {
                    (true, true) => {
                        panic!(
                            "the output with `use_effect_row_2` is the same; remove `{INTENDED}`"
                        )
                    }
                    (true, false) => Self::Same,
                    (false, true) => Self::Intended(rendered),
                    (false, false) => Self::Differs(rendered),
                }
            }
            Err(payload) => {
                assert!(!intended, "a panic is never intended; remove `{INTENDED}`");
                Self::Panics(Self::panic_message(payload.as_ref()))
            }
        }
    }

    fn is_intended(source: &str) -> bool {
        let mut directives = source
            .lines()
            .map(str::trim_start)
            .filter(|line| line.starts_with("# EFFECT_ROW2:"))
            .peekable();

        let intended = directives.peek().is_some();
        for directive in directives {
            assert!(directive.starts_with(INTENDED), "unknown directive `{directive}`");
        }

        intended
    }

    /// The first line of the message, since the rest can name source paths.
    fn panic_message(payload: &(dyn Any + Send)) -> String {
        let message = payload
            .downcast_ref::<&str>()
            .copied()
            .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
            .unwrap_or("<non-string panic payload>");

        format!("{}\n", message.lines().next().unwrap_or_default())
    }

    /// Appends the flag-on output under a greppable marker.
    fn append_to(&self, snapshot: &mut String) {
        let (marker, output) = match self {
            Self::Same => return,
            Self::Differs(output) => ("EFFECT_ROW2_DIFFER", output),
            Self::Intended(output) => ("EFFECT_ROW2_INTENDED", output),
            Self::Panics(message) => ("EFFECT_ROW2_PANIC", message),
        };

        write!(snapshot, "\n══════ {marker} ══════\n{output}").unwrap();
    }
}

#[test_generator::test_resources("compiler/e2e/test/check/**/main.ray")]
fn main(resource: &str) { run(resource, test); }

#[test_generator::test_resources("compiler/**/fixtures/check/**/main.ray")]
fn colocated(resource: &str) {
    run(resource, |file_path| {
        Colocated::new(file_path).validate();
        test(file_path);
    });
}

/// Runs `test` on the fixture at `resource` from the workspace root.
fn run(resource: &str, test: impl FnOnce(&Path)) {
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

/// The prefix of a co-located fixture's directives.
const FIXTURE: &str = "# FIXTURE:";

/// The directive letting a co-located fixture exceed [`MAX_LINES`].
const LONG: &str = "# FIXTURE: long,";

/// The most lines a co-located fixture has without [`LONG`].
const MAX_LINES: usize = 80;

/// A fixture beside the code it tests, held to conventions the old location is
/// exempt from until its fixtures move.
struct Colocated<'a> {
    file_path: &'a Path,
    source: String,
}

impl<'a> Colocated<'a> {
    fn new(file_path: &'a Path) -> Self {
        Self { file_path, source: std::fs::read_to_string(file_path).unwrap() }
    }

    fn validate(&self) {
        self.validate_placement();
        self.validate_size();
    }

    /// Keeps fixtures inside a crate's source tree, next to their module.
    fn validate_placement(&self) {
        let components = self
            .file_path
            .components()
            .filter_map(|component| component.as_os_str().to_str())
            .collect::<Vec<_>>();
        let fixtures = components
            .windows(2)
            .position(|window| window == ["fixtures", "check"])
            .expect("the glob only matches `fixtures/check/`");

        assert!(
            components[..fixtures].contains(&"src"),
            "`{}` must be under a crate's `src/`",
            self.file_path.display(),
        );
    }

    fn validate_size(&self) {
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

        let lines = self.source.lines().count();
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

/// Checks the fixture on a runtime of its own, so a panic leaves none behind.
fn check_blocking(file_path: &Path, use_effect_row_2: bool) -> Vec<Diagnostic> {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .thread_stack_size(
            // in the debug build, the stack size of the future is not
            // optimized well, so we need a larger stack size
            {
                #[cfg(debug_assertions)]
                {
                    8 * 1024 * 1024 // 8MB stack for debug build
                }
                #[cfg(not(debug_assertions))]
                {
                    2 * 1024 * 1024 // 2MB stack default
                }
            },
        )
        .build()
        .expect("Failed to create Tokio runtime")
        .block_on(check(file_path, use_effect_row_2))
}

/// The rewrites applied to a rendered fixture before it's compared.
const FILTERS: [(&str, &str); 3] = [
    // windows paths to unix paths
    (r"\\\\?([\w\d.])", "/$1"),
    (r"\r\n", "\n"),
    // a generic IO error message
    (r": [^(\r\n:]*\(os error (\d+)\)", ": general IO error (os error $1)"),
];

/// A rendered diagnostic with the byte range of its primary highlight in the
/// fixture, or `None` when it points at another file or nowhere.
struct Diagnostic {
    span: Option<Range<usize>>,
    text: String,
}

/// Checks the fixture and renders every diagnostic of the `check` query, its
/// notes included.
async fn check(file_path: &Path, use_effect_row_2: bool) -> Vec<Diagnostic> {
    let input = Input::builder()
        .path(file_path.to_path_buf())
        .target_seed(0)
        .verify_ir(true)
        .use_effect_row_2(use_effect_row_2)
        .build();
    let arguments = Arguments::new_check(input);

    let mut err_writer = Vec::new();
    let session = Session::new(&arguments, &mut ReportTerm::new(&mut err_writer, false))
        .await
        .unwrap_or_else(|| panic!("{}", String::from_utf8_lossy(&err_writer)));

    let source_map = session.source_map().await;
    let fixture_path = dunce::canonicalize(file_path).unwrap();

    session
        .check()
        .await
        .iter()
        .map(|diagnostic| {
            let span = diagnostic.primary_highlight().and_then(|highlight| {
                let span = highlight.span();
                let source_file = source_map.0.get(&span.source_id)?;

                (dunce::canonicalize(source_file.path()).ok()? == fixture_path)
                    .then_some(span.start..span.end)
            });

            let text = render_plain(diagnostic, &source_map);
            Diagnostic { span, text: with_code(text.trim_end(), diagnostic.code()) }
        })
        .collect()
}

/// Shows the diagnostic's code after its severity, which the CLI hides from
/// users while the fixtures assert it.
fn with_code(text: &str, code: &str) -> String {
    let (severity, rest) =
        text.split_once(']').expect("a rendered diagnostic starts with its severity");

    format!("{severity}][{code}]{rest}")
}

/// Renders the fixture source with every diagnostic placed right below the
/// line it points at, so the snapshot reads without the `main.ray` beside it.
/// The line is underlined with `^` where the primary highlight points at, up to
/// the end of the line when the highlight spans further. Diagnostics pointing
/// at other files or nowhere follow the source.
fn render(source: &str, diagnostics: &[Diagnostic]) -> String {
    use std::fmt::Write;

    // the byte offset each line starts at, with the line without its break
    let source_lines = source
        .split_inclusive('\n')
        .scan(0, |start, line| {
            let line_start = *start;
            *start += line.len();
            Some((line_start, line.trim_end_matches(['\n', '\r'])))
        })
        .collect::<Vec<_>>();
    let width = source_lines.len().to_string().len();

    // the 0-indexed line a diagnostic is anchored to and the character columns
    // it underlines there; diagnostics past the end of the fixture, such as at
    // its end of file, are anchored past the end of its last line
    let anchor = |diagnostic: &Diagnostic| {
        let span = diagnostic.span.as_ref()?;
        let index =
            source_lines.partition_point(|(start, _)| *start <= span.start).checked_sub(1)?;
        let (line_start, line) = source_lines[index];

        let column = |byte: usize| {
            line.get(..byte - line_start)
                .map_or(line.chars().count(), |prefix| prefix.chars().count())
        };
        let start = column(span.start);
        let end = column(span.end.max(span.start)).max(start + 1);

        Some((index, start..end))
    };
    let anchors = diagnostics.iter().map(anchor).collect::<Vec<_>>();

    let mut rendered = String::new();
    for (index, (_, source_line)) in source_lines.iter().enumerate() {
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
        let mut underlines = Vec::<Range<usize>>::new();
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
            for line in diagnostic.text.lines() {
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
        writeln!(rendered, "{}", diagnostic.text).unwrap();
    }

    rendered
}

fn test(file_path: &Path) {
    let source = std::fs::read_to_string(file_path).unwrap();
    let mut snapshot = render(&source, &check_blocking(file_path, false));
    EffectRow2::of(file_path, &source, &snapshot).append_to(&mut snapshot);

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
