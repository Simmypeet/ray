///
/// The example programs, written with `Dsl`. The comment above each one is its Ray source.
///
mod Examples {

    use Dsl.{n, ap, int32, bool, unit, refTo, fnTy, none, labels, plus, minus, proj}
    use Dsl.{tyParam, effParam, ltParam, co, contra}
    use Dsl.{sig, generic, taking, returning, performing, given, defn, op, simpleEffect, inst, requiring, defining, implementing}
    use Dsl.{v, call, perform, performAt, seq, thunk, handle, handleAt, on, probe, borrow}

    // -- shared declarations ---------------------------------------------------------------

    /// eff FileSystem { def op() }      eff Network { def op() }
    pub def io(): List[Decl] = simpleEffect("FileSystem", "op") :: simpleEffect("Network", "op") :: Nil

    /// eff Yield[+t] { def yield(value: t) }
    pub def yielding(): Decl = Decl.Effect("Yield", co(tyParam("t")) :: Nil, op("yield", n("t") :: Nil, unit()) :: Nil)

    /// eff Log[+'a] { def log(message: &'a int32) }
    pub def logging(): Decl = Decl.Effect("Log", co(ltParam("a")) :: Nil, op("log", refTo("a", int32()) :: Nil, unit()) :: Nil)

    /// eff State[s] { def get(): s }
    pub def state(): Decl = Decl.Effect("State", tyParam("s") :: Nil, op("get", Nil, n("s")) :: Nil)

    /// def diverge[t]() -> t = diverge()         an expression of any type
    pub def diverge(): Decl =
        defn(sig("diverge") |> generic(tyParam("t") :: Nil) |> returning(n("t")), call("diverge", Nil))

    pub def yieldOf(t: Ty): Ty = ap("Yield", t :: Nil)

    pub def thunkTy(row: Ty): Ty = fnTy(Nil, unit(), row)

    // -- 1. the challenge: two associated effects ------------------------------------------

    pub def effOf(t: Ty): Ty = proj("Reader", t :: Nil, "Eff")

    pub def pairOf(a: Ty, b: Ty): Ty = ap("Pair", a :: b :: Nil)

