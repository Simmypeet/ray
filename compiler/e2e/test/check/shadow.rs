//! The shadow run: every fixture checked again with `use_effect_row_2`, and
//! held to the known-differences list.

use std::{
    collections::BTreeMap,
    fmt::Write as _,
    panic::AssertUnwindSafe,
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

use insta::{
    Snapshot, TextSnapshotKind,
    internals::{SnapshotContents, TextSnapshotContents},
};
use regex::Regex;

use super::{FILTERS, check, render};

/// The fixtures, relative to the workspace.
const ROOT: &str = "compiler/e2e/test/check";

/// The fixtures whose flag-on output isn't right yet.
const LIST: &str = "compiler/e2e/test/check/effect_row2_known_differences.txt";

/// The snapshot a fixture's flag-on output is right in, when it differs.
const OVERRIDE: &str = "snapshot.effect_row2.snap";

const HEADER: &str = "\
# The fixtures whose output with `use_effect_row_2` isn't right yet.
#
# fixture (relative to compiler/e2e/test/check)   kind   reason
";

/// What checking a fixture with the flag on gave.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Outcome {
    Matches,
    Differs,
    Panics,
}

/// What the list allows a fixture to give.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Differs,
    Panics,
}

impl Kind {
    fn parse(word: &str) -> Option<Self> {
        match word {
            "differs" => Some(Self::Differs),
            "panics" => Some(Self::Panics),
            _ => None,
        }
    }

    const fn as_str(self) -> &'static str {
        match self {
            Self::Differs => "differs",
            Self::Panics => "panics",
        }
    }

    const fn of(outcome: Outcome) -> Option<Self> {
        match outcome {
            Outcome::Matches => None,
            Outcome::Differs => Some(Self::Differs),
            Outcome::Panics => Some(Self::Panics),
        }
    }
}

/// Why a fixture fails the shadow run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Problem {
    /// Listed, but now matches.
    Stale,
    /// Listed as panicking, but now only differs.
    Improved,
    /// Listed as differing, but now panics.
    NowPanics,
    /// Not listed, but differs.
    NewDifference,
    /// Not listed, but panics.
    NewPanic,
}

impl Problem {
    const fn title(self) -> &'static str {
        match self {
            Self::Stale => "stale entries: these now match, delete their lines",
            Self::Improved => "improved: these no longer panic, change their kind to `differs`",
            Self::NowPanics => "got worse: these now panic",
            Self::NewDifference => "new differences",
            Self::NewPanic => "new panics",
        }
    }
}

/// The verdict on a fixture's `outcome`, given its entry in the list.
const fn verdict(outcome: Outcome, listed: Option<Kind>) -> Result<(), Problem> {
    match (outcome, listed) {
        (Outcome::Matches, None)
        | (Outcome::Differs, Some(Kind::Differs))
        | (Outcome::Panics, Some(Kind::Panics)) => Ok(()),
        (Outcome::Matches, Some(_)) => Err(Problem::Stale),
        (Outcome::Differs, Some(Kind::Panics)) => Err(Problem::Improved),
        (Outcome::Panics, Some(Kind::Differs)) => Err(Problem::NowPanics),
        (Outcome::Differs, None) => Err(Problem::NewDifference),
        (Outcome::Panics, None) => Err(Problem::NewPanic),
    }
}

#[derive(Debug, Clone)]
struct Entry {
    kind: Kind,
    reason: String,
}

/// The known-differences list, by fixture, and what's wrong with its text.
fn read_list(workspace: &Path) -> (BTreeMap<String, Entry>, Vec<String>) {
    let text = std::fs::read_to_string(workspace.join(LIST)).unwrap_or_default();
    let mut entries = BTreeMap::new();
    let mut errors = Vec::new();

    for (index, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }

        let mut words = line.split_whitespace();
        let fixture = words.next().unwrap_or_default();
        let kind = words.next().and_then(Kind::parse);
        let reason = words.collect::<Vec<_>>().join(" ");

        let Some(kind) = kind.filter(|_| !reason.is_empty()) else {
            errors.push(format!("line {}: expected `fixture kind reason`", index + 1));
            continue;
        };
        if reason == "TODO" {
            errors.push(format!("{fixture}: replace `TODO` with the reason it differs"));
        }

        let entry = Entry { kind, reason };
        if entries.insert(fixture.to_owned(), entry).is_some() {
            errors.push(format!("{fixture}: listed twice"));
        }
    }

    (entries, errors)
}

/// Rewrites the list to the outcomes, keeping the reasons of kept entries.
fn write_list(
    workspace: &Path,
    outcomes: &BTreeMap<String, Outcome>,
    listed: &BTreeMap<String, Entry>,
) {
    let mut text = HEADER.to_owned();
    for (fixture, outcome) in outcomes {
        let Some(kind) = Kind::of(*outcome) else { continue };
        let reason = listed.get(fixture).map_or("TODO", |entry| entry.reason.as_str());
        writeln!(text, "{fixture:<48} {:<7} {reason}", kind.as_str()).unwrap();
    }

    std::fs::write(workspace.join(LIST), text).unwrap();
}

