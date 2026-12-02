///
/// The relations on rows that are known: inclusion, with and without handlers, equality inside
/// types, and agreement.
///
mod TestCover {
    use Lab.io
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
    pub def labelThatMayVanishDoesNotRefill(): Unit \ Assert =
        let a = ev("a");
        // a ≰ (a − Yield[int32]) + ({Yield[int32]} − Yield[t]): at t = int32 the second entry
        // is empty, and the Yield[int32] of `a` is lost.
        let rhs = sum(minus(a, yields(int32())) :: minus(closed(yields(int32()) :: Nil), yields(tv("t"))) :: Nil);
        assertFalse(Cover.row(a, rhs))

    @Test
    pub def hypothetical(): Unit \ IO = {
        let a = ev("a");
        let b_var = TVar.TVar("b", Kind.Effect);
        let b = Type.Var(b_var);

        let fs = fs();
        let nw = network();

        // Fs, Network, a - Fs
        let row = sum(closed(fs :: Nil) :: minus(a, fs) :: b :: Nil);
        let wanted = Guarded.of(Entry.Atom(a));

        let cover = Cover.find(wanted, Row.view(row));
        println("cover: ${answer(cover)}");

        let subst = Map#{
            b_var => Row.ofLabel(nw)
        };

        let substed = Subst.apply(subst, row);
        let cover2 = Cover.find(wanted, Row.view(substed));

        println("cover2: ${answer(cover2)}");

