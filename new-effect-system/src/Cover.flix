///
/// What provides an entry of a performed row in the row that is allowed.
///
pub enum Step with Eq, Order {
    // this entry of the allowed row has the same generator
    case Match(Guarded)
    // an instance that the generator may have, and that the matching entry leaves out, is
    // provided by this label of the allowed row
    case Capture(Label)
}

///
/// Inclusion of rows, without lifetimes: the *shape* judgment `⌊ε₁⌋ ⊆ ⌊ε₂⌋`.
///
/// It holds when every instance that `ε₁` can have, under any substitution, is an instance that
/// `ε₂` has under the same substitution. Lifetimes play no part in finding the cover. The steps
/// that are returned say what has to be related afterwards.
///
///     x ∖ K  ⊑  ys    when   y ∖ K' ∈ ys,  x ≈ y,  and every k ∈ K' is in K, or is
///                            itself provided by a label of ys
///
/// The second alternative is what makes `a ⊑ {Fs} + (a − Fs)` hold: what a handler takes out of
/// a row is given back by the handler's own label.
///
mod Cover {

    ///
    /// Returns how `ys` covers the entry `g`, or `None` if it does not.
    ///
    pub def entry(g: Guarded, ys: List[Guarded]): Option[List[Step]] = entryWith(Nil, g, ys)

    ///
    /// Returns `true` if every entry of the row `e1` is covered by the row `e2`.
    ///
    pub def row(e1: Type, e2: Type): Bool =
        let ys = Row.view(e2);
        List.forAll(g -> Option.nonEmpty(entry(g, ys)), Row.view(e1))

    ///
    /// Returns `true` if the two rows cover each other: they have the same instances under
    /// every substitution.
    ///
    pub def equal(e1: Type, e2: Type): Bool = row(e1, e2) and row(e2, e1)

    pub def entryWith(seen: List[Label], g: Guarded, ys: List[Guarded]): Option[List[Step]] = match g {
        case Guarded.Guarded(x, ks) =>
            let cands = List.filter(y -> Entry.same(Guarded.generator(y), x), ys);
            List.findMap(y -> match points(seen, x, List.filter(k -> not List.memberOf(k, ks), Guarded.guard(y)), ks, ys) {
                case Some(steps) => Some(Step.Match(y) :: steps)
                case None        => None
            }, cands)
    }

    ///
    /// Each instance of `extras` that the generator `x` may have must be provided by `ys`,
    /// outside the guard `ks`.
    ///
    pub def points(seen: List[Label], x: Entry, extras: List[Label], ks: List[Label], ys: List[Guarded]): Option[List[Step]] = match extras {
        case Nil       => Some(Nil)
        case k :: rest => match (point(seen, x, k, ks, ys), points(seen, x, rest, ks, ys)) {
            case (Some(s1), Some(s2)) => Some(s1 ::: s2)
            case _                    => None
        }
    }

    ///
    /// The instance `k` of the generator `x` is provided by a label of that instance, or by
    /// another entry of `x` whose guard is apart from `k`: `(a − Fs) + (a − Net)` has all of `a`.
    ///
    pub def point(seen: List[Label], x: Entry, k: Label, ks: List[Label], ys: List[Guarded]): Option[List[Step]] =
        if (List.memberOf(k, seen)) None
        else match entryWith(k :: seen, Guarded.Guarded(Entry.Lbl(k), ks), ys) {
            case Some(Step.Match(Guarded.Guarded(Entry.Lbl(l), _)) :: rest) => Some(Step.Capture(l) :: rest)
            case _ =>
                let keeps = y -> Entry.same(Guarded.generator(y), x) and List.forAll(k1 -> Compare.labels(k1, k) == Outcome.Apart, Guarded.guard(y));
                match List.find(keeps, ys) {
                    case Some(y) => Some(Step.Match(y) :: Nil)
                    case None    => None
                }
        }

}
