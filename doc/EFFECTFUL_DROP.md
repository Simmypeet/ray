# Effectful Drop

The drop trait can now be implemented with additional effects. Yay!!

```ray
pub trait Drop[a] where (@linear(this.Effect)):
  type Effect: Effect
  fn drop(self: a) \ this.Effect 
```

The main restriction is that the effect the Drop performs must be linear. 
Linear effect enforces that the effect cannot be aborted midway, which makes 
perfect sense because we don't want to leave cleanup code half-finished.

This should enables us to implement the File API with effectful drop, for example:

```ray
pub struct File: ...


pub eff FileSystem:
  fn open(...) -> File
  fn close(file: File)


inst FileDrop for Drop[File]:
  type Effect = FileSystem

  fn drop(self: File) \ this.Effect:
    # drop implementation will close the file for you, in case you don't call 
    # `close` explicitly, we got you covered :)
    FileSystem.close(self)
```

Side Note: The above example doesn't enforce that the `File` is dropped under
the same effect handler as the one that it's used to open it. This can be 
enforced by using some sort of branding mechanism, which is an another 
interesting feature to implement in the future.

## Current Architecture Constraints

As the time of writing, the compiler has two explicit passes that run in 
sequence: the **Typed AST** pass and the **IR** pass.

In **Typed AST** pass, it builds a **tree** representation of the program, and
performs type and effect inference on the program. After this pass, every 
type and effect of every expression in the program is fixed and cannot be 
changed anymore.

In **IR** pass, it builds a **control-flow graph** (**CFG**) representation
of the program from the **Typed AST** representation. Since CFG is a graph, 
doing dataflow analysis on it is more convenient than doing it on a tree. 
Therefore, drop-elaboration is performed in this pass, where we analyze the
CFG to determine what and where values are dropped.

Adding effectful drop introduces a tension between these two passes. Drop can
now perform effects, which can change the inferred effect of a function body.
Here, the tension is that inferring the effect of a function body lives in the
Typed AST pass, while the analysis to determine what values are dropped
lives in the IR pass, which happens after it.

Therefore, we have to somehow make them cooperate...

## Proposed Solution

### Observations 

Let's start with some observations about the typical program structure.

In a single `def`, there can be multiple function **bodies**, each of which must 
have some effect row. For instance, consider this example:

```ray
pub def foo() \ FileSystem + Console:              # def-level body
    run:                                           # run-with thunk body
        file = FileSystem.open(...)
        getAnswer().map((ans) -> file.write(ans))  # closure body
        Log.log("done")

    with Log:
        def log(msg) = Console.print(msg)          # run-with handler body
```

Turns out, a single `foo` def has four function bodies, each of which has its 
own effect and forms a tree structure.

```
[foo def-level body] \ FileSystem + Console
|
+--- [run-with thunk body] \ FileSystem + Log
|    |
|    +--- [closure body] \ FileSystem
|
+--- [run-with handler body] \ Console   
```

In a picture of effect flow, it looks like this:

```
FileSystem < ?closure          # from `(ans) -> file.write(ans)`
?closure   < ?run-with-thunk   # from `getAnswer().map(...)`
Log        < ?run-with-thunk   # from `Log.log("done")`
Console    < ?run-with-handler # from `def log(msg) = Console.print(msg)`>

# run-with-thunk's Log is handled and flows to top-level def
(?run-with-thunk - Log) < foo.Effect

# run-with-handler' flows to top-level def
?run-with-handler < foo.Effect  
```

First observation is that the effect flow usually flows from the leaves of the 
function body tree to the root of the tree. So we say that effect-row usually
flows upwards in the function body tree.

Second observation, however, is that closure parameters and captures bring
the type information from the root of the function body tree to the leaves down 
the tree. 

These two observations will be important in the proposed solution!

### High-level Idea

Currently, we have two separate passes that run in sequence: the **Typed AST**
pass and the **IR** pass that strictly depends on the **Typed AST** pass. 

The proposed solution is to merge them into a single query: there'll be a query
that both builds Typed AST and IR together, think of `build_def(id) -> (TypedAST, IR)`.
However, this doesn't suggest that we will collapse TypedAST and IR into a single
representation, but rather that we will build them together in a single query.

The flow of the query is as follows:

1. We'll build the Typed AST as usual, however, each body's effect row variable
  will not be closed (fixed) yet because we'll have to take into account the 
  effectful drop that happens in the IR pass. Of course, this implies that there
  will be some residual constraints that are blocked by the open body effect
  row variable. Therefore, we must maintain the constraint set and solver 
  after the we build the Typed AST. The result is that we will have a Typed AST
  with some inference variables that are not closed yet.
2. We'll pick a body in the Typed AST that is **ready** (The notion of **ready** 
  will be discussed later) to be built into IR. The key change is that we no
  longer build all of the TypedAST's bodies into IR at once, but rather we 
  selectively build the one that is ready into IR incrementally.
3. We perform lowering on the selected Typed AST body into IR as usual: perform
  capture analysis, build the IR, and perform drop elaboration. 
4. Once we have performed drop elaboration, we can now flow the effectful drop
   into the body's effect row variable and close the variable. This may unblock
   other bodies to **ready** since the effect row variable is now closed.
5. Repeat steps 2-4 until all bodies are built into IR.

The high-level logic of this query is expressed in the following pseudo-code:

