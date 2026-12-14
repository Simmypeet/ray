---
name: test-strategy
description: Choose appropriate test coverage for changes to the Ray compiler. Use when implementing or fixing behavior, deciding whether to add tests, or reviewing proposed tests. Prefer observable end-to-end coverage, avoid implementation-coupled unit tests, and allow no new test when a change has no meaningful observable contract.
---

# Test Strategy

Treat tests as protection for behavior that programmers or Ray users care about,
not as a requirement to exercise every changed line.

## Choose the Test Boundary

Before adding a test, state the behavior it protects and who can observe it. Then
choose the broadest stable boundary that makes failures understandable:

1. Follow a programmer's explicit request for a particular test or test level.
2. For user-observable compiler or language behavior, prefer an end-to-end fixture.
3. Use a unit test only for a valuable internal contract that cannot be covered
   clearly or practically through the end-to-end infrastructure.
4. Add no new test when the change is only an implementation detail and there is
   no meaningful behavior or stable invariant to protect. Run relevant existing
   tests instead.

Do not add tests merely to increase coverage, mirror the implementation, or prove
that trivial code executes.

## Prefer End-to-End Tests

Use a check fixture for observable compiler behavior such as:

- accepting or rejecting a Ray program;
- diagnostics, source spans, and other compiler output;
- a new language construct or a change to its static semantics;
- regressions that can be expressed as a Ray source file without executing the
  resulting program.

Use `compiler/e2e/test/run/` when the contract is observable only after compiling
and running a Ray program, including stdout, stderr, or its exit code.

Put a check fixture beside the module whose rule decides it, at
`<crate>/src/<module>/fixtures/check/<name>/`, not beside the module that only
reports the diagnostic. Follow a nearby fixture's layout and keep it at 80 lines
or fewer, annotation-only lines not counted. Each case is a `main.ray` that
asserts every diagnostic with an annotation below the line it points at, or
ending it:

```ray
    return value
#          ^^^^^ ERROR mismatched types in return expression
#~^ ERROR on the line above, for a span at its first column
#~? ERROR in another file or nowhere
    (a, b): int32, #~ ERROR on this line
```

An annotation matches a diagnostic of its severity (`ERROR`, `WARN`, or `NOTE`)
at its carets, or on its line for `#~^` and a trailing `#~`, whose primary
message contains its text. `#~^^` points two lines up, skipping annotations.
A trailing `#~` must start the line's comment. Bless keeps a trailing annotation
that matches and writes new ones below the line.

A diagnostic's highlight labels are asserted only in a group: `ERROR[1]` for
the diagnostic, `^ [1] <label part>` under its primary highlight when it has a
label, and `- [1] <label part>` under each secondary highlight. A group must
annotate every one of those highlights, in any order and anywhere in the file;
`#~^ [1]` and `#~? [1]` may stand for either kind:

```ray
def make[a]() -> int32:
#        - [1] type parameter declared here
    return 0

def caller() -> int32:
    return make()
#          ^^^^^^ ERROR[1] type annotation required
#          ^^^^^^ [1] cannot infer the type parameter `a` of `main.make`
```

Write annotations with `RAYC_BLESS=1`, which writes the full messages and
groups every diagnostic with a secondary highlight or a label that says more
than its message, then shorten a message to the part under test if it's long.

To observe a query's value without a diagnostic, write a probe below the line
declaring the symbol, or carets under its name, and bless to fill in its JSON
value, which is compared as JSON:

```ray
struct UsesCell['b, =u]:
#~^ variance: {"'b":"covariant","u":"invariant"}
    cell: Cell['b, u]
```

Probes are checked only where written, so add one only where its value is the
contract, such as the inferred fact an `OK:` comment claims. Bless updates their
values but never adds or removes one. The probes are registered to
`rayc_probe::PROBES` beside the queries they read: `variance`, `where_clause`,
and `implied_bounds`; add one there when a fixture needs another query.

Use a render fixture at `fixtures/render/<name>/` only when how a diagnostic
reads is the contract: its labels, notes, help, and wording. It snapshots every
diagnostic fully rendered in an Insta `snapshot.snap`. Keep about one per
diagnostic code, beside the code that builds it. To move a render fixture to
check, `git mv` it, delete its `snapshot.snap`, and bless it.

Run the narrowest applicable target:

```sh
cargo nextest run -p rayc_e2e --test check_e2e
RAYC_BLESS=1 cargo nextest run -p rayc_e2e --test check_e2e
cargo nextest run -p rayc_e2e --test render_e2e
cargo nextest run -p rayc_e2e --test run_e2e
```

Prefer a small source program and its externally visible result over assertions
against compiler data structures or pipeline steps.

## Unit-Test Gate

A unit test is justified when the unit owns a non-trivial, stable contract and a
focused test gives materially better coverage or fault localization than an
end-to-end fixture. Typical candidates include critical algorithms and invariants
in the type system, solver, IR validation, interning, or similarly foundational
modules.

Do not add unit tests for:

- getters, setters, constructors, field storage, or straightforward delegation;
- formatting or printing that is already observable in end-to-end output;
- panic-only checks unless the panic itself is an intentional, stable contract;
- private call sequences, intermediate representations, incidental ordering, or
  other details likely to change during refactoring;
- behavior already covered more clearly by an end-to-end fixture.

When a unit test passes this gate, keep it focused on the stable contract and
follow the `write-unit-tests` skill and the conventions of the surrounding crate.

## Review Existing or Proposed Tests

Ask whether the test would remain valid after a behavior-preserving refactor. If
not, replace it with an observable assertion, move it to an end-to-end fixture,
or omit it when it protects no meaningful contract. Do not preserve a low-value
unit test merely because test code has already been written.