        ()
    }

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

    @Test
    pub def whatFillsAHoleIsACapture(): Unit \ Assert =
        // a ≤ (a − Yield[t]) + {Yield[t]}: the hole Yield[t] is filled by the label, which
        // stands in for a part of `a`.
        let a = ev("a");
        let t = yields(tv("t"));
        let row = sum(minus(a, t) :: closed(t :: Nil) :: Nil);
        let expected = Some(Step.Match(Guarded.Guarded(Entry.Atom(a), t :: Nil)) :: Step.Capture(t) :: Nil);
        assertTrue(Cover.entry(Guarded.of(Entry.Atom(a)), Row.view(row)) == expected);
        // ({Yield[t]} − Yield[int32]) + ({Yield[t]} − Yield[bool]) is {Yield[t]}: no `t` is both.
        let joined = sum(minus(closed(t :: Nil), yields(int32())) :: minus(closed(t :: Nil), yields(bool())) :: Nil);
        assertEq(expected = "{Yield[t]}", Type.fmt(joined))

    @Test
    pub def entriesOfOneGeneratorAreJoined(): Unit \ Assert =
        let a = ev("a");
        // What one entry removes, the other keeps: the sum is all of `a`.
        assertEq(expected = "a", Type.fmt(sum(minus(a, fs()) :: minus(a, network()) :: Nil)));
        assertEq(expected = "a - FileSystem", Type.fmt(sum(minus(minus(a, fs()), network()) :: minus(minus(a, fs()), log("x")) :: Nil)));
        // At t = int32 both entries remove the same instance: they stay apart.
        assertEq(expected = "(a - Yield[t]) + (a - Yield[int32])", Type.fmt(sum(minus(a, yields(tv("t"))) :: minus(a, yields(int32())) :: Nil)));
        // With a third entry that removes Fs, every instance is kept by one of the three: no
        // instance is both Fs and a Yield.
        assertEq(expected = "a", Type.fmt(sum(List#{minus(a, fs()), minus(a, yields(tv("t"))), minus(a, yields(int32()))})));
        // All or nothing: at t = int32, all three of these may remove the instance Yield[int32],
        // so the group is not joined, and no pair of it is either. Joining a pair would leave a
        // result that depends on which pair went first.
        let three = sum(
            List#{
                Row.minusAll(a, yields(tv("t")) :: yields(int32()) :: Nil),
                Row.minusAll(a, yields(tv("t")) :: fs() :: Nil),
                Row.minusAll(a, yields(int32()) :: network() :: Nil)
            }
        );
        assertEq(expected = 3, List.length(Row.view(three)))

    @Test
    pub def labelsTakeTheirPartFirst(): Unit \ Assert =
        // a in {Yield[t], Yield[int32]} + (a − Yield[t]) + (a − Yield[int32]): no entry of `a`
        // has all of it. Both labels take their part, and what is left,
        // a − Yield[t] − Yield[int32], both entries have. That is the same answer as when the
        // row had `a − Yield[t]` alone: it is what `(a − Yield[t]) + (b − Yield[int32])` becomes
        // at b = a.
        let a = ev("a");
        let t = yields(tv("t"));
        let i = yields(int32());
        let row = sum(List#{closed(t :: i :: Nil), minus(a, t), minus(a, i)});
        let alone = sum(List#{closed(t :: i :: Nil), minus(a, t)});
        let wanted = Guarded.of(Entry.Atom(a));
        assertEq(expected = "covered, asking Yield[t], Yield[int32]", answer(Cover.find(wanted, Row.view(row))));
        assertEq(expected = "covered, asking Yield[t], Yield[int32]", answer(Cover.find(wanted, Row.view(alone))));
        // The row's own where clause is all that it takes: (a − Yield[int32]) ~ {Yield[t]}
        // speaks for `a`, since the instance it leaves out has no lifetime to disagree about.
        assertEq(expected = ok(), Lab.errors(given(Check.implied(env(), Nil, row :: Nil), env()), sub(a, row)));
        // An entry that has all of `a` is enough on its own: nothing is captured.
        assertEq(expected = "covered, asking ", answer(Cover.find(wanted, Row.view(sum(closed(t :: Nil) :: a :: Nil)))))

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

    @Test
    pub def aFactAboutAPartSpeaksForTheWhole(): Unit \ Assert =
        let a = ev("a");
        let q = closed(log("q") :: Nil);
        // (a − Net) ~ {Log['q]}: removing Net cannot remove a Log, so a ~ {Log['q]} follows.
        assertEq(expected = ok(), Lab.errors(given(agreed(minus(a, network()), q) :: Nil, env()), agree(a, q)));
        assertEq(expected = ok(), Lab.errors(given(agreed(q, minus(a, network())) :: Nil, env()), agree(q, a)));
        // (a − Log) ~ {Log['q]} says nothing about the Log of `a`: that is what was removed.
        assertEq(expected = "NotAgreed" :: Nil, Lab.errors(given(agreed(minus(a, log("x")), q) :: Nil, env()), agree(a, q)));
        // (a − Yield[t]) ~ {Yield[u]}: at t = u the instance in question is the one removed.
        let yu = closed(yields(tv("u")) :: Nil);
        assertEq(expected = "NotAgreed" :: Nil, Lab.errors(given(agreed(minus(a, yields(tv("t"))), yu) :: Nil, env()), agree(a, yu)));
        // Against an opaque row, nothing removed can be shown apart from what it has.
        let b = ev("b");
        assertEq(expected = "NotAgreed" :: Nil, Lab.errors(given(agreed(minus(a, log("x")), b) :: Nil, env()), agree(a, b)));
        // Unless what was removed has no lifetime: two labels of Net have nothing to disagree
        // about, so (a − Net) ~ b is all of a ~ b.
        assertEq(expected = ok(), Lab.errors(given(agreed(minus(a, network()), b) :: Nil, env()), agree(a, b)))

    // -- what a cover asks for ------------------------------------------------------------
    //
    // `Cover.find` asks for what follows from the entry and the labels of the row, and not
    // from which entries of the entry's generator the row happens to have. These tests check
    // it against every way a row covers an entry, the way an earlier version searched for one.

    ///
    /// Every way that `ys` covers `g`.
    ///
    def allCovers(seen: List[Label], g: Guarded, ys: List[Guarded]): List[List[Step]] =
        let x = Guarded.generator(g);
        let ks = Guarded.guard(g);
        List.flatMap(
            y -> {
                let holes = List.filter(k -> not List.memberOf(k, ks), Guarded.guard(y));
                List.map(steps -> Step.Match(y) :: steps, allPoints(seen, holes, ks, ys))
            },
            List.filter(y -> Entry.same(Guarded.generator(y), x), ys)
        )

    def allPoints(seen: List[Label], holes: List[Label], ks: List[Label], ys: List[Guarded]): List[List[Step]] = match holes {
        case Nil => Nil :: Nil
        case k :: rest =>
            let firsts = if (List.memberOf(k, seen))
                Nil
            else
                List.map(List.map(asCapture), allCovers(k :: seen, Guarded.Guarded(Entry.Lbl(k), ks), ys));
            List.flatMap(s1 -> List.map(s2 -> s1 ::: s2, allPoints(seen, rest, ks, ys)), firsts)
    }

    def asCapture(s: Step): Step = match s {
        case Step.Match(Guarded.Guarded(Entry.Lbl(l), _)) => Step.Capture(l)
        case _                                            => s
    }

    ///
    /// What a cover asks for: the instances whose handlers receive a part of the entry.
    ///
    def asks(steps: List[Step]): List[Label] =
        List.sort(
            List.distinct(
                List.filterMap(
                    s -> match s {
                        case Step.Capture(l) => Some(Label.erase(l))
                        case Step.Match(_)   => None
                    },
                    steps
                )
            )
        )

    def isPartOf(xs: List[Label], ys: List[Label]): Bool = List.forAll(x -> List.memberOf(x, ys), xs)

    ///
    /// The answer, up to which of two equal entries it names.
    ///
    def answer(r: Found): String = match r {
        case Found.Covered(steps) => "covered, asking ${List.joinWith(Label.fmt, ", ", asks(steps))}"
        case Found.NotCovered     => "not covered"
    }

    def subsets(xs: List[a]): List[List[a]] = match xs {
        case Nil       => Nil :: Nil
        case x :: rest => let r = subsets(rest); r ::: List.map(s -> x :: s, r)
    }

    def rotations(xs: List[a]): List[List[a]] =
        List.map(i -> List.drop(i, xs) ::: List.take(i, xs), List.range(0, List.length(xs)))

    ///
    /// The pool: rows of up to two entries of `a`, with any guard, any set of labels, and
    /// a guarded label. `Yield[t]` and `Yield[int32]` may be the same instance.
    ///
    def pool(): (List[Guarded], List[List[Guarded]]) =
        let a = ev("a");
        let labels = log("q") :: fs() :: yields(int32()) :: yields(tv("t")) :: Nil;
        let guards = subsets(labels);
        let atoms = List.distinct(List.flatMap(ks -> Row.view(Row.minusAll(a, ks)), guards));
        let guardedLabels = Row.view(minus(closed(yields(tv("t")) :: Nil), yields(tv("u"))));
        let pairs = Nil :: List.map(g -> g :: Nil, atoms) ::: List.flatMap(g -> List.map(h -> g :: h :: Nil, atoms), atoms);
        let rows = List.flatMap(ls -> List.map(gs -> Row.view(Row.mk(List.map(Guarded.ofLabel, ls) ::: gs)), pairs), subsets(labels));
        let withGuarded = List.map(ys -> Row.view(Row.mk(guardedLabels ::: ys)), rows);
        let wanted = atoms ::: List.map(Guarded.ofLabel, labels);
        (wanted, List.distinct(rows ::: withGuarded))

    ///
    /// Over the pool, `Cover.find`
    ///
    ///   - says "not covered" exactly when there is no way to cover,
    ///   - asks for nothing when an entry has all of the wanted one outright, and otherwise for
    ///     at least what every way asks for,
    ///   - gives the same answer whatever the order of the entries of the row,
    ///   - gives the same answer when the row has a second entry of the generator that does
    ///     not have all of the wanted one: what an inferred row receives later, or what a
    ///     second atom becomes when the two are instantiated to one.
    ///
    @Test
    pub def whatACoverAsksDependsOnTheEntryAndTheLabels(): Unit \ Assert =
        let (wanted, rows) = pool();
        let failures = List.flatMap(
            ys ->
                List.filterMap(
                    g -> {
                        let all = allCovers(Nil, g, ys);
                        let at = "${Guarded.fmt(g)} in ${Row.fmt(ys)}";
                        let r = Cover.find(g, ys);
                        let orders = List.map(zs -> Cover.find(g, zs), rotations(ys) ::: rotations(List.reverse(ys)));
                        let others = List.filter(y -> Entry.same(Guarded.generator(y), Guarded.generator(g)) and List.isEmpty(Cover.outright(g, y :: Nil)), ys);
                        let without = List.map(y -> Cover.find(g, List.filter(z -> z != y, ys)), others);
                        if (List.exists(o -> o != r, orders))
                            Some("depends on the order: ${at}")
                        else
                            match r {
                                case Found.NotCovered => if (List.isEmpty(all)) None else Some("missed a cover: ${at}")
                                case Found.Covered(steps) =>
                                    if (List.isEmpty(all))
                                        Some("not a cover: ${at}")
                                    else if (List.nonEmpty(Cover.outright(g, ys)))
                                        (if (List.isEmpty(asks(steps))) None else Some("asks for something that an entry has outright: ${at}"))
                                    else if (List.exists(d -> not isPartOf(asks(d), asks(steps)), all))
                                        Some("asks for less than a way does: ${at}")
                                    else if (List.exists(w -> w != Found.NotCovered and answer(w) != answer(r), without))
                                        Some("depends on another entry of the generator: ${at}")
                                    else
                                        None
                            }
                    },
                    wanted
                ),
            rows
        );
        assertEq(expected = (Nil: List[String]), List.take(5, failures))

}
