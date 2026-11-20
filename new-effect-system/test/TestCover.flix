///
/// The relations on rows that are known: inclusion, with and without handlers, equality inside
/// types, and agreement.
///
mod TestCover {

    use Assert.{assertEq, assertTrue, assertFalse}
    use Lab.{lt, tv, ev, int32, bool, refTo, fs, network, log, cell, yields, closed, sum, minus, atomAt, sub, under, rowEq, agree, agreed, given}

    pub def env(): ConstrEnv = Lab.env()

    pub def ok(): List[String] = Nil

    // -- inclusion, without lifetimes ------------------------------------------------------

    @Test
    pub def inclusionOfLabelsAndAtoms(): Unit \ Assert =
        let a = ev("a");
        let b = ev("b");
        assertTrue(Cover.row(Row.empty(), a));
        assertTrue(Cover.row(closed(fs() :: Nil), closed(fs() :: network() :: Nil)));
        assertFalse(Cover.row(closed(fs() :: network() :: Nil), closed(fs() :: Nil)));
        assertTrue(Cover.row(a, sum(a :: b :: Nil)));
        // An opaque row is included only in a row that names it.
        assertFalse(Cover.row(a, b));
        assertFalse(Cover.row(a, closed(fs() :: network() :: Nil)));
        // A label is never included in an atom.
        assertFalse(Cover.row(closed(fs() :: Nil), a))

    @Test
    pub def inclusionWithGuards(): Unit \ Assert =
        let a = ev("a");
        // a − Fs ≤ a,   and not the reverse
        assertTrue(Cover.row(minus(a, fs()), a));
        assertFalse(Cover.row(a, minus(a, fs())));
        // a − Fs − Net ≤ a − Fs
        assertTrue(Cover.row(minus(minus(a, fs()), network()), minus(a, fs())));
        assertFalse(Cover.row(minus(a, fs()), minus(minus(a, fs()), network())))

    @Test
    pub def whatAHandlerTakesItGivesBack(): Unit \ Assert =
        let a = ev("a");
        // a ≤ {Fs} + (a − Fs): the ambient row of a handler's body has everything the row
        // outside has.
        assertTrue(Cover.row(a, sum(closed(fs() :: Nil) :: minus(a, fs()) :: Nil)));
        assertTrue(Cover.equal(sum(closed(fs() :: Nil) :: a :: Nil), sum(closed(fs() :: Nil) :: minus(a, fs()) :: Nil)));
        // a − Net ≤ {Fs} + (a − Fs − Net)
        assertTrue(Cover.row(minus(a, network()), sum(closed(fs() :: Nil) :: minus(minus(a, fs()), network()) :: Nil)));
        // {Yield[int32]} ≤ {Yield[t]} + ({Yield[int32]} − Yield[t])
        let split = sum(closed(yields(tv("t")) :: Nil) :: minus(closed(yields(int32()) :: Nil), yields(tv("t"))) :: Nil);
        assertTrue(Cover.row(closed(yields(int32()) :: Nil), split));
        // (a − Fs) + (a − Net) has all of `a`: what one entry leaves out, the other keeps.
        assertTrue(Cover.row(a, sum(minus(a, fs()) :: minus(a, network()) :: Nil)));
        // (a − Yield[t]) + (a − Yield[int32]) may not: at t = int32 both leave out the same instance.
        assertFalse(Cover.row(a, sum(minus(a, yields(tv("t"))) :: minus(a, yields(int32())) :: Nil)));
        // Two guards that each wait for the other give nothing back.
        let cyclic = sum(minus(closed(yields(tv("t")) :: Nil), yields(tv("u"))) :: minus(closed(yields(tv("u")) :: Nil), yields(tv("t"))) :: Nil);
        assertFalse(Cover.row(closed(yields(tv("t")) :: Nil), cyclic))

    // -- inclusion, with lifetimes ---------------------------------------------------------

