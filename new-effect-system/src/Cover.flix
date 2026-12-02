///
/// What provides an entry of a performed row in the row that is allowed.
///
pub enum Step with Eq, Order {
    // this entry of the allowed row has the same generator
    case Match(Guarded)
    // an instance that the generator may have is also an instance of this label of the allowed
    // row: the label's handler may receive a part of the entry
    case Capture(Label)
}

///
/// The answer to "does the row cover the entry?".
///
pub enum Found with Eq {
    // it does, and this is what that asks for
    case Covered(List[Step])
    case NotCovered
}

///
/// Inclusion of rows, without lifetimes: the *shape* judgment `⌊ε₁⌋ ⊆ ⌊ε₂⌋`.
///
/// It holds when every instance that `ε₁` can have, under any substitution, is an instance that
/// `ε₂` has under the same substitution. Lifetimes play no part in finding the cover. The steps
/// that are returned say what has to be related afterwards.
///
/// For a wanted entry `x ∖ K`, in a row whose fixed part is `F`:
///
///   1. Outright: the entries of `F` with the generator `x` that leave out nothing that
///      `x ∖ K` may have. If there are any, the entry is related to them, and that is all.
///   2. Labels first: otherwise, every label of `F` whose instance `x ∖ K` may have, and that
///      `F` provides outside `K`, receives that part of the entry (a capture).
///   3. The rest: what is left, `x ∖ K ∖ those labels`, must be provided outright by an entry
///      of the row with the generator `x`.
///
/// What this asks for depends on the entry and on the fixed part of the row, and on nothing
/// else. In particular it does not depend on which other entries of the generator the row
/// has: those can change, when an inferred row receives more entries or when two atoms are
/// instantiated to the same one. Two entries that both provide what is left are entries of one
/// row with one generator, so the row's own agreement makes them equal.
///
/// "Point" in the code means one instance: a label of the fixed part, wanted outside `K`.
///
mod Cover {

    // -- entry points ----------------------------------------------------------------------

    ///
    /// Returns how `ys` covers the entry `g`. All of `ys` is fixed.
    ///
    pub def find(g: Guarded, ys: List[Guarded]): Found = findIn(ys, g, ys)

    ///
    /// Returns how `ys` covers `g`, where `fixed` is the part of `ys` that is known for good.
    /// The rest of `ys` (what has flowed into a row variable so far) only provides what is
    /// left after the labels of `fixed` have taken their part (step 3).
    ///
    pub def findIn(fixed: List[Guarded], g: Guarded, ys: List[Guarded]): Found = withSeen(Nil, fixed, g, ys)

    ///
    /// Returns how `ys` covers the entry `g`, or `None` if it does not.
    ///
    pub def entry(g: Guarded, ys: List[Guarded]): Option[List[Step]] = match find(g, ys) {
        case Found.Covered(steps) => Some(steps)
        case Found.NotCovered     => None
    }

    ///
    /// Returns `true` if `ys` has every instance of `g`.
    ///
    pub def has(g: Guarded, ys: List[Guarded]): Bool = find(g, ys) != Found.NotCovered

    ///
    /// Returns `true` if every entry of the row `e1` is covered by the row `e2`.
    ///
    pub def row(e1: Type, e2: Type): Bool =
        let ys = Row.view(e2);
        List.forAll(g -> has(g, ys), Row.view(e1))

    ///
    /// Returns `true` if the two rows cover each other: they have the same instances under
    /// every substitution.
    ///
    pub def equal(e1: Type, e2: Type): Bool = row(e1, e2) and row(e2, e1)

    // -- one entry -------------------------------------------------------------------------

    ///
    /// Returns how `ys` covers `g` (steps 1 to 3).
    ///
    /// `seen` holds the points that are being provided further up; see `labelsFirst`.
    ///
    def withSeen(seen: List[Label], fixed: List[Guarded], g: Guarded, ys: List[Guarded]): Found =
        match outright(g, fixed) {
            case Nil =>
                let (captures, rest) = labelsFirst(seen, fixed, g);
                match outright(rest, ys) {
                    case Nil => Found.NotCovered
                    case ms  => Found.Covered(List.map(Step.Match, ms) ::: captures)
                }
            case ms => Found.Covered(List.map(Step.Match, ms))
        }

