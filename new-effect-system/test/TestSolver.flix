///
/// Rows with unknowns: flows into row variables, handlers on the way, equations, and closing.
///
mod TestSolver {

    use Assert.{assertEq}
    use Lab.{ev, tv, iv, rho, int32, bool, fs, network, log, yields, closed, sum, minus, sub, under, rowEq, probe, agreed, given}

    pub def env(): ConstrEnv = Lab.env()

    pub def ok(): List[String] = Nil

    // -- flows -----------------------------------------------------------------------------

    ///
    /// Every order of `xs`.
    ///
    def orders(xs: List[a]): List[List[a]] = match xs {
        case Nil => Nil :: Nil
        case _   => List.flatMap(i -> {
            let x = List.take(1, List.drop(i, xs));
            let rest = List.take(i, xs) ::: List.drop(i + 1, xs);
            List.map(o -> x ::: o, orders(rest))
        }, List.range(0, List.length(xs)))
    }

    ///
    /// What solving the flows `es ≤ r` in this order gives: the row of `r`'s variable without
    /// its lifetimes, the errors, and the outlives constraints between named lifetimes.
    ///
    def outcome(e: ConstrEnv, r: Type, es: List[Type]): String =
        let cs = List.flatMap(x -> sub(x, r), es) ::: (probe("r", rho(1)) :: Nil);
        let sol = Lab.solved(e, cs);
        let row = match Map.get("r", sol#probes) {
            case Some((_, t)) => Type.fmt(Type.erase(t))
            case None         => "?"
        };
        "row ${row}, errors ${List.sort(List.map(TypeError.tag, sol#errors))}, outlives ${Lab.fmtOutlives(Regions.consequences(sol#outlives))}"

