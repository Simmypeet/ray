///
/// Whole programs: the examples of `Examples`, with what the checker makes of each.
///
mod TestPrograms {

    use Assert.{assertEq, assertTrue}
    use Checked.{tags, rowOf, typeOf}
    use Dsl.{n, labels, plus, none}

    pub def check(decls: List[Decl]): Checked = Check.program(decls)

    pub def accepted(c: Checked): Unit \ Assert = assertEq(expected = (Nil: List[String]), tags(c))

    // -- 1. composing opaque rows ----------------------------------------------------------

    @Test
    pub def theChallenge(): Unit \ Assert =
        let c = check(Examples.challenge());
        accepted(c);
        // At a call the two projections reduce and the rows are merged: one handler per instance.
        assertEq(expected = "{FileSystem, Network}", rowOf("fileAndSocket.call", c));
        assertEq(expected = "{FileSystem}", rowOf("twoFiles.call", c));
        // Nothing is widened: reading a file performs `FileSystem` and nothing else.
        assertEq(expected = "{FileSystem}", rowOf("onlyFile.call", c));
        // The instance for pairs defines `Eff` as a union, and a projection through it reduces to that union.
        assertEq(expected = "{FileSystem, Network}", rowOf("viaPair.call", c));
        assertEq(expected = "Reader[a].Eff + Reader[b].Eff", rowOf("readPair.call", c))

    @Test
    pub def whatTheUnionImplies(): Unit \ Assert =
        let env = Check.environment(Examples.challenge());
        // `rA.Eff + rB.Eff` implies that the two rows agree. Callers prove it; the body assumes it.
        assertEq(expected = "Reader[a], Reader[b], Reader[a].Eff ~ Reader[b].Eff", Lab.bounds(env, "readFromReaders"));
        assertEq(expected = "Reader[a], Reader[b], Reader[a].Eff ~ Reader[b].Eff", Lab.instBounds(env, "CombineReaders"));
        // A row is reduced before its bounds are read off: `Reader[Pair[a, b]].Eff` implies the same.
        assertEq(expected = "Reader[a], Reader[b], Reader[a].Eff ~ Reader[b].Eff", Lab.bounds(env, "readPair"))

    @Test
    pub def oneOfTheTwoRowsIsNotEnough(): Unit \ Assert =
        assertEq(expected = "NotAllowed" :: Nil, tags(check(Examples.challengeMissing())))

    @Test
    pub def twoRowVariables(): Unit \ Assert =
        let c = check(Examples.compose());
        accepted(c);
        // Each closure keeps the row of its own body. The call performs both.
        assertEq(expected = "def() -> unit \\ {FileSystem}", typeOf("useCompose.left", c));
        assertEq(expected = "def() -> unit \\ {Network}", typeOf("useCompose.right", c));
        assertEq(expected = "{FileSystem, Network}", rowOf("useCompose.call", c));
        // A generic caller passes the agreement on: its own signature implies it.
        assertEq(expected = "c + d", rowOf("forward.call", c));
        assertEq(expected = "a ~ b", Lab.bounds(Check.environment(Examples.compose()), "compose"))

    @Test
    pub def opaqueRowIsNotAnother(): Unit \ Assert =
        assertEq(expected = "NotAllowed" :: Nil, tags(check(Examples.opaqueMismatch())))

    // -- 3. handlers and differences -------------------------------------------------------

    @Test
    pub def theResidualIsADifference(): Unit \ Assert =
        let c = check(Examples.handleTransform());
        accepted(c);
        // `e` is the row of the closure, and the call performs `e - Transform`.
        assertEq(expected = "def() -> int32 \\ {Left, Transform}", typeOf("useTransform.callback", c));
        assertEq(expected = "{Left}", rowOf("useTransform.call", c));
        // A callback that performs nothing is passed as it is.
        assertEq(expected = "def() -> int32 \\ {}", typeOf("useNothing.callback", c));
        assertEq(expected = "{}", rowOf("useNothing.call", c));
        // `Transform` is plain, so the signature needs no bound.
        assertEq(expected = "", Lab.bounds(Check.environment(Examples.handleTransform()), "handleTransform"))