    @Test
    pub def labelsFollowVariance(): Unit \ Assert =
        // Log is covariant: {Log['x]} ≤ {Log['z], Fs} gives 'x: 'z.
        assertEq(expected = "'x: 'z", Lab.outlives(env(), sub(closed(log("x") :: Nil), closed(log("z") :: fs() :: Nil))));
        // Yield is covariant in its argument, and so is `&`.
        assertEq(expected = "'x: 'z", Lab.outlives(env(), sub(closed(yields(refTo("x", int32())) :: Nil), closed(yields(refTo("z", int32())) :: Nil))));
        // Cell is invariant.
        assertEq(expected = "'x: 'z, 'z: 'x", Lab.outlives(env(), sub(closed(cell("x") :: Nil), closed(cell("z") :: Nil))));
        assertEq(expected = "NotAllowed" :: Nil, Lab.errors(env(), sub(closed(log("x") :: fs() :: Nil), closed(log("z") :: Nil))))

    @Test
    pub def atomsAreInvariant(): Unit \ Assert =
        // D[t].A['x] ≤ D[t].A['y] only when 'x = 'y: an instance may define `A` with either variance.
        assertEq(expected = "'x: 'y, 'y: 'x", Lab.outlives(env(), sub(atomAt("x"), atomAt("y"))));
        assertEq(expected = ok(), Lab.errors(env(), sub(atomAt("x"), atomAt("y"))))

    @Test
    pub def rowsInsideTypes(): Unit \ Assert =
        let a = ev("a");
        // The same instances and atoms on both sides; the labels are related at the variance of the position.
        assertEq(expected = "'x: 'z", Lab.outlives(env(), rowEq(Variance.Covariant, closed(log("x") :: Nil), closed(log("z") :: Nil))));
        assertEq(expected = "'x: 'z, 'z: 'x", Lab.outlives(env(), rowEq(Variance.Invariant, closed(log("x") :: Nil), closed(log("z") :: Nil))));
        assertEq(expected = "NotAllowed" :: Nil, Lab.errors(env(), rowEq(Variance.Invariant, closed(fs() :: Nil), closed(fs() :: network() :: Nil))));
        // {Fs} + a = {Fs} + (a − Fs): two spellings of one row.
        assertEq(expected = ok(), Lab.errors(env(), rowEq(Variance.Invariant, sum(closed(fs() :: Nil) :: a :: Nil), sum(closed(fs() :: Nil) :: minus(a, fs()) :: Nil))))

    // -- handlers --------------------------------------------------------------------------

    @Test
    pub def aHandlerTakesItsLabel(): Unit \ Assert =
        // {Fs, Net} under the handler of Fs, where {Net} is allowed.
        assertEq(expected = ok(), Lab.errors(env(), under(closed(fs() :: network() :: Nil), fs() :: Nil, closed(network() :: Nil))));
        assertEq(expected = "NotAllowed" :: Nil, Lab.errors(env(), under(closed(fs() :: network() :: Nil), fs() :: Nil, Row.empty())));
        // The handled label is related to the handler's: {Log['x]} under Log['h] gives 'x: 'h.
        assertEq(expected = "'x: 'h", Lab.outlives(env(), under(closed(log("x") :: Nil), log("h") :: Nil, Row.empty())))

    @Test
    pub def aHandlerAndAnAtom(): Unit \ Assert =
        let a = ev("a");
        // `a` under the handler of Fs: what is left is a − Fs.
        assertEq(expected = ok(), Lab.errors(env(), under(a, fs() :: Nil, minus(a, fs()))));
        // It is in `a` as well, since a − Fs ≤ a.
        assertEq(expected = ok(), Lab.errors(env(), under(a, fs() :: Nil, a)));
        assertEq(expected = "NotAllowed" :: Nil, Lab.errors(env(), under(a, fs() :: Nil, Row.empty())));
        // Two handlers: a − Fs − Net.
        assertEq(expected = ok(), Lab.errors(env(), under(a, fs() :: network() :: Nil, minus(minus(a, fs()), network()))));
        assertEq(expected = "NotAllowed" :: Nil, Lab.errors(env(), under(a, fs() :: Nil, minus(minus(a, fs()), network()))))

