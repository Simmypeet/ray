///
/// Matching the head of an instance against a goal.
///
///     inst Pure      for Runner[{}]
///     inst WithIO[e] for Runner[{IO} + e]
///     inst Any[e]    for Runner[e]
///     inst Gen[t, e]  for Stream[{Yield[t]} + e]
///     inst Made[t, e] for Produce[t, {Yield[t]} + e]
///
mod TestMatch {

    use Assert.{assertEq, assertTrue, assertFalse}
    use Lab.{tv, ev, int32, bool, refTo, io, net, yields, closed, sum, minus, subst}
    use Dsl.{n, ap, labels, plus, inst, tyParam, effParam}

    pub def env(): ConstrEnv = Check.environment(Examples.runners() ::: List#{
        Examples.yielding(),
        Decl.Trait("Stream", effParam("e") :: Nil, Nil, Nil),
        Decl.Trait("Produce", tyParam("t") :: effParam("e") :: Nil, Nil, Nil),
        Decl.Inst(inst("Gen", tyParam("t") :: effParam("e") :: Nil, "Stream", plus(labels(ap("Yield", n("t") :: Nil) :: Nil), n("e")) :: Nil)),
        Decl.Inst(inst("Made", tyParam("t") :: effParam("e") :: Nil, "Produce", n("t") :: plus(labels(ap("Yield", n("t") :: Nil) :: Nil), n("e")) :: Nil))
    })

    pub def goal(r: Type): List[Type] = r :: Nil

    @Test
    pub def emptyGoal(): Unit \ Assert =
        let g = goal(Row.empty());
        assertEq(expected = "matches", Lab.matched(env(), "Pure", g));
        assertEq(expected = "fails", Lab.matched(env(), "WithIO", g));
        assertEq(expected = "e := {}", Lab.matched(env(), "Any", g));
        assertEq(expected = "Pure", Lab.chosen(env(), "Runner", g))

    @Test
    pub def oneLabel(): Unit \ Assert =
        let g = goal(closed(io() :: Nil));
        assertEq(expected = "fails", Lab.matched(env(), "Pure", g));
        assertEq(expected = "e := {}", Lab.matched(env(), "WithIO", g));
        assertEq(expected = "e := {IO}", Lab.matched(env(), "Any", g));
        assertEq(expected = "WithIO", Lab.chosen(env(), "Runner", g))

    @Test
    pub def labelAndRest(): Unit \ Assert =
        let g = goal(closed(io() :: net() :: Nil));
        assertEq(expected = "e := {Net}", Lab.matched(env(), "WithIO", g));
        assertEq(expected = "e := {IO, Net}", Lab.matched(env(), "Any", g));
        assertEq(expected = "WithIO", Lab.chosen(env(), "Runner", g));
        // No IO in the goal: only `Any` is left.
        assertEq(expected = "fails", Lab.matched(env(), "WithIO", goal(closed(net() :: Nil))));
        assertEq(expected = "Any", Lab.chosen(env(), "Runner", goal(closed(net() :: Nil))))

    @Test
    pub def theRestOfAnOpaqueGoal(): Unit \ Assert =
        // Runner[{IO} + x]: the rest is `x` without IO. Nothing has to be known about `x`.
        let g = goal(sum(closed(io() :: Nil) :: ev("x") :: Nil));
        assertEq(expected = "e := x - IO", Lab.matched(env(), "WithIO", g));
        assertEq(expected = "e := {IO} + x", Lab.matched(env(), "Any", g));
        assertEq(expected = "WithIO", Lab.chosen(env(), "Runner", g));
        // Runner[x]: `x` may or may not have IO, so `WithIO` does not match here, as the head
        // `Show[int32]` does not match the goal `Show[t]`.
        assertEq(expected = "fails", Lab.matched(env(), "WithIO", goal(ev("x"))));
        assertEq(expected = "Any", Lab.chosen(env(), "Runner", goal(ev("x"))));
        // Runner[{IO} + (x − IO)] is the same goal as Runner[{IO} + x].
        assertEq(expected = "e := x - IO", Lab.matched(env(), "WithIO", goal(sum(closed(io() :: Nil) :: minus(ev("x"), io()) :: Nil))))

    @Test
    pub def theAnswerCommutesWithSubstitution(): Unit \ Assert =
        // match(P, σT) = σ ∘ match(P, T), for the head of WithIO.
        let targets = List#{
            sum(closed(io() :: Nil) :: ev("x") :: Nil),
            sum(closed(io() :: net() :: Nil) :: ev("x") :: Nil),
            sum(closed(io() :: Nil) :: minus(ev("x"), net()) :: Nil),
            sum(closed(io() :: Nil) :: ev("x") :: ev("y") :: Nil),
            sum(closed(io() :: yields(tv("t")) :: Nil) :: minus(ev("x"), yields(tv("t"))) :: Nil)
        };
        let substs = List#{
            subst(("x", Kind.Effect, Row.empty()) :: Nil),
            subst(("x", Kind.Effect, closed(io() :: Nil)) :: Nil),
            subst(("x", Kind.Effect, closed(io() :: net() :: Nil)) :: ("y", Kind.Effect, closed(net() :: Nil)) :: Nil),
            subst(("x", Kind.Effect, closed(yields(int32()) :: Nil)) :: ("t", Kind.Star, int32()) :: Nil),
            subst(("x", Kind.Effect, sum(closed(io() :: yields(bool()) :: Nil) :: ev("z") :: Nil)) :: ("t", Kind.Star, bool()) :: Nil),
            subst(("x", Kind.Effect, minus(ev("z"), io())) :: ("y", Kind.Effect, ev("z")) :: Nil)
        };
        let withIO = match List.find(i -> i#name == "WithIO", env()#insts) {
            case Some(i) => i#head
            case None    => Nil
        };
        let e = TVar.TVar("e", Kind.Effect);
        let rest = t -> match Match.head(withIO, goal(t)) {
            case MatchResult.Matched(s, _) => Map.get(e, s)
            case _                         => None
        };
        let bad = List.flatMap(t -> List.filterMap(s -> match (rest(t), rest(Subst.apply(s, t))) {
            case (Some(before), Some(after)) =>
                if (Cover.equal(Subst.apply(s, before), after)) None
                else Some("${Type.fmt(t)} with ${Lab.bindings(s)}: ${Type.fmt(Subst.apply(s, before))} and ${Type.fmt(after)}")
            case _ => Some("${Type.fmt(t)} with ${Lab.bindings(s)}: no match")
        }, substs), targets);
        assertEq(expected = (Nil: List[String]), bad)

    @Test
    pub def mostSpecificHead(): Unit \ Assert =
        // `Any` matches the head of `WithIO`, and not the reverse.
        assertTrue(Lab.moreSpecific(env(), "WithIO", "Any"));
        assertFalse(Lab.moreSpecific(env(), "Any", "WithIO"));
        assertTrue(Lab.moreSpecific(env(), "Pure", "Any"));
        assertFalse(Lab.moreSpecific(env(), "Pure", "WithIO"));
        assertFalse(Lab.moreSpecific(env(), "WithIO", "Pure"))

    @Test
    pub def aLabelWithAVariable(): Unit \ Assert =
        // Stream[{Yield[int32], Yield[bool]}]: `Yield[t]` has two candidates, and nothing else binds `t`.
        let both = closed(yields(int32()) :: yields(bool()) :: Nil);
        assertEq(expected = "ambiguous", Lab.matched(env(), "Gen", goal(both)));
        assertEq(expected = "e := {IO}, t := int32", Lab.matched(env(), "Gen", goal(closed(yields(int32()) :: io() :: Nil))));
        // Produce[bool, {Yield[int32], Yield[bool]}]: the first argument binds `t`.
        assertEq(expected = "e := {Yield[int32]}, t := bool", Lab.matched(env(), "Made", bool() :: both :: Nil));
        // A lifetime never decides a match.
        assertEq(expected = "e := {}, t := &'a int32", Lab.matched(env(), "Gen", goal(closed(yields(refTo("a", int32())) :: Nil))));
        // The label of the goal has a type variable of the site: it is held fixed.
        assertEq(expected = "e := x - Yield[u], t := u", Lab.matched(env(), "Gen", goal(sum(closed(yields(tv("u")) :: Nil) :: ev("x") :: Nil))))

    @Test
    pub def headsThatCannotMatchInOneWay(): Unit \ Assert =
        // inst Two[a, b] for Runner[a + b]: the entries of a goal could go to either.
        assertEq(expected = "IllFormed" :: Nil, Checked.tags(Check.program(Examples.headTwoRests())));
        // inst Guard[e] for Runner[e - IO]: `e` could have IO or not.
        assertEq(expected = "IllFormed" :: Nil, Checked.tags(Check.program(Examples.headGuarded())))

}
