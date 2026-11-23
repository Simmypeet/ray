---
name: code-style
description: The coding style for the project, including how short comments must be, API design, and acceptance criteria. Load it before writing or editing any Rust code in this repository.
---

# Keep Comments Short

This applies to every comment you write: doc comments (`///`, `//!`) and
comments inside function bodies (`//`).

- A doc comment is a one-line summary, two lines at most.
- An inline comment is a few words on one line, two lines at most.
- Say **why** the code exists or is written this way, not **what** it does
  or **how** it works. If a comment only restates the code, delete it.
- Don't put worked examples, step-by-step lists, or design rationale in
  comments. Those belong in the commit message, the PR description, or a
  design document.
- Don't document every field or enum variant. Document one only when its
  name doesn't make its purpose clear.

A comment may be longer only for an invariant or trick that a reader would
otherwise get wrong, and even then keep it to a few lines.

Before you finish, re-read every comment you added and cut it down.

**Rationale**: Every comment has to be kept up to date, and long comments make
the code harder to read.

# Prefer Private Fields and Constructors over Public Ones

**Rationale**: This hides the implementation details as well as allows us to
change the object construction logic without breaking the API.

# Prefer Delegation Methods over Exposing Getters

**Don't** Expose getters to the internal object just to allow users to call
methods on it (e.g. `get_generic_parameters().get_parameter("T")`).

**Rationale**: To reduce as much exposure of the internal object as possible.
This allows us to change the internal object without breaking the API. It also
allows us to add additional logic in the delegation method if needed (e.g. error
handling, logging, etc.).

# Avoid Wildcard Matching in `match`

**Don't** Use wildcard matching in `match` statements (e.g. `match x { _ => ...
}`) for our own created enums (of course, it's fine to use it for external enums
that we don't control).

**Rationale**: This makes the compiler helps notify us when there's a new
variant added to the enum and where we need to handle it.

# Never use `Interned::new_duplicating` or `Interned::new_duplicating_unsized` in the main codebase

**Rationale**: The main purpose of `Interned` is to deduplicate data and save
memory. Using `Interned::new_duplicating*` always allocates new memory and
doesn't deduplicate anything. It's fine to use it in tests or benchmarks where we don't care about memory usage.

# Always run `cargo clippy`

**Rationale**: Clippy can catch many common programming mistakes. And the CI
will fail if there are any warnings from Clippy, so it's better to run it locally
before pushing code.

# Always run `cargo fmt`

**Rationale**: Make the code looks consistent. Again, the CI will fail if the
code is not formatted properly.

Run plain `cargo fmt`, never `cargo +nightly fmt`. Plain `cargo fmt` uses the
nightly pinned in `rust-toolchain.toml`, the same one CI uses. `+nightly`
overrides that pin with the newest nightly installed, whose rustfmt wraps
comments differently and rewrites files that were not touched.

# Group Function Bodies into Blocks

Inside a function body, group the code into logical blocks separated by blank
lines. Give a block a short comment (see "Keep Comments Short") only when its
purpose isn't obvious from the code.

**Rationale**: This makes it easier for the reviewer to understand the code.

# Adds utility functions as a method of the struct/enum

If you find yourself adding a utility function that is closely related to a
struct or enum, consider adding it as a method for that struct or enum
instead of a free function.

**Rationale**: This allows us to group related functionality together and
makes it easier to find and use in the future. This would reduce the chance
of having duplicate utility functions in the codebase.

# Pattern Match on Public Enums

When pattern matching on public enums like `Ty` or `SymbolKind`, always
create a new descriptive function name for the match statement instead of
having the match statement inline in the code.

For instance, DON'T do this:

```rust
let var = statement1;
let blah = statement2;

// ... more code ...
let value = match var {
    Ty::Int => expr1,
    Ty::Float => expr2,
    Ty::Bool => expr3,
};

// even more code ...
```

Instead, do this:

```rust
impl Ty {
   /// Descriptive comment about why this function exists would also be helpful
   pub fn get_value(&self) -> Value {
       match self {
           Ty::Int => expr1,
           Ty::Float => expr2,
           Ty::Bool => expr3,
       }
   }
}
let var = statement1;
let blah = statement2;

// ... more code ...
let value = var.get_value();

// even more code ...
```

**Rationale**: When adding a new variant to the enum, the developer will be
able to understand what's the purpose and context of the match expression and
will be able to know how to handle the new variant.

# Avoid Needless Heap Allocations for Iterations

Avoid calling `.collect::<Vec<_>>()` or `.to_vec()` on iterators unless you
really need a `Vec`. Instead, try to use iterators directly and chain them
together.

# Prefer `-> impl Iterator<Item = &T>` over `-> Vec<T>` or any other Heap Allocated Collection

When adding a getter method that returns a collection of items, prefer
returning an iterator instead of a heap allocated collection like `Vec<T>`.

# About iteration order of `FxHashMap` and `FxHashSet`

When iterating the elements of `FxHashMap` or `FxHashSet`, you might be tempted
to sort the elements before iterating them to make the iteration order
deterministic to make the tests and incremental compilation more stable.
However, this is not necessary because if the elements are inserted in the same
order, which is always the case in our codebase, the iteration order is
guaranteed to be the same. And of course, `FxHashMap` and `FxHashSet` don't use
RandomState hasher, so its internal state and the iteration order is not
affected by the process's random seed.
