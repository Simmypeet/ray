#![allow(missing_docs)]

use std::{
    collections::BTreeMap,
    fmt::Write as _,
    path::{Component, Path},
};

// links every diagnostic crate, so all codes are registered
use rayc_driver as _;

/// Snapshots the codes no check fixture asserts, so a review sees the list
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

/// Each code asserted by a check snapshot with the first snapshot asserting it.
fn tested_codes(compiler: &Path) -> BTreeMap<String, String> {
    let mut codes = BTreeMap::new();

    let mut snapshots = walkdir::WalkDir::new(compiler)
        .into_iter()
        .map(|entry| entry.expect("the compiler directory is readable").into_path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "snap"))
        .filter(|path| is_check_fixture(path.strip_prefix(compiler).unwrap()))
        .collect::<Vec<_>>();
    snapshots.sort();

    for path in snapshots {
        let snapshot = std::fs::read_to_string(&path).expect("a snapshot is readable");
        let name = path.strip_prefix(compiler).unwrap().display().to_string();

        for code in snapshot.lines().filter_map(asserted_code) {
            codes.entry(code.to_owned()).or_insert_with(|| name.clone());
        }
    }

    codes
}

/// Whether a path relative to `compiler/` is in a central or co-located check
/// fixture.
fn is_check_fixture(path: &Path) -> bool {
    let components = path
        .components()
        .filter_map(|component| match component {
            Component::Normal(name) => name.to_str(),
            _ => None,
        })
        .collect::<Vec<_>>();

    components.starts_with(&["e2e", "test", "check"])
        || components.windows(2).any(|window| window == ["fixtures", "check"])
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