    @Test
    pub def labelsAndRestInAParameter(): Unit \ Assert =
        let c = check(Examples.handleTransformRest());
        accepted(c);
        assertEq(expected = "{Left}", rowOf("useTransform.call", c));
        // The closure is given the row the parameter asks for: it has `Transform` even if it never performs it.
        assertEq(expected = "def() -> int32 \\ {Transform}", typeOf("useNothing.callback", c))

    @Test
    pub def theResidualCannotBeForgotten(): Unit \ Assert =
        assertEq(expected = "NotAllowed" :: Nil, tags(check(Examples.handleTransformForgets())))

    // -- 4. a handler and an opaque row ----------------------------------------------------

    @Test
    pub def aPlainLabelIsTakenOutOfAnOpaqueRow(): Unit \ Assert =
        let c = check(Examples.collectInts());
        accepted(c);
        // The source is instantiated with {Yield[int32], FileSystem}: the handler takes the first.
        assertEq(expected = "{FileSystem}", rowOf("count.call", c))

    @Test
    pub def aHandlerWithALifetimeNeedsAgreement(): Unit \ Assert =
        // The handler keeps what it receives for 'l, and the source may yield at any lifetime.
        assertEq(expected = "UnsafeCapture" :: Nil, tags(check(Examples.collectRefsUnsafe())));
        // `where (src.Eff ~ {Yield[&'l int32]})`
        let c = check(Examples.collectRefsAgreed());
        accepted(c);
        assertEq(expected = "{}", rowOf("gather.call", c))

    // -- 5. labels with type parameters ----------------------------------------------------

    @Test
    pub def aHandlerGenericInItsLabel(): Unit \ Assert =
        let c = check(Examples.drain());
        accepted(c);
        assertEq(expected = "{Yield[t]} ~ e", Lab.bounds(Check.environment(Examples.drain()), "drain"));
        assertEq(expected = "def() -> unit \\ {FileSystem, Yield[int32]}", typeOf("useDrain.f", c));
        assertEq(expected = "{FileSystem}", rowOf("useDrain.call", c));
        assertEq(expected = "UnsafeCapture" :: Nil, tags(check(Examples.drainUnsafe())))

    @Test
    pub def aLabelThatMayBeTheHandledOne(): Unit \ Assert =
        let c = check(Examples.tee());
        accepted(c);
        // `{Yield[int32]} - Yield[t]` at t = bool and at t = int32.
        assertEq(expected = "{Yield[int32]}", rowOf("teeBool.call", c));
        assertEq(expected = "{}", rowOf("teeInt.call", c))

    // -- 6. lifetimes ----------------------------------------------------------------------

    @Test
    pub def labelsAreRelatedByVariance(): Unit \ Assert =
        assertEq(expected = "OutlivesNotImplied" :: "OutlivesNotImplied" :: Nil, tags(check(Examples.logBoth(Nil))));
        accepted(check(Examples.logBoth(Bound.Outlives("x", "z") :: Bound.Outlives("y", "z") :: Nil)));
        // 'x and 'y are not related to each other.
        assertEq(expected = "OutlivesNotImplied" :: Nil, tags(check(Examples.logBoth(Bound.Outlives("x", "z") :: Nil))))

    @Test
    pub def agreementIsReachedBySubtyping(): Unit \ Assert =
        // The readers log at 'p and 'q. The call takes both at one shorter lifetime, so the two
        // rows agree, and that lifetime outlives 'r.
        let c = check(Examples.logReaders(Bound.Outlives("p", "r") :: Bound.Outlives("q", "r") :: Nil));
        accepted(c);
        assertEq(expected = "{Log['_]}", rowOf("readLogs.call", c));
        // Nothing relates 'p and 'q to each other: without the bounds, each is asked to outlive 'r, no more.
        assertEq(expected = "OutlivesNotImplied" :: "OutlivesNotImplied" :: Nil, tags(check(Examples.logReaders(Nil))))

    @Test
    pub def oneLabelDeclaredTwice(): Unit \ Assert =
        accepted(check(Examples.declaredTwice()));
        assertEq(expected = "'p: 'q, 'q: 'p", Lab.bounds(Check.environment(Examples.declaredTwice()), "twice"))

