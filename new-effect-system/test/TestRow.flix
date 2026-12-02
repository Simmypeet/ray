///
/// Rows and their normal form: a set of guarded entries `x ∖ K`.
///
mod TestRow {

    use Assert.{assertEq, assertTrue, assertFalse}
    use Lab.{tv, ev, int32, bool, refTo, fs, network, log, yields, closed, sum, minus, effOf, subst}

    pub def show(t: Type): String = Type.fmt(t)

    // -- union -----------------------------------------------------------------------------

    @Test
    pub def unionIsASet(): Unit \ Assert =
        let a = ev("a");
        let b = ev("b");
        assertEq(expected = "{FileSystem, Network}", show(sum(closed(fs() :: Nil) :: closed(network() :: Nil) :: Nil)));
        // idempotent, commutative, associative
        assertEq(expected = "{FileSystem}", show(sum(closed(fs() :: Nil) :: closed(fs() :: Nil) :: Nil)));
        assertEq(expected = sum(a :: b :: Nil), sum(b :: a :: Nil));
        assertEq(expected = sum(sum(a :: b :: Nil) :: closed(fs() :: Nil) :: Nil), sum(a :: sum(b :: closed(fs() :: Nil) :: Nil) :: Nil));
        assertEq(expected = "{FileSystem} + a + b", show(sum(a :: closed(fs() :: Nil) :: b :: a :: Nil)));
        // the empty row is the unit
        assertEq(expected = a, sum(a :: Row.empty() :: Nil))

    @Test
    pub def oneLabelForAnInstance(): Unit \ Assert =
        // `Log['x]` and `Log['y]` are one instance: the row has one label for it. That the two
        // agree is the obligation of whoever forms the row.
        assertEq(expected = "{Log['x]}", show(sum(closed(log("x") :: Nil) :: closed(log("y") :: Nil) :: Nil)));
        assertEq(expected = "{Yield[&'x int32]}", show(closed(yields(refTo("x", int32())) :: yields(refTo("y", int32())) :: Nil)));
        // Different arguments are different instances.
        assertEq(expected = "{Yield[bool], Yield[int32]}", show(closed(yields(int32()) :: yields(bool()) :: Nil)))

    // -- difference ------------------------------------------------------------------------

    @Test
    pub def removingALabel(): Unit \ Assert =
        let r = closed(fs() :: network() :: Nil);
        // the same instance: gone.  apart: stays, and nothing is recorded.
        assertEq(expected = "{Network}", show(minus(r, fs())));
        assertEq(expected = "{FileSystem, Network}", show(minus(r, yields(int32()))));
        assertEq(expected = "{}", show(minus(minus(r, fs()), network())));
        // Lifetimes play no part: `Log['y]` removes `Log['x]`.
        assertEq(expected = "{}", show(minus(closed(log("x") :: Nil), log("y"))))

    @Test
    pub def removingFromAnAtom(): Unit \ Assert =
        let a = ev("a");
        // An atom keeps what was removed as a guard.
        assertEq(expected = "a - FileSystem", show(minus(a, fs())));
        assertEq(expected = "a - FileSystem - Network", show(minus(minus(a, network()), fs())));
        assertEq(expected = minus(a, fs()), minus(minus(a, fs()), fs()));
        // `(a + {Fs, Net}) − Fs`
        assertEq(expected = "{Network} + (a - FileSystem)", show(minus(sum(a :: closed(fs() :: network() :: Nil) :: Nil), fs())))

    @Test
    pub def removingWhatMayBeTheSame(): Unit \ Assert =
        // `Yield[t]` is neither the same as `Yield[int32]` nor apart from it: the guard stays.
        let r = minus(closed(yields(int32()) :: Nil), yields(tv("t")));
        assertEq(expected = "{Yield[int32]} - Yield[t]", show(r));
        // Once `t` is known the guard is decided.
        assertEq(expected = "{}", show(Subst.apply(subst(("t", Kind.Star, int32()) :: Nil), r)));
        assertEq(expected = "{Yield[int32]}", show(Subst.apply(subst(("t", Kind.Star, bool()) :: Nil), r)))

    @Test
    pub def subsumedEntriesAreDropped(): Unit \ Assert =
        let a = ev("a");
        // (a − Fs) + a  =  a
        assertEq(expected = a, sum(minus(a, fs()) :: a :: Nil));
        // (a − Fs − Net) + (a − Fs)  =  a − Fs
        assertEq(expected = minus(a, fs()), sum(minus(minus(a, fs()), network()) :: minus(a, fs()) :: Nil));
        // (a − Fs) + (a − Net)  =  a: together they lack only what both guards remove, which is nothing.
        assertEq(expected = a, sum(minus(a, fs()) :: minus(a, network()) :: Nil));
        // (a − Yield[t]) + (a − Yield[int32]) lacks Yield[int32] when t = int32, and nothing otherwise:
        // that is not one entry, so both stay.
        assertEq(expected = 2, List.length(Row.view(sum(minus(a, yields(tv("t"))) :: minus(a, yields(int32())) :: Nil))))

    // -- substitution ----------------------------------------------------------------------

    @Test
    pub def substitutionSplices(): Unit \ Assert =
        // {Fs} + e  with  e := {Network} + f
        let r = sum(closed(fs() :: Nil) :: ev("e") :: Nil);
        let s = subst(("e", Kind.Effect, sum(closed(network() :: Nil) :: ev("f") :: Nil)) :: Nil);
        assertEq(expected = "{FileSystem, Network} + f", show(Subst.apply(s, r)))

    @Test
    pub def substitutionDecidesGuards(): Unit \ Assert =
        // (e − Yield[t])  with  e := {Yield[int32], Fs} + f,  t := int32
        let r = minus(ev("e"), yields(tv("t")));
        let s = subst(("e", Kind.Effect, sum(closed(yields(int32()) :: fs() :: Nil) :: ev("f") :: Nil)) :: ("t", Kind.Star, int32()) :: Nil);
        assertEq(expected = "{FileSystem} + (f - Yield[int32])", show(Subst.apply(s, r)));
        // Only `e` is known: the label is kept with its guard.
        let s1 = subst(("e", Kind.Effect, closed(yields(int32()) :: fs() :: Nil)) :: Nil);
        assertEq(expected = "{FileSystem} + ({Yield[int32]} - Yield[t])", show(Subst.apply(s1, r)))

    @Test
    pub def plainLabels(): Unit \ Assert =
        // A plain label is closed and has no place for a lifetime.
        assertTrue(Label.isPlain(fs()));
        assertTrue(Label.isPlain(yields(int32())));
        assertFalse(Label.isPlain(yields(tv("t"))));
        assertFalse(Label.isPlain(yields(refTo("x", int32()))));
        assertFalse(Label.isPlain(log("x")));
        assertFalse(Label.isPlain(yields(Type.Con("Vec", effOf(tv("t")) :: Nil))))

}