/// The directories of the fixtures that have a snapshot, relative to [`ROOT`].
fn fixtures(workspace: &Path) -> Vec<String> {
    let root = workspace.join(ROOT);
    let mut fixtures = walkdir::WalkDir::new(&root)
        .into_iter()
        .map(Result::unwrap)
        .filter(|entry| entry.file_name() == "main.ray")
        .filter(|entry| entry.path().with_file_name("snapshot.snap").exists())
        .map(|entry| {
            let directory = entry.path().parent().unwrap().strip_prefix(&root).unwrap();
            directory.to_string_lossy().replace('\\', "/")
        })
        .collect::<Vec<_>>();

    fixtures.sort();
    fixtures
}

/// The normalized text of the snapshot at `path`.
fn read_snapshot(path: &Path) -> String {
    let snapshot = Snapshot::from_file(path).unwrap();
    match snapshot.contents() {
        SnapshotContents::Text(contents) => contents.to_string(),
        SnapshotContents::Binary(_) => panic!("{} is not a text snapshot", path.display()),
    }
}

/// Renders the fixture in `directory` with the flag on, filtered and
/// normalized as its snapshot is.
fn render_with_flag(directory: &str, filters: &[(Regex, &str)]) -> String {
    let file_path = PathBuf::from(ROOT).join(directory).join("main.ray");
    let source = std::fs::read_to_string(&file_path).unwrap();

    let diagnostics = stacker::maybe_grow(3 * 1024 * 1024, 8 * 1024 * 1024, || {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .thread_stack_size(8 * 1024 * 1024)
            .build()
            .expect("Failed to create Tokio runtime")
            .block_on(check(&file_path, true))
    });

    let mut rendered = render(&source, &diagnostics);
    for (regex, replacement) in filters {
        rendered = regex.replace_all(&rendered, *replacement).into_owned();
    }

    TextSnapshotContents::new(rendered, TextSnapshotKind::File).to_string()
}

/// Checks the fixture in `directory` with the flag on.
fn outcome_of(directory: &str, workspace: &Path, filters: &[(Regex, &str)]) -> Outcome {
    let fixture = workspace.join(ROOT).join(directory);
    let expected = Some(fixture.join(OVERRIDE))
        .filter(|path| path.exists())
        .unwrap_or_else(|| fixture.join("snapshot.snap"));
    let expected = read_snapshot(&expected);

    match std::panic::catch_unwind(AssertUnwindSafe(|| render_with_flag(directory, filters))) {
        Ok(actual) if actual == expected => Outcome::Matches,
        Ok(_) => Outcome::Differs,
        Err(_) => Outcome::Panics,
    }
}

/// Checks every fixture on a few threads at once.
fn outcomes(workspace: &Path) -> BTreeMap<String, Outcome> {
    let fixtures = fixtures(workspace);
    let filters = FILTERS
        .iter()
        .map(|(pattern, replacement)| (Regex::new(pattern).unwrap(), *replacement))
        .collect::<Vec<_>>();

    let next = AtomicUsize::new(0);
    let outcomes = Mutex::new(BTreeMap::new());
    let threads = std::thread::available_parallelism().map_or(4, |count| count.get().div_ceil(2));

    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                while let Some(directory) = fixtures.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let outcome = outcome_of(directory, workspace, &filters);
                    outcomes.lock().unwrap().insert(directory.clone(), outcome);
                }
            });
        }
    });

    outcomes.into_inner().unwrap()
}

#[test]
fn shadow() {
    let workspace = PathBuf::from(env!("RAYC_CARGO_WORKSPACE_DIR"));
    std::env::set_current_dir(&workspace).unwrap();

    let outcomes = outcomes(&workspace);
    let (listed, _) = read_list(&workspace);

    let updating = std::env::var_os("SHADOW_UPDATE").is_some_and(|value| value == "1")
        && std::env::var_os("CI").is_none();
    if updating {
        write_list(&workspace, &outcomes, &listed);
    }

    // judged against the list as it is now, rewritten or not
    let (listed, mut errors) = read_list(&workspace);
    for fixture in listed.keys().filter(|fixture| !outcomes.contains_key(*fixture)) {
        errors.push(format!("{fixture}: no such fixture"));
    }

    let mut problems = BTreeMap::<Problem, Vec<&str>>::new();
    for (fixture, outcome) in &outcomes {
        if let Err(problem) = verdict(*outcome, listed.get(fixture).map(|entry| entry.kind)) {
            problems.entry(problem).or_default().push(fixture);
        }
    }

    if errors.is_empty() && problems.is_empty() {
        return;
    }

    let mut report = format!("the shadow run disagrees with {LIST}\n");
    if !errors.is_empty() {
        report.push_str("\nthe list:\n");
        for error in &errors {
            writeln!(report, "  {error}").unwrap();
        }
    }
    for (problem, fixtures) in &problems {
        writeln!(report, "\n{}:", problem.title()).unwrap();
        for fixture in fixtures {
            writeln!(report, "  {fixture}").unwrap();
        }
    }
    report.push_str(
        "\nto record what changed, run with SHADOW_UPDATE=1 and give new entries a reason\n",
    );

    panic!("{report}");
}