    @Test
    pub def contravariantEffects(): Unit \ Assert =
        // Ask[-'a] returns a reference: the handler's lifetime must outlive what is expected.
        assertEq(expected = "OutlivesNotImplied" :: Nil, tags(check(Examples.contravariantEffect(Nil))));
        accepted(check(Examples.contravariantEffect(Bound.Outlives("z", "x") :: Nil)))

    // -- 7. closures -----------------------------------------------------------------------

    @Test
    pub def closures(): Unit \ Assert =
        let c = check(Examples.closureBranches());
        accepted(c);
        assertEq(expected = "def() -> unit \\ {FileSystem, Network}", typeOf("branches.f", c));
        let c1 = check(Examples.closureHandles());
        accepted(c1);
        assertEq(expected = "def() -> unit \\ {Network}", typeOf("nested.outer", c1))

    @Test
    pub def aClosureOverTwoOpaqueRows(): Unit \ Assert =
        let c = check(Examples.closureOfAtoms(plus(n("a"), n("b"))));
        accepted(c);
        assertEq(expected = "def() -> unit \\ a + b", typeOf("generic.both", c))

    // -- 8. deciding labels ----------------------------------------------------------------

    @Test
    pub def decidingLabels(): Unit \ Assert =
        assertEq(expected = "AmbiguousLabel" :: Nil, tags(check(Examples.pickAmbiguous())));
        let c = check(Examples.pickWritten());
        accepted(c);
        assertEq(expected = "bool", typeOf("pick.arg", c));
        assertEq(expected = "int32", typeOf("declared.get", check(Examples.ceilingForces())));
        assertEq(expected = "int32", typeOf("nearest.get", check(Examples.nearestHandler())));
        accepted(check(Examples.twoInstantiations()))

    // -- 9. annotations --------------------------------------------------------------------

    @Test
    pub def twoRestsNeedAnAnnotation(): Unit \ Assert =
        assertTrue(List.memberOf("CannotInfer", tags(check(Examples.twoRests(Nil)))));
        let c = check(Examples.twoRests(labels(n("FileSystem") :: Nil) :: labels(n("Network") :: Nil) :: Nil));
        accepted(c);
        assertEq(expected = "{FileSystem, Network}", rowOf("useSplit.call", c));
        // Any split will do, as long as it is written.
        accepted(check(Examples.twoRests(labels(n("FileSystem") :: n("Network") :: Nil) :: none() :: Nil)))

    // -- 10. instances ---------------------------------------------------------------------

    @Test
    pub def rowsInInstanceHeads(): Unit \ Assert =
        let c = check(Examples.chooseRunner());
        accepted(c);
        assertEq(expected = "{IO, Net}", rowOf("runIO.call", c));
        assertEq(expected = "{IO} + x", rowOf("runOpaque.call", c))

    // -- 11. the choice of cover -----------------------------------------------------------

    ///     def f['q, a](g: def() -> () \ a) \ (a - Log) + {Log['q]} + (a - X):
    ///         g()
    ///
    /// `a` is covered by `a − Log` with the label `Log['q]`, or by `a − X` with `a − Log`.
    /// Which one the checker finds first depends on how `X` sorts against `Log`.
    def twoCovers(x: String): List[Decl] =
        let logQ = Dsl.ap("Log", Dsl.lt("q") :: Nil);
        let row = plus(plus(Dsl.minus(n("a"), logQ), labels(logQ :: Nil)), Dsl.minus(n("a"), n(x)));
        Examples.io() ::: Examples.logging() :: Dsl.defn(
            Dsl.sig("f") |> Dsl.generic(Dsl.ltParam("q") :: Dsl.effParam("a") :: Nil)
                         |> Dsl.taking(("g", Examples.thunkTy(n("a"))) :: Nil)
                         |> Dsl.performing(row),
            Expr.Apply(Dsl.v("g"), Nil)) :: Nil

    @Test
    pub def theVerdictDoesNotDependOnTheCoverFound(): Unit \ Assert =
        // The signature implies (a − X) ~ {Log['q]}, and X is apart from Log, so a ~ {Log['q]}.
        accepted(check(twoCovers("FileSystem")));
        accepted(check(twoCovers("Network")))

    @Test
    pub def everyExampleIsListed(): Unit \ Assert =
        assertEq(expected = 26, List.length(Examples.all()))

}
