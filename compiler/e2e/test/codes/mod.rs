#![allow(missing_docs)]

use std::{
    collections::BTreeMap,
    fmt::Write as _,
    num::NonZeroUsize,
    path::{Component, Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

// links every diagnostic crate, so all codes are registered
use rayc_driver as _;

/// Snapshots the codes no fixture asserts, so a review sees the list
/// grow or shrink.
#[test]
fn untested_codes() {
    let compiler = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let registered = registered_codes();
    let tested = tested_codes(compiler);

    let mut failures = String::new();
    for (code, types) in registered.iter().filter(|(_, types)| types.len() > 1) {
        writeln!(failures, "`{code}` is registered by {}", types.join(", ")).unwrap();
    }
    for (code, snapshot) in tested.iter().filter(|(code, _)| !registered.contains_key(*code)) {
        writeln!(failures, "`{snapshot}` asserts `{code}`, which is not a registered code")
            .unwrap();
    }
    assert!(failures.is_empty(), "{failures}");

    let mut untested = String::new();
    for (code, types) in registered.iter().filter(|(code, _)| !tested.contains_key(*code)) {
        writeln!(untested, "{code} ({})", types.join(", ")).unwrap();
    }

    let mut settings = insta::Settings::clone_current();
    settings.set_snapshot_path(".");
    settings.set_prepend_module_to_snapshot(false);
    settings.bind(|| insta::assert_snapshot!("untested_codes", untested));
}

/// Each registered code with the types registering it.
fn registered_codes() -> BTreeMap<String, Vec<&'static str>> {
    let mut codes = BTreeMap::<_, Vec<_>>::new();

    for registration in rayc_diagnostic::registrations() {
        codes.entry(registration.code().to_string()).or_default().push(registration.type_name());
    }

    codes
}

/// Each code asserted by a fixture with the first fixture asserting it.
fn tested_codes(compiler: &Path) -> BTreeMap<String, String> {
    let mut fixtures = walkdir::WalkDir::new(compiler)
        .into_iter()
        .map(|entry| entry.expect("the compiler directory is readable").into_path())
        .filter_map(|path| {
            let harness = Harness::of(path.strip_prefix(compiler).unwrap())?;
            Some((path, harness))
        })
        .collect::<Vec<_>>();
    fixtures.sort();

    let mut codes = BTreeMap::new();
    for ((path, _), asserted) in fixtures.iter().zip(asserted_codes(&fixtures)) {
        let name = path.strip_prefix(compiler).unwrap().display().to_string();
        for code in asserted {
            codes.entry(code).or_insert_with(|| name.clone());
        }
    }

    codes
}

/// The codes each fixture asserts, checking the check fixtures in parallel.
fn asserted_codes(fixtures: &[(PathBuf, Harness)]) -> Vec<Vec<String>> {
    let next = AtomicUsize::new(0);
    let asserted = Mutex::new(vec![Vec::new(); fixtures.len()]);
    let workers = std::thread::available_parallelism().map_or(1, NonZeroUsize::get);

    std::thread::scope(|scope| {
        for _ in 0..workers {
            std::thread::Builder::new()
                // a check runs on this thread, which needs a debug build's
                // stack
                .stack_size(16 * 1024 * 1024)
                .spawn_scoped(scope, || {
                    loop {
                        let index = next.fetch_add(1, Ordering::Relaxed);
                        let Some((path, harness)) = fixtures.get(index) else { break };
                        let codes = harness.asserted_codes(path);
                        asserted.lock().unwrap()[index] = codes;
                    }
                })
                .unwrap();
        }
    });

    asserted.into_inner().unwrap()
}

/// The harness running a fixture.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Harness {
    /// Its snapshot shows every code.
    Render,

    /// Its annotations don't show codes, but assert every diagnostic.
    Check,
}

impl Harness {
    /// The harness of the fixture file at a path relative to `compiler/`.
    fn of(path: &Path) -> Option<Self> {
        let components = path
            .components()
            .filter_map(|component| match component {
                Component::Normal(name) => name.to_str(),
                _ => None,
            })
            .collect::<Vec<_>>();

        let harness = components.windows(2).find_map(|window| match window {
            ["fixtures", "render"] => Some(Self::Render),
            ["fixtures", "check"] => Some(Self::Check),
            _ => None,
        })?;
        let file_name = match harness {
            Self::Render => "snapshot.snap",
            Self::Check => "main.ray",
        };

        (components.last() == Some(&file_name)).then_some(harness)
    }

    fn asserted_codes(self, path: &Path) -> Vec<String> {
        match self {
            Self::Render => std::fs::read_to_string(path)
                .expect("a snapshot is readable")
                .lines()
                .filter_map(asserted_code)
                .map(str::to_owned)
                .collect(),
            Self::Check => rayc_fixture::check(path)
                .iter()
                .map(|diagnostic| diagnostic.code().to_owned())
                .collect(),
        }
    }
}

/// The code of a diagnostic's title line, written `[severity][owner::name]`
/// below its line, or unindented when it points elsewhere.
fn asserted_code(line: &str) -> Option<&str> {
    let line = line.split_once("┆ ").map_or(line, |(_, title)| title);
    let (_, rest) = line.strip_prefix('[')?.split_once("][")?;
    let (code, _) = rest.split_once(']')?;
    let (owner, name) = code.split_once("::")?;

    [owner, name]
        .iter()
        .all(|part| {
            !part.is_empty()
                && part
                    .chars()
                    .all(|char| char.is_ascii_lowercase() || char.is_ascii_digit() || char == '_')
        })
        .then_some(code)
}
