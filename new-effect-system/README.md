# new-effect-system

A small type and effect checker for a new design of Ray's effect rows: **effect
rows as handler records**. It answers
[`docs/EFFECT_SYSTEM_CHALLENGE.md`](../docs/EFFECT_SYSTEM_CHALLENGE.md), and it
is written in the style of *Typing Haskell in Haskell*: one module per concept,
no parser, and a language just large enough to state the programs of the
challenge. The design itself is described in [`paper/paper.pdf`](paper/paper.pdf).

```
flix run     # checks every example program and prints the verdict and the inferred rows
flix test    # the judgments one by one, the solver, whole programs, and substitution stability
```

Requires Flix 0.75.1 and a JDK 21. `flix test` takes about 40 seconds; most of
that is the stability property.

The paper is built with `latexmk -pdf -outdir=build paper.tex` in `paper/`;
`paper/paper.pdf` is a copy of the result.

[`walkthrough/paper.pdf`](walkthrough/paper.pdf) is a guided tour of this code,
module by module, with the solver's own traces. `make` in `walkthrough/`
rebuilds it (the code excerpts are cut from `src/` by name), and `make trace`
reruns the traces.

## The design in five lines

- A row is a **record of handlers**: it has at most one label for each
  *instance* (a label with its lifetimes erased).
- Rows are built with two operators: `ε₁ + ε₂` merges two rows, and `ε - E[τ]`
  removes one instance. Every row has one normal form, a set of *guarded
  entries* `x ∖ K`.
- `+` has one side condition, **agreement** (`ε₁ ~ ε₂`): an instance that both
  rows have, has the same label in both. A signature implies it, a caller
  proves it.
- A body is checked against an **ambient row**. A `run … with ℓ` checks its
  body against `{ℓ} + (A - ℓ)`: the handler takes its instance out of whatever
  the body performs, opaque or not.
- A relation between rows that holds in generic code holds for every
  instantiation, with no outlives constraint that the generic judgment and the
  where clause do not already give.

## What is checked

```
eff Yield[+t] { def yield(value: t) }                 effects with parameters and variances
struct LogReader[+'a]                                 type constructors
trait Reader[t] { type Eff: Effect; def read(…) }     traits with associated types and effects
inst WithIO[e] for Runner[{IO} + e] where …           instances, with rows in their heads
def f[a, e: Effect, 'l](…) -> τ \ ε where …           functions

x   1   true   ()   let   e; e   if   e.&   e: τ
(x…) \ ε -> e            lambdas; the row is part of the closure type
f(e…)   g[τ…](e…)        calls of function values and of functions or methods
E[τ…].op(e…)             operations; the arguments of the effect may be left out
run e with E[τ…] { … }   handlers
```

Rows are written `{ℓ, …}`, `ε + ε` and `ε - ℓ`. Where clauses take
`Trait[τ…]`, `Trait[τ…].A = τ`, `ε ~ ε` and `'a: 'b`.

Programs are values built with [`Dsl`](src/Dsl.flix).
[`Examples`](src/Examples.flix) holds the programs, each with its Ray source as
a comment.

## Where each part of the design is

| Paper                                         | Module                                                      |
| --------------------------------------------- | ----------------------------------------------------------- |
| Kinds, variances                              | [`Kind`](src/Kind.flix), [`Variance`](src/Variance.flix)    |
| Rows, guarded entries, the normal form        | [`Type`](src/Type.flix): `Type`, `Label`, `Guarded`, `Row.mk` |
| Surface syntax: `+`, `-`                      | [`Syntax`](src/Syntax.flix), [`Resolve`](src/Resolve.flix)  |
| Label identity: same, apart, blocked          | [`Compare`](src/Compare.flix)                               |
| Substitution, schemes                         | [`Subst`](src/Subst.flix), [`Scheme`](src/Scheme.flix)      |
| Predicates and givens `Γ`                     | [`Pred`](src/Pred.flix), [`ConstrEnv`](src/ConstrEnv.flix)  |
| Reduction of associated effects               | [`Reduce`](src/Reduce.flix)                                 |
| Inclusion without lifetimes (the shape)       | [`Cover`](src/Cover.flix)                                   |
| Agreement, and what a signature implies       | [`Agree`](src/Agree.flix), `Check.settle`                   |
| Labels, atoms and types with lifetimes        | [`Relate`](src/Relate.flix)                                 |
| Typing with an ambient row: T-Var … T-Run     | [`Infer`](src/Infer.flix); T-Def is `Check.body`            |
| Inference: constraints                        | [`Constraint`](src/Constraint.flix)                         |
| Inference: unification of types               | [`Unify`](src/Unify.flix)                                   |
| Inference: flows, handlers, equations, capture | [`Flow`](src/Flow.flix)                                    |
| Inference: deciding labels, closing           | [`Solve`](src/Solve.flix)                                   |
| Unifying rows: matching a head                | [`Match`](src/Match.flix), `Entail.byInst`                  |
| Lifetimes                                     | [`Regions`](src/Regions.flix)                               |
| Declarations, instance heads                  | [`Check`](src/Check.flix)                                   |

The inference state is three Flix effects, in [`Effects`](src/Effects.flix):
`Fresh` for inference variables, `Emit` for the constraints a judgment
produces (the `⇝ C` of the rules), and `Store` for the bindings and the
`low(ρ)` sets.

## Tests

| File                                              | What it checks                                                        |
| ------------------------------------------------- | --------------------------------------------------------------------- |
| [`TestRow`](test/TestRow.flix)                    | normal forms: union, difference, guards, substitution                  |
| [`TestCover`](test/TestCover.flix)                | inclusion, rows inside types, handlers, agreement                      |
| [`TestSolver`](test/TestSolver.flix)              | flows into row variables, equations, closing, deciding labels          |
| [`TestMatch`](test/TestMatch.flix)                | instance heads; the answer of a match commutes with substitution       |
| [`TestPrograms`](test/TestPrograms.flix)          | the example programs                                                   |
| [`TestStability`](test/TestStability.flix)        | substitution stability, over the pools of [`Stability`](test/Stability.flix) |

The stability property is run on every combination of 22 rows (on each side),
5 lists of handlers and 140 substitutions. Its premise holds for 54,771 of the
338,800 combinations, and the conclusion holds for all of them.

## How it differs from Ray

The differences are deliberate, and keep the experiment small.

- **Lifetimes are solved with the types.** Ray infers types without lifetimes
  and re-derives them in the borrow checker. Here a lifetime that is not
  written is a region variable, and the relations emit outlives constraints as
  they go. No decision of inference looks at a lifetime: label identity,
  inclusion, matching and closing all work on erased rows. `Regions.check`
  then accepts when every path from one named lifetime to another is implied
  by the where clause. There are no loans: this checks variance, not borrowing.
- **A projection goes through the trait, not through a named instance.**
  `rA.Eff` is `Reader[a].Eff`.
- **A function type is primitive.** There is no `core.Def`.
- **There are no tuples.** The example for `Reader[(a, b)]` uses `Pair[a, b]`.