    ///
    /// The entries of `ys` that provide every instance of `g`: the same generator, and a guard
    /// that leaves out nothing that `g` may have. `a − Fs` provides `a − Fs − Net` outright,
    /// and not `a`.
    ///
    pub def outright(g: Guarded, ys: List[Guarded]): List[Guarded] =
        List.sort(
            List.filter(
                y -> Entry.same(Guarded.generator(y), Guarded.generator(g)) and List.forAll(k -> not mayHave(g, k), Guarded.guard(y)),
                ys
            )
        )

    ///
    /// Returns `true` if the entry `g` may have the instance `k`: its guard keeps it, and if
    /// `g` is a label, `k` is not apart from it.
    ///
    pub def mayHave(g: Guarded, k: Label): Bool =
        not Guarded.excludes(g, k)
            and (
                match Guarded.generator(g) {
                    case Entry.Lbl(l)  => Compare.labels(l, k) != Outcome.Apart
                    case Entry.Atom(_) => true
                }
            )

    // -- labels first ----------------------------------------------------------------------

    ///
    /// Step 2 on its own: what the labels of `fixed` provide of `g`, as captures, and the rest.
    ///
    /// Of `a` in `{Fs} + (a − Fs)`, the label `Fs` takes its instance, and `a − Fs` is left.
    ///
    pub def split(fixed: List[Guarded], g: Guarded): (List[Step], Guarded) = labelsFirst(Nil, fixed, g)

    ///
    /// Every label of `fixed` whose instance `g` may have is a point. A label of the same
    /// instance as `g` itself is not: it is a cover of `g`, not of a part of it. Each point
    /// that `fixed` provides outside the guard of `g` is taken out of `g`, and whatever provides
    /// it receives that part (see `asCapture`).
    ///
    /// A point is provided by the labels of `fixed` the way an entry is: outright, or through
    /// other labels first. Two guarded labels can wait for each other, as in
    /// `({Yield[t]} − Yield[u]) + ({Yield[u]} − Yield[t])`, so a point that is already being
    /// provided further up (`seen`) is not tried again: an argument in a circle proves nothing.
    ///
    def labelsFirst(seen: List[Label], fixed: List[Guarded], g: Guarded): (List[Step], Guarded) =
        let ks = Guarded.guard(g);
        let own = match Guarded.generator(g) {
            case Entry.Lbl(l)  => Label.erase(l) :: Nil
            case Entry.Atom(_) => Nil
        };
        let points = List.filter(
            k -> mayHave(g, k) and not List.memberOf(k, own) and not List.memberOf(k, seen),
            List.distinct(
                List.filterMap(
                    y -> match Guarded.generator(y) {
                        case Entry.Lbl(l)  => Some(Label.erase(l))
                        case Entry.Atom(_) => None
                    },
                    fixed
                )
            )
        );
        let provided = List.filterMap(
            k -> match withSeen(k :: own ::: seen, fixed, Guarded.Guarded(Entry.Lbl(k), ks), fixed) {
                case Found.Covered(steps) => Some((k, List.map(asCapture, steps)))
                case Found.NotCovered     => None
            },
            points
        );
        let captures = List.sort(List.distinct(List.flatMap(snd, provided)));
        (captures, Guarded.minus(List.map(fst, provided), g))

    ///
    /// A step of the cover of a point, as a step of the cover of the entry.
    ///
    /// The point comes from the fixed part with its lifetimes erased. The labels found for it
    /// are the row's own, with lifetimes: they are the handlers that receive the entry's
    /// operations at that instance. The lifetime layer must ask whether each may receive them
    /// (a capture), not relate the entry to it.
    ///
    /// The cover of a label only ever matches labels, so the `Atom` case does not happen.
    ///
    def asCapture(s: Step): Step = match s {
        case Step.Match(y) => match Guarded.generator(y) {
            case Entry.Lbl(l)  => Step.Capture(l)
            case Entry.Atom(_) => s
        }
        case Step.Capture(_) => s
    }

}