    ///     pub trait Reader[a]:
    ///         type Eff: Effect
    ///         def read(self: a) -> int32 \ this.Eff
    ///
    ///     pub inst FileReader for Reader[File]:            type Eff = {FileSystem}
    ///     pub inst NetworkReader for Reader[Socket]:       type Eff = {Network}
    ///
    ///     pub inst CombineReaders for Reader[Pair[a, b]] given (rA: Reader[a], rB: Reader[b]):
    ///         type Eff = rA.Eff + rB.Eff
    ///
    ///         def read(self: Pair[a, b]) -> int32 \ this.Eff:
    ///             rA.read(first(self))
    ///             rB.read(second(self))
    pub def readers(): List[Decl] =
        let read = sig("read") |> taking(("self", n("a")) :: Nil) |> returning(int32()) |> performing(effOf(n("a")));
        let ab = tyParam("a") :: tyParam("b") :: Nil;
        io() ::: List#{
            diverge(),
            Decl.Trait("Reader", tyParam("a") :: Nil, { name = "Eff", params = Nil, kind = Kind.Effect } :: Nil, read :: Nil),
            Decl.Struct("File", Nil),
            Decl.Struct("Socket", Nil),
            Decl.Struct("Pair", co(tyParam("a")) :: co(tyParam("b")) :: Nil),
            defn(sig("first") |> generic(ab) |> taking(("p", pairOf(n("a"), n("b"))) :: Nil) |> returning(n("a")), call("diverge", Nil)),
            defn(sig("second") |> generic(ab) |> taking(("p", pairOf(n("a"), n("b"))) :: Nil) |> returning(n("b")), call("diverge", Nil)),
            Decl.Inst(inst("FileReader", Nil, "Reader", n("File") :: Nil)
                |> defining("Eff", labels(n("FileSystem") :: Nil))
                |> implementing("read", seq(perform("FileSystem", "op", Nil) :: Expr.Int(0) :: Nil))),
            Decl.Inst(inst("NetworkReader", Nil, "Reader", n("Socket") :: Nil)
                |> defining("Eff", labels(n("Network") :: Nil))
                |> implementing("read", seq(perform("Network", "op", Nil) :: Expr.Int(0) :: Nil))),
            Decl.Inst(inst("CombineReaders", ab, "Reader", pairOf(n("a"), n("b")) :: Nil)
                |> requiring(Bound.Implements("Reader", n("a") :: Nil) :: Bound.Implements("Reader", n("b") :: Nil) :: Nil)
                |> defining("Eff", plus(effOf(n("a")), effOf(n("b"))))
                |> implementing("read", seq(
                    call("Reader.read", call("first", v("self") :: Nil) :: Nil) ::
                    call("Reader.read", call("second", v("self") :: Nil) :: Nil) :: Nil)))
        }

    ///     pub def readFromReaders(readerA: a, readerB: b) given (rA: Reader[a], rB: Reader[b]) -> int32 \ row:
    ///         rA.read(readerA)
    ///         rB.read(readerB)
    pub def readFromReadersWith(row: Ty): Decl =
        defn(
            sig("readFromReaders")
                |> generic(tyParam("a") :: tyParam("b") :: Nil)
                |> taking(("readerA", n("a")) :: ("readerB", n("b")) :: Nil)
                |> returning(int32())
                |> performing(row)
                |> given(Bound.Implements("Reader", n("a") :: Nil) :: Bound.Implements("Reader", n("b") :: Nil) :: Nil),
            seq(call("Reader.read", v("readerA") :: Nil) :: call("Reader.read", v("readerB") :: Nil) :: Nil)
        )

    /// The motivating example: `\ rA.Eff + rB.Eff`, and its callers.
    pub def challenge(): List[Decl] = readers() ::: List#{
        readFromReadersWith(plus(effOf(n("a")), effOf(n("b")))),
        // def fileAndSocket(file: File, socket: Socket) -> int32 \ {FileSystem, Network}: readFromReaders(file, socket)
        defn(
            sig("fileAndSocket")
                |> taking(("file", n("File")) :: ("socket", n("Socket")) :: Nil)
                |> returning(int32())
                |> performing(labels(n("FileSystem") :: n("Network") :: Nil)),
            probe("call", call("readFromReaders", v("file") :: v("socket") :: Nil))
        ),
        // def twoFiles(x: File, y: File) -> int32 \ {FileSystem}: readFromReaders(x, y)
        defn(
            sig("twoFiles")
                |> taking(("x", n("File")) :: ("y", n("File")) :: Nil)
                |> returning(int32())
                |> performing(labels(n("FileSystem") :: Nil)),
            probe("call", call("readFromReaders", v("x") :: v("y") :: Nil))
        ),
        // def onlyFile(x: File) -> int32 \ {FileSystem}: FileReader.read(x)         no widening: just `FileSystem`
        defn(
            sig("onlyFile") |> taking(("x", n("File")) :: Nil) |> returning(int32()) |> performing(labels(n("FileSystem") :: Nil)),
            probe("call", call("Reader.read", v("x") :: Nil))
        ),
        // def viaPair(p: Pair[File, Socket]) -> int32 \ {FileSystem, Network}: CombineReaders.read(p)
        defn(
            sig("viaPair")
                |> taking(("p", pairOf(n("File"), n("Socket"))) :: Nil)
                |> returning(int32())
                |> performing(labels(n("FileSystem") :: n("Network") :: Nil)),
            probe("call", call("Reader.read", v("p") :: Nil))
        ),
        // def readPair(p: Pair[a, b]) given (Reader[a], Reader[b]) -> int32 \ Reader[Pair[a, b]].Eff: Reader.read(p)
        defn(
            sig("readPair")
                |> generic(tyParam("a") :: tyParam("b") :: Nil)
                |> taking(("p", pairOf(n("a"), n("b"))) :: Nil)
                |> returning(int32())
                |> performing(effOf(pairOf(n("a"), n("b"))))
                |> given(Bound.Implements("Reader", n("a") :: Nil) :: Bound.Implements("Reader", n("b") :: Nil) :: Nil),
            probe("call", call("Reader.read", v("p") :: Nil))
        )
    }

    /// `readFromReaders` declared with one of the two rows only.
    pub def challengeMissing(): List[Decl] = readers() ::: (readFromReadersWith(effOf(n("a"))) :: Nil)

    // -- 2. two row variables --------------------------------------------------------------

    ///     def compose(left: def() -> () \ a, right: def() -> () \ b) -> () \ a + b:
    ///         left()
    ///         right()
    ///
    ///     def useCompose() \ {FileSystem, Network}:
    ///         compose(() -> FileSystem.op(), () -> Network.op())
    pub def compose(): List[Decl] = io() ::: List#{
        defn(
            sig("compose")
                |> generic(effParam("a") :: effParam("b") :: Nil)
                |> taking(("left", thunkTy(n("a"))) :: ("right", thunkTy(n("b"))) :: Nil)
                |> performing(plus(n("a"), n("b"))),
            seq(Expr.Apply(v("left"), Nil) :: Expr.Apply(v("right"), Nil) :: Nil)
        ),
        defn(
            sig("useCompose") |> performing(labels(n("FileSystem") :: n("Network") :: Nil)),
            probe("call", call("compose",
                probe("left", thunk(perform("FileSystem", "op", Nil))) ::
                probe("right", thunk(perform("Network", "op", Nil))) :: Nil))
        ),
        // def forward(f: def() -> () \ c, g: def() -> () \ d) \ c + d: compose(f, g)
        defn(
            sig("forward")
                |> generic(effParam("c") :: effParam("d") :: Nil)
                |> taking(("f", thunkTy(n("c"))) :: ("g", thunkTy(n("d"))) :: Nil)
                |> performing(plus(n("c"), n("d"))),
            probe("call", call("compose", v("f") :: v("g") :: Nil))
        )
    }

    ///     def bad(f: def() -> () \ a) \ b:
    ///         f()
    pub def opaqueMismatch(): List[Decl] = List#{
        defn(
            sig("bad")
                |> generic(effParam("a") :: effParam("b") :: Nil)
                |> taking(("f", thunkTy(n("a"))) :: Nil)
                |> performing(n("b")),
            Expr.Apply(v("f"), Nil)
        )
    }

    // -- 3. a handler around a callback: the residual is a difference ----------------------

    /// eff Transform { def transform(x: int32): int32 }      eff Left { def op() }
    pub def transform(): List[Decl] = List#{
        Decl.Effect("Transform", Nil, op("transform", int32() :: Nil, int32()) :: Nil),
        simpleEffect("Left", "op")
    }

    ///     def handleTransform(callback: def() -> int32 \ param) -> int32 \ row:
    ///         run:
    ///             callback()
    ///         with Transform:
    ///             def transform(x): x
    pub def handleTransformWith(param: Ty, row: Ty): Decl =
        defn(
            sig("handleTransform")
                |> generic(effParam("e") :: Nil)
                |> taking(("callback", fnTy(Nil, int32(), param)) :: Nil)
                |> returning(int32())
                |> performing(row),
            handle(Expr.Apply(v("callback"), Nil), "Transform", on("transform", "x" :: Nil, v("x")) :: Nil)
        )

    ///     def useTransform() \ {Left}:
    ///         handleTransform(() -> { Left.op(); Transform.transform(1) })
    pub def useTransform(): Decl =
        defn(
            sig("useTransform") |> performing(labels(n("Left") :: Nil)),
            seq(probe("call", call("handleTransform",
                probe("callback", thunk(seq(perform("Left", "op", Nil) :: perform("Transform", "transform", Expr.Int(1) :: Nil) :: Nil))) :: Nil))
                :: Expr.Unit :: Nil)
        )

    ///     def useNothing() \ {}:
    ///         handleTransform(() -> 1)
    pub def useNothing(): Decl =
        defn(
            sig("useNothing"),
            seq(probe("call", call("handleTransform", probe("callback", thunk(Expr.Int(1))) :: Nil)) :: Expr.Unit :: Nil)
        )

    /// Flix style: `callback: def() -> int32 \ e`, and the function performs `e - Transform`.
    pub def handleTransform(): List[Decl] =
        transform() ::: List#{handleTransformWith(n("e"), minus(n("e"), n("Transform"))), useTransform(), useNothing()}

    /// The callback is written `{Transform} + e`, and the function performs `e`. `e` may have
    /// `Transform` too: the handler takes it either way.
    pub def handleTransformRest(): List[Decl] =
        transform() ::: List#{handleTransformWith(plus(labels(n("Transform") :: Nil), n("e")), n("e")), useTransform(), useNothing()}

    /// Declared `\ {}`: what the callback performs besides `Transform` is not allowed.
    pub def handleTransformForgets(): List[Decl] =
        transform() ::: List#{handleTransformWith(n("e"), none())}

    // -- 4. a handler and an opaque row ----------------------------------------------------

    ///     trait Source[s]:
    ///         type Eff: Effect
    ///         def pump(self: s) \ this.Eff
    pub def source(): List[Decl] =
        let pump = sig("pump") |> taking(("self", n("s")) :: Nil) |> performing(srcEff());
        List#{
            yielding(),
            Decl.Trait("Source", tyParam("s") :: Nil, { name = "Eff", params = Nil, kind = Kind.Effect } :: Nil, pump :: Nil)
        }

    pub def srcEff(): Ty = proj("Source", n("s") :: Nil, "Eff")

    ///     def collectInts(source: s) given (src: Source[s]) \ src.Eff - Yield[int32]:
    ///         run:
    ///             src.pump(source)
    ///         with Yield[int32]:
    ///             def yield(value): ()
    ///
    /// `Yield[int32]` is plain: whatever `src.Eff` turns out to be, its `Yield[int32]` is this one.
    pub def collectInts(): List[Decl] = source() ::: List#{
        defn(
            sig("collectInts")
                |> generic(tyParam("s") :: Nil)
                |> taking(("source", n("s")) :: Nil)
                |> performing(minus(srcEff(), yieldOf(int32())))
                |> given(Bound.Implements("Source", n("s") :: Nil) :: Nil),
            handleAt(probe("pump", call("Source.pump", v("source") :: Nil)), "Yield", int32() :: Nil, on("yield", "value" :: Nil, Expr.Unit) :: Nil)
        ),
        // struct Counter      inst Counting for Source[Counter]:  type Eff = {Yield[int32], FileSystem}
        simpleEffect("FileSystem", "op"),
        Decl.Struct("Counter", Nil),
        Decl.Inst(inst("Counting", Nil, "Source", n("Counter") :: Nil)
            |> defining("Eff", labels(yieldOf(int32()) :: n("FileSystem") :: Nil))
            |> implementing("pump", seq(perform("Yield", "yield", Expr.Int(1) :: Nil) :: perform("FileSystem", "op", Nil) :: Nil))),
        // def count(c: Counter) \ {FileSystem}: collectInts(c)
        defn(
            sig("count") |> taking(("c", n("Counter")) :: Nil) |> performing(labels(n("FileSystem") :: Nil)),
            probe("call", call("collectInts", v("c") :: Nil))
        )
    }

    ///     def collectRefs(out: &'l int32, source: s) given (src: Source[s]) \ src.Eff - Yield[&'l int32] where bounds:
    ///         run:
    ///             src.pump(source)
    ///         with Yield[&'l int32]:
    ///             def yield(value): ...           # may keep `value` for 'l
    pub def collectRefsWith(bounds: List[Bound]): List[Decl] =
        let handled = yieldOf(refTo("l", int32()));
        source() ::: List#{
            defn(
                sig("collectRefs")
                    |> generic(ltParam("l") :: tyParam("s") :: Nil)
                    |> taking(("out", refTo("l", int32())) :: ("source", n("s")) :: Nil)
                    |> performing(minus(srcEff(), handled))
                    |> given(Bound.Implements("Source", n("s") :: Nil) :: bounds),
                handleAt(call("Source.pump", v("source") :: Nil), "Yield", refTo("l", int32()) :: Nil, on("yield", "value" :: Nil, Expr.Unit) :: Nil)
            )
        }

    /// Nothing says at which lifetime the source yields its references.
    pub def collectRefsUnsafe(): List[Decl] = collectRefsWith(Nil)

    /// `where (src.Eff ~ {Yield[&'l int32]})`: if the source yields references, it yields them at `'l`.
    pub def collectRefsAgreed(): List[Decl] =
        collectRefsWith(Bound.Agree(srcEff(), labels(yieldOf(refTo("l", int32())) :: Nil)) :: Nil) ::: List#{
            // struct Lines[+'x]      inst LinesSource['x] for Source[Lines['x]]:  type Eff = {Yield[&'x int32]}
            Decl.Struct("Lines", co(ltParam("x")) :: Nil),
            Decl.Inst(inst("LinesSource", ltParam("x") :: Nil, "Source", ap("Lines", Dsl.lt("x") :: Nil) :: Nil)
                |> defining("Eff", labels(yieldOf(refTo("x", int32())) :: Nil))
                |> implementing("pump", Expr.Unit)),
            // def gather(out: &'p int32, lines: Lines['q]) \ {} where ('q: 'p): collectRefs(out, lines)
            defn(
                sig("gather")
                    |> generic(ltParam("p") :: ltParam("q") :: Nil)
                    |> taking(("out", refTo("p", int32())) :: ("lines", ap("Lines", Dsl.lt("q") :: Nil)) :: Nil)
                    |> given(Bound.Outlives("q", "p") :: Nil),
                probe("call", call("collectRefs", v("out") :: v("lines") :: Nil))
            )
        }

    // -- 5. a handler whose label has a type parameter -------------------------------------

    ///     def drain[t](f: def() -> () \ {Yield[t]} + e) \ e - Yield[t]:
    ///         run:
    ///             f()
    ///         with Yield[t]:
    ///             def yield(value): ()
    ///
    /// The signature writes `{Yield[t]} + e`, so it implies `e ~ {Yield[t]}`.
    pub def drainWith(param: Ty): Decl =
        defn(
            sig("drain")
                |> generic(tyParam("t") :: effParam("e") :: Nil)
                |> taking(("f", thunkTy(param)) :: Nil)
                |> performing(minus(n("e"), yieldOf(n("t")))),
            handleAt(Expr.Apply(v("f"), Nil), "Yield", n("t") :: Nil, on("yield", "value" :: Nil, Expr.Unit) :: Nil)
        )

    pub def drain(): List[Decl] = yielding() :: io() ::: List#{
        drainWith(plus(labels(yieldOf(n("t")) :: Nil), n("e"))),
        // def useDrain() \ {FileSystem}: drain(() -> { Yield.yield(1); FileSystem.op() })
        defn(
            sig("useDrain") |> performing(labels(n("FileSystem") :: Nil)),
            probe("call", call("drain", probe("f", thunk(seq(perform("Yield", "yield", Expr.Int(1) :: Nil) :: perform("FileSystem", "op", Nil) :: Nil))) :: Nil))
        )
    }

    /// The parameter is written `e` alone: nothing relates the `Yield[t]` of `e` to the handler's.
    pub def drainUnsafe(): List[Decl] = yielding() :: (drainWith(n("e")) :: Nil)

    ///     def tee[t](f: def() -> () \ {Yield[t]}) \ {Yield[int32]} - Yield[t]:
    ///         run:
    ///             f()
    ///             Yield[int32].yield(1)
    ///         with Yield[t]:
    ///             def yield(value): ()
    ///
    /// `Yield[int32]` is neither the same as `Yield[t]` nor apart from it. The row says so:
    /// the function yields integers unless `t` is `int32`.
    pub def tee(): List[Decl] = List#{
        yielding(),
        defn(
            sig("tee")
                |> generic(tyParam("t") :: Nil)
                |> taking(("f", thunkTy(labels(yieldOf(n("t")) :: Nil))) :: Nil)
                |> performing(minus(labels(yieldOf(int32()) :: Nil), yieldOf(n("t")))),
            handleAt(
                seq(Expr.Apply(v("f"), Nil) :: performAt("Yield", int32() :: Nil, "yield", Expr.Int(1) :: Nil) :: Nil),
                "Yield", n("t") :: Nil, on("yield", "value" :: Nil, Expr.Unit) :: Nil)
        ),
        // def teeBool() \ {Yield[int32]}: tee[bool](() -> Yield.yield(true))
        defn(
            sig("teeBool") |> performing(labels(yieldOf(int32()) :: Nil)),
            probe("call", Expr.Call("tee", bool() :: Nil, thunk(perform("Yield", "yield", Expr.Bool(true) :: Nil)) :: Nil))
        ),
        // def teeInt() \ {}: tee[int32](() -> Yield.yield(2))
        defn(
            sig("teeInt"),
            probe("call", Expr.Call("tee", int32() :: Nil, thunk(perform("Yield", "yield", Expr.Int(2) :: Nil)) :: Nil))
        )
    }

    // -- 6. lifetimes ----------------------------------------------------------------------

    ///     def logBoth(a: &'x int32, b: &'y int32) \ {Log['z]} where bounds:
    ///         Log.log(a)
    ///         Log.log(b)
    pub def logBoth(bounds: List[Bound]): List[Decl] = List#{
        logging(),
        defn(
            sig("logBoth")
                |> generic(ltParam("x") :: ltParam("y") :: ltParam("z") :: Nil)
                |> taking(("a", refTo("x", int32())) :: ("b", refTo("y", int32())) :: Nil)
                |> performing(labels(ap("Log", Dsl.lt("z") :: Nil) :: Nil))
                |> given(bounds),
            seq(perform("Log", "log", v("a") :: Nil) :: perform("Log", "log", v("b") :: Nil) :: Nil)
        )
    }

    ///     struct LogReader[+'a]
    ///     inst LogReaderInst['a] for Reader[LogReader['a]]:  type Eff = {Log['a]}
    ///
    ///     def readLogs(x: LogReader['p], y: LogReader['q]) -> int32 \ {Log['r]} where bounds:
    ///         readFromReaders(x, y)
    ///
    /// The two readers log at two lifetimes. `rA.Eff + rB.Eff` needs them to agree, and the call
    /// makes them agree by taking both readers at one shorter lifetime.
    pub def logReaders(bounds: List[Bound]): List[Decl] = readers() ::: List#{
        logging(),
        Decl.Struct("LogReader", co(ltParam("a")) :: Nil),
        Decl.Inst(inst("LogReaderInst", ltParam("a") :: Nil, "Reader", ap("LogReader", Dsl.lt("a") :: Nil) :: Nil)
            |> defining("Eff", labels(ap("Log", Dsl.lt("a") :: Nil) :: Nil))
            |> implementing("read", Expr.Int(0))),
        readFromReadersWith(plus(effOf(n("a")), effOf(n("b")))),
        defn(
            sig("readLogs")
                |> generic(ltParam("p") :: ltParam("q") :: ltParam("r") :: Nil)
                |> taking(("x", ap("LogReader", Dsl.lt("p") :: Nil)) :: ("y", ap("LogReader", Dsl.lt("q") :: Nil)) :: Nil)
                |> returning(int32())
                |> performing(labels(ap("Log", Dsl.lt("r") :: Nil) :: Nil))
                |> given(bounds),
            probe("call", call("readFromReaders", v("x") :: v("y") :: Nil))
        )
    }

    ///     def twice(f: def() -> () \ {Log['p]}, g: def() -> () \ {Log['q]}) \ {Log['p]} + {Log['q]}:
    ///         f()
    ///         g()
    ///
    /// One row, one label for `Log`: the signature implies `'p = 'q`.
    pub def declaredTwice(): List[Decl] = List#{
        logging(),
        defn(
            sig("twice")
                |> generic(ltParam("p") :: ltParam("q") :: Nil)
                |> taking(("f", thunkTy(labels(ap("Log", Dsl.lt("p") :: Nil) :: Nil))) :: ("g", thunkTy(labels(ap("Log", Dsl.lt("q") :: Nil) :: Nil))) :: Nil)
                |> performing(plus(labels(ap("Log", Dsl.lt("p") :: Nil) :: Nil), labels(ap("Log", Dsl.lt("q") :: Nil) :: Nil))),
            seq(Expr.Apply(v("f"), Nil) :: Expr.Apply(v("g"), Nil) :: Nil)
        )
    }

    /// eff Ask[-'a] { def ask(): &'a int32 }
    ///
    ///     def askFor() -> &'x int32 \ {Ask['z]} where bounds:
    ///         Ask.ask()
    pub def contravariantEffect(bounds: List[Bound]): List[Decl] = List#{
        Decl.Effect("Ask", contra(ltParam("a")) :: Nil, op("ask", Nil, refTo("a", int32())) :: Nil),
        defn(
            sig("askFor")
                |> generic(ltParam("x") :: ltParam("z") :: Nil)
                |> returning(refTo("x", int32()))
                |> performing(labels(ap("Ask", Dsl.lt("z") :: Nil) :: Nil))
                |> given(bounds),
            perform("Ask", "ask", Nil)
        )
    }

    // -- 7. closures -----------------------------------------------------------------------

    ///     def branches(c: bool) \ {}:
    ///         let f = if c: () -> FileSystem.op() else: () -> Network.op()
    ///
    /// The two closures have one type, so one row: each is given the row `{FileSystem, Network}`.
    pub def closureBranches(): List[Decl] = io() ::: List#{
        defn(
            sig("branches") |> taking(("c", bool()) :: Nil),
            seq(probe("f", Expr.If(v("c"), thunk(perform("FileSystem", "op", Nil)), thunk(perform("Network", "op", Nil)))) :: Expr.Unit :: Nil)
        )
    }

    ///     def nested() \ {Network}:
    ///         let outer = () ->
    ///             run:
    ///                 FileSystem.op()
    ///                 Network.op()
    ///             with FileSystem:
    ///                 def op(): ()
    ///         outer()
    pub def closureHandles(): List[Decl] = io() ::: List#{
        defn(
            sig("nested") |> performing(labels(n("Network") :: Nil)),
            Expr.Let("outer",
                probe("outer", thunk(handle(
                    seq(perform("FileSystem", "op", Nil) :: perform("Network", "op", Nil) :: Nil),
                    "FileSystem", on("op", Nil, Expr.Unit) :: Nil))),
                Expr.Apply(v("outer"), Nil))
        )
    }

    ///     def generic(f: def() -> () \ a, g: def() -> () \ b) \ a + b:
    ///         let both = () -> { f(); g() }
    ///         both()
    pub def closureOfAtoms(row: Ty): List[Decl] = List#{
        defn(
            sig("generic")
                |> generic(effParam("a") :: effParam("b") :: Nil)
                |> taking(("f", thunkTy(n("a"))) :: ("g", thunkTy(n("b"))) :: Nil)
                |> performing(row),
            Expr.Let("both",
                probe("both", thunk(seq(Expr.Apply(v("f"), Nil) :: Expr.Apply(v("g"), Nil) :: Nil))),
                Expr.Apply(v("both"), Nil))
        )
    }

    // -- 8. deciding labels ----------------------------------------------------------------

    pub def intsAndBools(): Ty = labels(yieldOf(int32()) :: yieldOf(bool()) :: Nil)

    ///     def pick() \ {Yield[int32], Yield[bool]}:
    ///         Yield.yield(diverge())          # `Yield[int32]` or `Yield[bool]`?
    pub def pickAmbiguous(): List[Decl] = List#{
        yielding(), diverge(),
        defn(sig("pick") |> performing(intsAndBools()), perform("Yield", "yield", call("diverge", Nil) :: Nil))
    }

    ///     def pick() \ {Yield[int32], Yield[bool]}:
    ///         Yield[bool].yield(diverge())
    pub def pickWritten(): List[Decl] = List#{
        yielding(), diverge(),
        defn(sig("pick") |> performing(intsAndBools()), performAt("Yield", bool() :: Nil, "yield", probe("arg", call("diverge", Nil)) :: Nil))
    }

    ///     def declared() \ {State[int32]}:
    ///         State.get()                     # the signature has one candidate
    pub def ceilingForces(): List[Decl] = List#{
        state(),
        defn(
            sig("declared") |> performing(labels(ap("State", int32() :: Nil) :: Nil)),
            seq(probe("get", perform("State", "get", Nil)) :: Expr.Unit :: Nil)
        )
    }

    ///     def nearest():
    ///         run:
    ///             run:
    ///                 State.get()             # nothing determines the argument of `State`
    ///             with State[int32]: ...
    ///         with State[bool]: ...
    pub def nearestHandler(): List[Decl] = List#{
        state(),
        defn(
            sig("nearest"),
            handleAt(
                handleAt(
                    seq(probe("get", perform("State", "get", Nil)) :: Expr.Unit :: Nil),
                    "State", int32() :: Nil, on("get", Nil, Expr.Int(0)) :: Nil),
                "State", bool() :: Nil, on("get", Nil, Expr.Bool(true)) :: Nil)
        )
    }

    ///     def flags() \ {Yield[int32]}:
    ///         run:
    ///             Yield.yield(1)
    ///             Yield.yield(true)
    ///         with Yield[bool]:
    ///             def yield(value): ()
    pub def twoInstantiations(): List[Decl] = List#{
        yielding(),
        defn(
            sig("flags") |> performing(labels(yieldOf(int32()) :: Nil)),
            handleAt(
                seq(perform("Yield", "yield", Expr.Int(1) :: Nil) :: perform("Yield", "yield", Expr.Bool(true) :: Nil) :: Nil),
                "Yield", bool() :: Nil, on("yield", "value" :: Nil, Expr.Unit) :: Nil)
        )
    }

    // -- 9. two unknowns in one union: an annotation is needed -----------------------------

    ///     def split(f: def() -> () \ a + b) \ a + b:
    ///         f()
    ///
    ///     def useSplit() \ {FileSystem, Network}:
    ///         split[targs](() -> { FileSystem.op(); Network.op() })
    pub def twoRests(targs: List[Ty]): List[Decl] = io() ::: List#{
        defn(
            sig("split")
                |> generic(effParam("a") :: effParam("b") :: Nil)
                |> taking(("f", thunkTy(plus(n("a"), n("b")))) :: Nil)
                |> performing(plus(n("a"), n("b"))),
            Expr.Apply(v("f"), Nil)
        ),
        defn(
            sig("useSplit") |> performing(labels(n("FileSystem") :: n("Network") :: Nil)),
            probe("call", Expr.Call("split", targs, thunk(seq(perform("FileSystem", "op", Nil) :: perform("Network", "op", Nil) :: Nil)) :: Nil))
        )
    }

    // -- 10. instances with rows in their heads --------------------------------------------

    ///     trait Runner[e: Effect]:
    ///         def go() \ e
    ///
    ///     inst Pure for Runner[{}]
    ///     inst WithIO[e] for Runner[{IO} + e]
    ///     inst Any[e] for Runner[e]
    pub def runners(): List[Decl] = List#{
        simpleEffect("IO", "op"),
        simpleEffect("Net", "op"),
        Decl.Trait("Runner", effParam("e") :: Nil, Nil, (sig("go") |> performing(n("e"))) :: Nil),
        Decl.Inst(inst("Pure", Nil, "Runner", none() :: Nil) |> implementing("go", Expr.Unit)),
        Decl.Inst(inst("WithIO", effParam("e") :: Nil, "Runner", plus(labels(n("IO") :: Nil), n("e")) :: Nil)
            |> implementing("go", perform("IO", "op", Nil))),
        Decl.Inst(inst("Any", effParam("e") :: Nil, "Runner", n("e") :: Nil) |> implementing("go", Expr.Unit))
    }

    ///     def runIO() \ {IO, Net}: Runner[{IO, Net}].go()
    ///     def runOpaque(f: def() -> () \ x) \ {IO} + x: Runner[{IO} + x].go()
    pub def chooseRunner(): List[Decl] = runners() ::: List#{
        defn(
            sig("runIO") |> performing(labels(n("IO") :: n("Net") :: Nil)),
            probe("call", Expr.Call("Runner.go", labels(n("IO") :: n("Net") :: Nil) :: Nil, Nil))
        ),
        defn(
            sig("runOpaque")
                |> generic(effParam("x") :: Nil)
                |> taking(("f", thunkTy(n("x"))) :: Nil)
                |> performing(plus(labels(n("IO") :: Nil), n("x"))),
            probe("call", Expr.Call("Runner.go", plus(labels(n("IO") :: Nil), n("x")) :: Nil, Nil))
        )
    }

    /// inst Two[a, b] for Runner[a + b]
    pub def headTwoRests(): List[Decl] = runners() ::: List#{
        Decl.Inst(inst("Two", effParam("a") :: effParam("b") :: Nil, "Runner", plus(n("a"), n("b")) :: Nil))
    }

    /// inst Guard[e] for Runner[e - IO]
    pub def headGuarded(): List[Decl] = runners() ::: List#{
        Decl.Inst(inst("Guard", effParam("e") :: Nil, "Runner", minus(n("e"), n("IO")) :: Nil))
    }

    // -- the list --------------------------------------------------------------------------

    pub def all(): List[(String, List[Decl])] = List#{
        ("1. the challenge: rA.Eff + rB.Eff", challenge()),
        ("1b. declared with one of the two rows only", challengeMissing()),
        ("2. two row variables", compose()),
        ("2b. an opaque row is not another", opaqueMismatch()),
        ("3. a handler around a callback: e - Transform", handleTransform()),
        ("3b. the callback written {Transform} + e", handleTransformRest()),
        ("3c. the residual is forgotten", handleTransformForgets()),
        ("4. a handler takes a plain label out of an opaque row", collectInts()),
        ("4b. a handler with a lifetime and an opaque row", collectRefsUnsafe()),
        ("4c. ... with src.Eff ~ {Yield[&'l int32]}", collectRefsAgreed()),
        ("5. a handler generic in its label: {Yield[t]} + e", drain()),
        ("5b. ... written e alone", drainUnsafe()),
        ("5c. a label that may or may not be the handled one", tee()),
        ("6. lifetimes: 'x: 'z and 'y: 'z are needed", logBoth(Nil)),
        ("6b. ... and given", logBoth(Bound.Outlives("x", "z") :: Bound.Outlives("y", "z") :: Nil)),
        ("6c. two readers at two lifetimes", logReaders(Bound.Outlives("p", "r") :: Bound.Outlives("q", "r") :: Nil)),
        ("6d. ... without 'p: 'r and 'q: 'r", logReaders(Nil)),
        ("6e. one label declared at two lifetimes", declaredTwice()),
        ("7. two closures of one type", closureBranches()),
        ("7b. a closure that handles", closureHandles()),
        ("7c. a closure over two opaque rows", closureOfAtoms(plus(n("a"), n("b")))),
        ("8. an operation with two candidates", pickAmbiguous()),
        ("8b. the nearest handler", nearestHandler()),
        ("9. two unknowns in one union", twoRests(Nil)),
        ("9b. ... with the arguments written", twoRests(labels(n("FileSystem") :: Nil) :: labels(n("Network") :: Nil) :: Nil)),
        ("10. instances with rows in their heads", chooseRunner())
    }

}
