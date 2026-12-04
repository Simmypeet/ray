```rust
data Sub       = (lesser: Row, handler: Option[Label], greater: Row, v: Variance)
data RowEq     = (left: Row, right: Row, v: Variance)
data SubStatus = 
    | Done
    | Hold
    | Wait(sinks: List[InferenceVar])
data EntryDecision =
    | Settled
    | Unsettled
```

High level solver loop:

```rust
saturate(wanted) = 
    inert = propagate(wanted)
    match closeRows(inert):
        Some(new) => saturate(new ++ inert.constraints)
        None      => inert

// re-runs whole passes until a pass changes nothing
propagate(wanted) =
    inert = pass(wanted)
    if store.changed() or inert.constraints != wanted:
        propagate(inert.constraints)
    else:
        inert

// steps each constraint once; `inert` is a map, so duplicates collapse
pass(work) =
    inert = {}
    while c = work.pop():
        (status, emitted) = step(c)
        push emitted to work            // stepped in this same pass
        if status != Done:
            inert[zonk(c)] = status     // into the result, not back into `work`
    inert
```

```rust
stepSub(sub @ Sub(lesser, handler, greater, variance)) = 
    lesser = norm(lesser)
    handlers = handler.map(norm).toList()   // `through` walks a list: [] or [h]
    greater = norm(greater)
    
    if handlers isEmpty and lesser == greater and no lifetimes: 
        SubStatus.Done
    else:
        decisions = [
            for lesserEntry in present(lesser): 
            through(lesserEntry, handlers, greater, variance)
        ]

        sinks = flexVars(greater)
        sources = flexVars(lesser)

        flowing = sources nonEmpty or sinks nonEmpty
        moreLesserToCome = stuck(lesser) nonEmpty   // a stuck atom may reduce to more entries

        summarize(decisions, moreLesserToCome, flowing, sinks)

summarize(decisions, moreLesserToCome, flowing, sinks) =
    if moreLesserToCome or decisions has Unsettled:
        SubStatus.Wait(sinks)           // `sinks` may still receive entries: don't close them
    else if flowing:
        SubStatus.Hold                  // holds for now; re-step when `low` grows
    else:
        SubStatus.Done

// a row inside a type: same instances both ways, variance is for lifetimes only
stepRowEq(RowEq(left, right, variance)) =
    left = norm(left)
    right = norm(right)

    if left == right and no lifetimes:
        SubStatus.Done
    else:
        emit Sub(left,  None, right, variance)
        emit Sub(right, None, left,  flip(variance))
        SubStatus.Done
```

```rust
through(lesserEntry, [], greater, variance) = 
    include(lesserEntry, greater, variance)

through(lesserEntry, handler :: rest, greater, variance) = 
    if lesserEntry.guard has handler:       // has been excluded already
        through(lesserEntry, rest, greater, variance)
    else match lesserEntry.generator 
        Label l => match compare(l, handler):
            Same =>:
                relate_labels(Covariant, lesserEntry, handler) // in real implementation, we would omit this.
                EntryDecision.Settled
            Apart     => through(lesserEntry, rest, greater, variance)
            Blocked   => past(handler, rest, lesserEntry, greater, variance)
            Unifiable => EntryDecision.Unsettled     // we cannot know for sure, wait for the inference variable to be resolved
        Atom a => past(handler, rest, lesserEntry, greater, variance)


// `lesserEntry` may or may not have h's instance: h takes that part, the rest goes on
past(h, rest, lesserEntry, greater, variance) = 
    match addGuardAndDecide(lesserEntry, h):     // decide(lesserEntry - h)
        Some(newLesserEntry) => through(newLesserEntry, rest, greater, variance)
        None                 => EntryDecision.Settled
```

## A small trace

Sub(lesser = {Fs} + a + {Net}, [Fs], {Net} + ?p):

Entry `Fs`:
  - Compare against `Fs` handler: Same
  - Then: Settled 
Entry `a`:
    - An atom: not compared, goes straight to `past` with the `Fs` handler
    - Then: Got `a - Fs` then `include`
Entry `Net`:
    - Compare against `Fs` handler: Apart
    - Then: Got `Net` then `include`