    @Test
    pub def theOrderOfFlowsDoesNotMatter(): Unit \ Assert =
        let a = ev("a");
        let t = yields(tv("t"));
        let i = yields(int32());
        let targets = List#{
            rho(1),
            sum(closed(t :: i :: Nil) :: rho(1) :: Nil),
            sum(closed(log("x") :: Nil) :: rho(1) :: Nil),
            sum(closed(t :: Nil) :: rho(1) :: Nil),
            sum(closed(fs() :: Nil) :: minus(rho(1), fs()) :: Nil)
        };
        let flows = List#{
            List#{minus(a, t), minus(a, i), a},
            List#{minus(a, log("y")), a, closed(log("z") :: Nil)},
            List#{a, closed(t :: Nil), minus(a, fs())},
            List#{minus(a, fs()), minus(a, network()), closed(i :: Nil)}
        };
        let envs = List#{
            env(),
            given(agreed(a, closed(t :: Nil)) :: agreed(a, closed(log("x") :: Nil)) :: Nil, env())
        };
        let bad = List.flatMap(e -> List.flatMap(r -> List.flatMap(es -> {
            let outcomes = List.map(o -> (o, outcome(e, r, o)), orders(es));
            match outcomes {
                case (_, first) :: _ =>
                    List.filterMap(match (o, out) -> if (out == first) None else Some(
                        "${List.joinWith(Type.fmt, ", ", es)} <= ${Type.fmt(r)}: ${first}, but in the order ${List.joinWith(Type.fmt, ", ", o)}: ${out}"), outcomes)
                case Nil => Nil
            }
        }, flows), targets), envs);
        assertEq(expected = ok(), bad)

    @Test
    pub def aVariableIsTheUnionOfWhatFlowsIn(): Unit \ Assert =
        let cs = sub(closed(fs() :: Nil), rho(1)) ::: sub(closed(network() :: Nil), rho(1)) ::: (probe("r", rho(1)) :: Nil);
        assertEq(expected = ok(), Lab.errors(env(), cs));
        assertEq(expected = "{FileSystem, Network}", Lab.rowOf(env(), "r", cs));
        // Nothing flows in: the least row is `{}`.
        assertEq(expected = "{}", Lab.rowOf(env(), "r", probe("r", rho(1)) :: Nil))

    @Test
    pub def flowsChain(): Unit \ Assert =
        // {Fs} ≤ ρ₁ ≤ ρ₂ ≤ {Fs, Net}
        let cs = sub(closed(fs() :: Nil), rho(1)) ::: sub(rho(1), rho(2)) ::: sub(rho(2), closed(fs() :: network() :: Nil)) ::: (probe("r", rho(2)) :: Nil);
        assertEq(expected = ok(), Lab.errors(env(), cs));
        assertEq(expected = "{FileSystem}", Lab.rowOf(env(), "r", cs));
        // A ceiling refuses what is not in it.
        assertEq(expected = "NotAllowed" :: Nil, Lab.errors(env(), sub(closed(fs() :: Nil), rho(1)) ::: sub(rho(1), closed(network() :: Nil))))

    @Test
    pub def aHandlerOnTheWay(): Unit \ Assert =
        // {Fs, Net} under the handler of Fs, into ρ₁.
        let cs = under(closed(fs() :: network() :: Nil), fs() :: Nil, rho(1)) ::: (probe("r", rho(1)) :: Nil);
        assertEq(expected = "{Network}", Lab.rowOf(env(), "r", cs));
        // An atom leaves the handler with a guard.
        let cs1 = under(sum(ev("a") :: closed(fs() :: network() :: Nil) :: Nil), fs() :: Nil, rho(1)) ::: (probe("r", rho(1)) :: Nil);
        assertEq(expected = "{Network} + (a - FileSystem)", Lab.rowOf(env(), "r", cs1));
        // The handler is between two variables.
        let cs2 = sub(sum(ev("a") :: closed(fs() :: Nil) :: Nil), rho(1)) ::: under(rho(1), fs() :: Nil, rho(2)) ::: (probe("r", rho(2)) :: Nil);
        assertEq(expected = "a - FileSystem", Lab.rowOf(env(), "r", cs2));
        // Two handlers, innermost first.
        let cs3 = under(sum(ev("a") :: closed(yields(int32()) :: Nil) :: Nil), yields(tv("t")) :: fs() :: Nil, rho(1)) ::: (probe("r", rho(1)) :: Nil);
        // The handler of Yield[t] would receive the Yield of `a`, and `t` may have a lifetime.
        assertEq(expected = "UnsafeCapture" :: Nil, Lab.errors(env(), cs3));
        let known = given(agreed(ev("a"), closed(yields(tv("t")) :: Nil)) :: Nil, env());
        assertEq(expected = "({Yield[int32]} - Yield[t]) + (a - FileSystem - Yield[t])", Lab.rowOf(known, "r", cs3))

    @Test
    pub def inferredLabelsMeetBelow(): Unit \ Assert =
        // {Log['x]} and {Log['y]} flow into ρ₁, and ρ₁ ≤ {Log['z]}: 'x: 'z and 'y: 'z, and
        // nothing between 'x and 'y. The inferred row has one label, at a region below both.
        let cs = sub(closed(log("x") :: Nil), rho(1)) ::: sub(closed(log("y") :: Nil), rho(1)) ::: sub(rho(1), closed(log("z") :: Nil)) ::: (probe("r", rho(1)) :: Nil);
        assertEq(expected = "'x: 'z, 'y: 'z", Lab.outlives(env(), cs));
        assertEq(expected = "{Log['_]}", Lab.rowOf(env(), "r", cs))

    @Test
    pub def aClosedRowIsWellFormed(): Unit \ Assert =
        // `a` and `b` flow into one row: they have to agree.
        let cs = sub(ev("a"), rho(1)) ::: sub(ev("b"), rho(1));
        assertEq(expected = "NotAgreed" :: Nil, Lab.errors(env(), cs));
        assertEq(expected = ok(), Lab.errors(given(agreed(ev("a"), ev("b")) :: Nil, env()), cs));
        // A plain label agrees with anything.
        assertEq(expected = ok(), Lab.errors(env(), sub(ev("a"), rho(1)) ::: sub(closed(fs() :: yields(int32()) :: Nil), rho(1))))

    // -- equations -------------------------------------------------------------------------

    @Test
    pub def twoVariablesAreEqual(): Unit \ Assert =
        let cs = rowEq(Variance.Invariant, rho(1), rho(2)) ::: sub(closed(fs() :: Nil), rho(1)) ::: sub(closed(network() :: Nil), rho(2)) ::: (probe("r1", rho(1)) :: probe("r2", rho(2)) :: Nil);
        assertEq(expected = "{FileSystem, Network}", Lab.rowOf(env(), "r1", cs));
        assertEq(expected = "{FileSystem, Network}", Lab.rowOf(env(), "r2", cs))

    @Test
    pub def aKnownRowFixesAVariable(): Unit \ Assert =
        // ρ₁ = {Fs, Net}, and only Fs flows in: the row is the one that was asked for.
        let cs = rowEq(Variance.Invariant, rho(1), closed(fs() :: network() :: Nil)) ::: sub(closed(fs() :: Nil), rho(1)) ::: (probe("r", rho(1)) :: Nil);
        assertEq(expected = ok(), Lab.errors(env(), cs));
        assertEq(expected = "{FileSystem, Network}", Lab.rowOf(env(), "r", cs));
        // More flows in than was asked for.
        assertEq(expected = "NotAllowed" :: Nil, Lab.errors(env(), rowEq(Variance.Invariant, rho(1), closed(fs() :: Nil)) ::: sub(closed(network() :: Nil), rho(1))))

    @Test
    pub def labelsAndARest(): Unit \ Assert =
        // {Fs} + ρ₂ = ρ₁, and {Fs, Net} flows into ρ₁: the rest is the least row that works.
        let eq = rowEq(Variance.Invariant, sum(closed(fs() :: Nil) :: rho(2) :: Nil), rho(1));
        let cs = eq ::: sub(closed(fs() :: network() :: Nil), rho(1)) ::: (probe("row", rho(1)) :: probe("rest", rho(2)) :: Nil);
        assertEq(expected = "{FileSystem, Network}", Lab.rowOf(env(), "row", cs));
        assertEq(expected = "{Network}", Lab.rowOf(env(), "rest", cs));
        // Only Net flows in: the row grows to have Fs.
        let cs1 = eq ::: sub(closed(network() :: Nil), rho(1)) ::: (probe("row", rho(1)) :: probe("rest", rho(2)) :: Nil);
        assertEq(expected = "{FileSystem, Network}", Lab.rowOf(env(), "row", cs1));
        assertEq(expected = "{Network}", Lab.rowOf(env(), "rest", cs1))

    @Test
    pub def aGuardedRest(): Unit \ Assert =
        // ρ₂ − Fs = ρ₁, and {Net} flows into ρ₁.
        let eq = rowEq(Variance.Invariant, minus(rho(2), fs()), rho(1));
        let cs = eq ::: sub(closed(network() :: Nil), rho(1)) ::: (probe("rest", rho(2)) :: Nil);
        assertEq(expected = ok(), Lab.errors(env(), cs));
        assertEq(expected = "{Network}", Lab.rowOf(env(), "rest", cs));
        // {Fs} flows into ρ₁: no row without Fs has it.
        assertEq(expected = "NotAllowed" :: Nil, List.distinct(Lab.errors(env(), eq ::: sub(closed(fs() :: Nil), rho(1)))))

    @Test
    pub def twoRestsHaveNoLeastSolution(): Unit \ Assert =
        // ρ₂ + ρ₃ = ρ₁: the entries of ρ₁ could go to either.
        let cs = rowEq(Variance.Invariant, sum(rho(2) :: rho(3) :: Nil), rho(1)) ::: sub(closed(fs() :: network() :: Nil), rho(1));
        assertEq(expected = "CannotInfer" :: Nil, List.distinct(Lab.errors(env(), cs)))

    // -- deciding labels -------------------------------------------------------------------

    @Test
    pub def theNearestHandler(): Unit \ Assert =
        // Yield[?1] under the handlers of Yield[int32] and Yield[bool]: nothing else decides, so
        // the operation belongs to the nearest one.
        let cs = under(closed(yields(iv(1)) :: Nil), yields(int32()) :: yields(bool()) :: Nil, Row.empty()) ::: (Constraint.Probe("t", iv(1), Row.empty()) :: Nil);
        assertEq(expected = ok(), Lab.errors(env(), cs));
        assertEq(expected = "int32", Lab.typeOf(env(), "t", cs));
        // Something else decides.
        let cs1 = Constraint.Relate(Variance.Invariant, iv(1), bool()) :: cs;
        assertEq(expected = "bool", Lab.typeOf(env(), "t", cs1))

    @Test
    pub def oneCandidateInTheSignature(): Unit \ Assert =
        let cs = sub(closed(yields(iv(1)) :: Nil), closed(yields(int32()) :: fs() :: Nil)) ::: (Constraint.Probe("t", iv(1), Row.empty()) :: Nil);
        assertEq(expected = "int32", Lab.typeOf(env(), "t", cs));
        // Two candidates: the arguments have to be written.
        assertEq(expected = "AmbiguousLabel" :: Nil, Lab.errors(env(), sub(closed(yields(iv(1)) :: Nil), closed(yields(int32()) :: yields(bool()) :: Nil))))

}