```py
def build_body(def_id) -> (TypedAST, IR):
    typed_ast, solver = typed_ast_builder(def_id)
    ir_map = empty_ir_map()
    capture_tree = empty_capture_tree()

    def build_ir(body):
        capture_plan = capture_tree.plan(body)
        ir = ir_map.build(body, capture_plan).elaborate_drop()
        drops = ir.find_drops()

        # flow the effectful drop to that body's effect row
        solver.flow_drop_effects(drops, body)

        # update the both TypedAST and IR
        solver.zonk(ir_map, typed_ast)

    updated = True
    while updated:
        updated = False

        for body in typed_ast.ready_body():
            updated = True
            build_ir(body)
    
    for not_ready_body in typed_ast.not_ready_body():
        solver.report_type_annotation_required(not_ready_body)

        # build it anyway
        build_ir(not_ready_body)

    (typed_ast, ir_map)
```

### Notion of Ready

We'll have to deterrmine which body is **ready** to be built into IR and drop 
elaborated. Mainly, we consider what drop elaboration and capture analysis 
require from the Type AST so that they can perform their job accurately.

For Capture Analysis, it requires that the type of captured variables are known
so that it can precisely determine whether a variable is captured by value or 
reference.
- It's important that its children bodies must also have the capture plan 
  ready. This is because it's required to determine whether there capture
  variables that needed to be passed down to the children bodies.

For Drop Elaboration, it requires that the type of variables and the effect row
of the invocations in the body are known. In drop elaboration:
- The type of variables are required to determine the state of the variable
  (linear, copyable, droppable, etc.)
- The effect row of the invocations are required to determine whether they are
  suspension points or not. If they are suspension points, then the variables
  that live across the suspension point may be dropped. 

NOTE: This might be overly restrictive, but we can relax it later if we find 
that it's blocking too many use cases.

### Speculation of the Proposed Solution

The proposed solution exploits on the first observation that we mentioned 
earlier: the effect flow usually flows from the leaves of the function body tree 
to the root. Therefore, we expect that there're some certain depdency order 
between the bodies in the function body tree. 

We expect that the effect row of a body will appear in its parent's body. 
Rarely, the effect row of the parent or itself will appear in its own body. In
the usual case, it will appear in the natural tree hierarchy order.

With this observation, we expect that the function body tree will be built in a 
bottom-up order, where the leaves of the tree will be ready and built into IR, 
drop elaborated, row variable closed first, and then it should unblock its 
parent.

## Coroutine Will Have Two Effect Rows

Currently, we can retrieve the effect row of a coroutine through the 
`Coroutine[c].Effect` associated effect, which essentially represents the effect of the
function body. Now, with effectful drop, we will also have to compute the 
effect row of `Drop[c].Effect`, which represents the effect that is performed
when the coroutine is dropped.

In drop elaboration, we mainly categorize the inserted drop call into two:

- Normal Drop: the drop call that is inserted when a variable goes out of  
  scope, or when a variable is assigned and the previous value must be dropped, 
  etc.
- Abandon Drop: this is primarily for coroutine. When a coroutine the coroutine
  is dropped midway before it finishes, we will insert drop calls for all the
  variables that are still alive in the coroutinee. In summary, it's calculated
  by the set of variables that are still alive at the suspension point.

These two different categories of drop calls will contribute to the two
different effect rows of the coroutine: Normal Drop contributes to 
`Coroutine[c].Effect` while Abandon Drop contributes to `Drop[c].Effect`.

So this two effect rows can potentially be different! 

There's an interesting implication here. For instance, a `def` declaration may
have a certain effect row in its signature, and it's expected that the
`Coroutine[c].Effect` will be the same. However, the `Drop[c].Effect` may be
something completely different, which means this could be sem-ver hazard! A
minor change in the implementation of a `def` with no change in its signature 
may change the `Drop[c].Effect` silently.

For now, we will copmute them separately.

### When Its Own Effect Row Blocks Itself

It's still possible though, with this example:

```ray
pub struct HoldEff[e: Effect]:
    pass


# make HoldEff's effect the same as the effect of the `f` body
fn fixes(h: &HoldEff[e], f: def() \ e):
    pass


fn doSomething(_: &a):
    pass


def twisted():
    let h = HoldEff{}                # : HoldEff[?h]
    let f = () -> doSomething(h.&)   # : def() \ ?f
    
    # now `?h` and `?f` must be equal, which is `?h < ?f` and `?f < ?h`
    fixes(h, f)
```

Here, the closure `f` captures `h` that has a type of `HoldEff[?h]`, where the
effect `?h` has the effect of the `f` itself flowing into it. 

## Drop Instance Requires Agreement Predicates

Since `Drop` can performs multiple effects, it will inevitably require that the
effects agree with each other. For instance, consider this example:

```ray
pub struct Emit[a]:
  value: a


inst DropEmit[a] for Drop[Emit[a]]:
  type Effect = Say[a]

  fn drop(self: Emit[a]) \ this.Effect:
    Say.say(self.value)
    core.NoDrop { value = move self }
```

Interestingly, if we have a tuple of `(Emit[a], Emit[b])`, then the drop of the
tuple will perform `Say[a] + Say[b]`, which inherently requires 
`Say[a] ~ Say[b]`.

### Generated ADT Drop Instance