```rust
include(lesserEntry, greater, variance) =
    match findCoverIn(fixed(greater), lesserEntry, present(greater)):
        Cover(cover) =>
            relateSteps(variance, lesserEntry, cover) // this will be removed in real implementation
            EntryDecision.Settled

        NotCovered => match lesserEntry:
            Atom a => place(lesserEntry, greater, variance)
            Label l =>:
                cands = [
                    for glab in labels(greater):   // labels written in `greater` (guarded ones too), not `present`
                    if compare(glab, l) == WaitForInference: 
                    glab
                ]

                match (cands, flexible(greater), stuck(greater)):
                    ([], _, _) => place(lesserEntry, greater, variance)

                    // forced: the only place it can go. Keep this relation: it
                    // unifies the label's arguments (`?t := i32`), not just lifetimes
                    ([c], [], [])  =>:
                        relateLabels(variance, l, c)
                        EntryDecision.Settled

                    _ => EntryDecision.Unsettled
```

```rust
place(lesserEntry, greater, variance) = 
    match (flexible(greater), stuck(greater)):
        // a stuck atom may later cover `lesserEntry`
        (_, [_, ..]) => EntryDecision.Unsettled 

        ([], []) =>:
            report(NotAllowed(lesserEntry, greater))
            EntryDecision.Settled
        
        ([(p, guards)], []) => 
            // the labels of `greater` take their part first; only the rest goes to `p`
            (captures, rest) = split(fixed(greater), lesserEntry) 
            // `p - guards` cannot hold the instances of `guards`
            if any k in guards: mayHave(rest, k):
                report(NotAllowed(lesserEntry, greater))
                EntryDecision.Settled
            else:
                relateSteps(variance, lesserEntry, captures) // again, this will be removed in real implementation
                if let Some(rest) = decide(rest - guards): 
                    addLow(variance, rest, p)
                EntryDecision.Settled

        // two or more row variables: `lesserEntry` could go to either, no least solution
        _ => EntryDecision.Unsettled
```

```rust
addLow(variance, lesser @ (generator, guards), pGreater) = 
    // only an entry with the same generator counts (not a full cover):
    // what `low` holds depends on arrival order, what we ask of `lesser` must not
    ys = outright(lesser, lowOf(pGreater))
    if ys nonEmpty:
        for y in ys: relate_entries(variance, generator, gen(y))    // reuse, don't grow
    else:
        copy = generalize(generator)    // fresh lifetimes: one label per instance, whatever arrives first
        relate_entries(variance, generator, copy)
        storeGrow(pGreater, (copy - guards))    // sets `dirty`, so `propagate` goes round again
```

## Open Question

- Should `fixed` account for the state of the `guard`s? 
    - I suggest that it should, as a safe conservative approach.
    - In `through` function, we have to check if the `lesserEntry.guard` has the
      `handler` or not. In some case, some guard in the `lesserEntry.guard` may
      contain inference variable or stuck term, which may later be resolved to
      some term that has the `handler`.
- How should we implement `Sub` entailment efficiently? Notice, that any 
  `Sub` constraint that got `Hold` or `Wait` status will be re-executed 
  repeatedly, on all entries of the `lesser` and `greater` effect rows, which
  are redundant works.
    - I suggest that we should exploit the fact that some entries are `Settled`
      should be skipped in the next execution.
- Every `Sub` entailment will call `present(lesser)` function , which will 
  then call the `Row.mk` function (or EffectRow2::new equivalent). The problem
  is that `Row.mk` is very expensive, even worse, it has an NP-complete 
  subroutine.
    - This is a tough problem, and I don't have a concrete solution yet. One
      possible solution is to use some sort of "mutable" data structure that
      can update the `EffectRow2` structure efficiently when new entries are
      added.
  

## Differences from Prototype

- I suggest that we shouldn't emit all of those "relate_steps" or "captures" 
  constraints generated for "sub" entailment during inference, as the shape of 
  the effect row always changes during that process, and the constraints 
  generated may be inconsistent.

  Moreover, during borrow-checking constraint collection, the constraints 
  generation will be re-executed again, on the finally inferred effect row, 
  which is more stable. Even though we've tried our best to make the constraints
  generated during inference be as consistent as possible, there might be 
  edge cases that we haven't considered, and simply avoiding them is a better 
  approach. 

- I suggest to change some inference rule about run-with expression. During
  inference, let's assign an effect row inference to both run-with body and
  run-with handler. In the case of run-with body effect row `p`, we propagate
  it to the ambient effect row by emitting `Sub(lesser = p, handler = [Handled], greater = ambient, variance = Covariant)`.
  In the case of run-with handler effect row `q`, we simply propagate it to the
  ambient effect row similarly by emitting `Sub` constraint but without the 
  `handler`.

  This should allow us to annotate what's the effect row of the run-with body
  and handler precisely.

## Invariants (My Pure Speculation)

- Every `low(p)` shall not contains any other effect inference. Can only be 
  concrete effect labels or effect atoms that are not effect inference.