///
/// Substitution stability. See `Stability` for the property and the pools.
///
/// The first tests are the two counterexamples that broke the earlier design, in which a row
/// could hold one instance at several lifetimes and an entry was related to every one of them.
///
mod TestStability {

    use Assert.{assertEq, assertTrue}
    use Lab.{ev, fs, log, closed, sum, subst, agreed, given, sub, rowEq, agree}

    pub def env(): ConstrEnv = Lab.env()

    pub def none(): List[String] = Nil

    @Test
    pub def unionOfTwoAtomsThatCollide(): Unit \ Assert =
        // a + b = a + b   needs nothing.
        let r = sum(ev("a") :: ev("b") :: Nil);
        let gamma = Stability.givens(r, r);
        assertTrue(List.memberOf(agreed(ev("a"), ev("b")), gamma));
        assertEq(expected = "", Lab.outlives(given(gamma, env()), rowEq(Variance.Invariant, r, r)));
        // σ = [a := {Log['x]}, b := {Log['y]}]. Before, the instantiated judgment asked for
        // 'x = 'y out of nowhere. Now `a + b` says that `a` and `b` agree, so 'x = 'y is what
        // the caller owes for the instantiation, and the judgment itself still needs nothing.
        let s = subst(("a", Kind.Effect, closed(log("x") :: Nil)) :: ("b", Kind.Effect, closed(log("y") :: Nil)) :: Nil);
        assertEq(expected = "'x: 'y, 'y: 'x", Lab.outlives(env(), agree(Subst.apply(s, ev("a")), Subst.apply(s, ev("b")))));
        assertEq(expected = "{Log['x]}", Type.fmt(Subst.apply(s, r)));
        assertEq(expected = "", Lab.outlives(env(), rowEq(Variance.Invariant, Subst.apply(s, r), Subst.apply(s, r))))

    @Test
    pub def labelAndAtomThatCollide(): Unit \ Assert =
        // {Log['x]} ≤ {Log['y]} + e   gives 'x: 'y.
        let e1 = closed(log("x") :: Nil);
        let e2 = sum(closed(log("y") :: Nil) :: ev("e") :: Nil);
        assertEq(expected = "'x: 'y", Lab.outlives(env(), sub(e1, e2)));
        // σ = [e := {Log['z]}]. Before, the instantiated judgment also asked for 'x: 'z, which the
        // signature did not show. Now the row has one label for `Log`, and the judgment asks for
        // 'x: 'y as it did before.
        let s = subst(("e", Kind.Effect, closed(log("z") :: Nil)) :: Nil);
        assertEq(expected = "{Log['y]}", Type.fmt(Subst.apply(s, e2)));
        assertEq(expected = "'x: 'y", Lab.outlives(env(), sub(Subst.apply(s, e1), Subst.apply(s, e2))));
        // What the row `{Log['y]} + e` asks of whoever instantiates it: `e ~ {Log['y]}`.
        assertEq(expected = "'y: 'z, 'z: 'y", Lab.outlives(env(), agree(Subst.apply(s, ev("e")), closed(log("y") :: Nil))))

    @Test
    pub def shapeIsStable(): Unit \ Assert =
        let (checked, bad) = Stability.shape();
        assertEq(expected = none(), bad);
        assertTrue(checked > 1000)

    @Test
    pub def normalFormsCommuteWithSubstitution(): Unit \ Assert =
        let (checked, bad) = Stability.homomorphism();
        assertEq(expected = none(), bad);
        assertTrue(checked > 10000)

    // The property with lifetimes, one part of the pool of rows at a time.

    pub def part(i: Int32): List[Type] = List.take(6, List.drop(6 * i, Stability.rows()))

    @Test
    pub def judgmentsAreStable0(): Unit \ Assert =
        let ts = Stability.trials(part(0));
        assertEq(expected = none(), List.take(3, Stability.failures(ts)));
        assertTrue(Stability.passed(ts) > 100)

    @Test
    pub def judgmentsAreStable1(): Unit \ Assert =
        let ts = Stability.trials(part(1));
        assertEq(expected = none(), List.take(3, Stability.failures(ts)));
        assertTrue(Stability.passed(ts) > 100)

    @Test
    pub def judgmentsAreStable2(): Unit \ Assert =
        let ts = Stability.trials(part(2));
        assertEq(expected = none(), List.take(3, Stability.failures(ts)));
        assertTrue(Stability.passed(ts) > 100)

    @Test
    pub def judgmentsAreStable3(): Unit \ Assert =
        let ts = Stability.trials(part(3));
        assertEq(expected = none(), List.take(3, Stability.failures(ts)));
        assertTrue(Stability.passed(ts) > 100)

}