    @Test
    pub def aHandlerWithALifetimeAndAnAtom(): Unit \ Assert =
        let a = ev("a");
        // The handler of Log['h] would receive the `Log` of `a`, at a lifetime nobody knows.
        assertEq(expected = "UnsafeCapture" :: Nil, Lab.errors(env(), under(a, log("h") :: Nil, a)));
        // a ~ {Log['h]}: if `a` logs, it logs at 'h.
        let known = given(agreed(a, closed(log("h") :: Nil)) :: Nil, env());
        assertEq(expected = ok(), Lab.errors(known, under(a, log("h") :: Nil, a)));
        // A fact at another lifetime makes the two lifetimes equal.
        let other = given(agreed(a, closed(log("g") :: Nil)) :: Nil, env());
        assertEq(expected = "'g: 'h, 'h: 'g", Lab.outlives(other, under(a, log("h") :: Nil, a)));
        // Once `Log` is out of the row, a second handler of `Log` has nothing to receive.
        assertEq(expected = ok(), Lab.errors(env(), under(minus(a, log("h")), log("g") :: Nil, a)))

    @Test
    pub def aHandlerAndALabelThatMayBeItsOwn(): Unit \ Assert =
        // Yield[int32] under the handler of Yield[t]: plain, so it may be captured. What is left has a guard.
        let left = minus(closed(yields(int32()) :: Nil), yields(tv("t")));
        assertEq(expected = ok(), Lab.errors(env(), under(closed(yields(int32()) :: Nil), yields(tv("t")) :: Nil, left)));
        assertEq(expected = "NotAllowed" :: Nil, Lab.errors(env(), under(closed(yields(int32()) :: Nil), yields(tv("t")) :: Nil, Row.empty())));
        // Yield[u] under the handler of Yield[t]: at t = u = &'a int32 the two could differ in a lifetime.
        assertEq(expected = "UnsafeCapture" :: Nil, Lab.errors(env(), under(closed(yields(tv("u")) :: Nil), yields(tv("t")) :: Nil, closed(yields(tv("u")) :: Nil))))

    // -- agreement -------------------------------------------------------------------------

    @Test
    pub def agreementOfLabels(): Unit \ Assert =
        // The same instance: the labels are equal.
        assertEq(expected = "'x: 'y, 'y: 'x", Lab.outlives(env(), agree(closed(log("x") :: Nil), closed(log("y") :: Nil))));
        // Apart: nothing to agree on.
        assertEq(expected = "", Lab.outlives(env(), agree(closed(log("x") :: Nil), closed(fs() :: Nil))));
        assertEq(expected = ok(), Lab.errors(env(), agree(closed(yields(int32()) :: Nil), closed(yields(bool()) :: Nil))));
        // A plain label agrees with everything.
        assertEq(expected = ok(), Lab.errors(env(), agree(closed(yields(int32()) :: Nil), closed(yields(tv("t")) :: Nil))));
        assertEq(expected = ok(), Lab.errors(env(), agree(closed(fs() :: Nil), ev("a"))));
        // Two labels that may be one instance with lifetimes need a fact.
        assertEq(expected = "NotAgreed" :: Nil, Lab.errors(env(), agree(closed(yields(tv("t")) :: Nil), closed(yields(tv("u")) :: Nil))));
        assertEq(expected = "NotAgreed" :: Nil, Lab.errors(env(), agree(closed(yields(refTo("x", tv("t"))) :: Nil), closed(yields(refTo("y", int32())) :: Nil))))

    @Test
    pub def agreementOfAtoms(): Unit \ Assert =
        let a = ev("a");
        let b = ev("b");
        assertEq(expected = ok(), Lab.errors(env(), agree(a, a)));
        assertEq(expected = "NotAgreed" :: Nil, Lab.errors(env(), agree(a, b)));
        assertEq(expected = "NotAgreed" :: Nil, Lab.errors(env(), agree(a, closed(log("x") :: Nil))));
        // A fact, in either order.
        assertEq(expected = ok(), Lab.errors(given(agreed(b, a) :: Nil, env()), agree(a, b)));
        // A part of a row agrees with what the row agrees with.
        assertEq(expected = ok(), Lab.errors(given(agreed(a, b) :: Nil, env()), agree(minus(a, fs()), b)));
        // What was removed is not there to disagree.
        assertEq(expected = ok(), Lab.errors(env(), agree(minus(a, log("x")), closed(log("y") :: Nil))));
        // The same atom at two lifetimes: equal.
        assertEq(expected = "'x: 'y, 'y: 'x", Lab.outlives(env(), agree(atomAt("x"), atomAt("y"))))

}
