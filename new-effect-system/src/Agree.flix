///
/// What it takes for two entries to agree.
///
pub enum Verdict with Eq, ToString {
    // they agree, whatever is substituted
    case Holds
    // they are the same generator: they agree when their arguments are equal
    case Equal
    // they agree only if a fact of the where clause says so
    case Needs
}

///
/// What the facts of a where clause make of an agreement.
///
pub enum ByFacts {
    // it holds once these generators are equated
    case Proved(List[(Entry, Entry)])
    case Unproved
    // these facts each prove it, at different lifetimes
    case Ambiguous(List[Pred])
}

///
/// Agreement: `Γ ⊢ ε₁ ~ ε₂ ⇝ C`.
///
/// A row is a record of handlers: it has at most one label for each instance. Two rows agree
/// when, under every substitution, an instance that both have has the same label in both, with
/// the same lifetimes. This is what `ε₁ + ε₂` requires of its operands, and what lets a handler
/// receive the operations of a row it cannot see into.
///
///     ℓ ~ ℓ'       ℓ ≈ ℓ'              when the arguments are equal
///     ℓ ~ ℓ'       ℓ # ℓ'              always
///     ℓ ~ x        ℓ is plain          always: a label without a place for a lifetime has one spelling
///     x ∖ K ~ ℓ    ⌊ℓ⌋ ∈ K             always: `x ∖ K` has no such instance
///     a ~ a                            when the arguments are equal
///     x ~ y        (x' ~ y') ∈ Γ       with x ≡ x' and y ≡ y'
///
mod Agree {

    pub def decide(g1: Guarded, g2: Guarded): Verdict = match (g1, g2) {
        case (Guarded.Guarded(Entry.Lbl(l1), _), Guarded.Guarded(Entry.Lbl(l2), _)) => match Compare.labels(l1, l2) {
            case Outcome.Same  => Verdict.Equal
            case Outcome.Apart => Verdict.Holds
            case _             =>
                if (Label.isPlain(l1) or Label.isPlain(l2) or Guarded.excludes(g1, l2) or Guarded.excludes(g2, l1)) Verdict.Holds
                else Verdict.Needs
        }
        case (Guarded.Guarded(Entry.Lbl(l), _), Guarded.Guarded(Entry.Atom(_), _)) =>
            if (Label.isPlain(l) or Guarded.excludes(g2, l)) Verdict.Holds else Verdict.Needs
        case (Guarded.Guarded(Entry.Atom(_), _), Guarded.Guarded(Entry.Lbl(l), _)) =>
            if (Label.isPlain(l) or Guarded.excludes(g1, l)) Verdict.Holds else Verdict.Needs
        case (Guarded.Guarded(Entry.Atom(a1), _), Guarded.Guarded(Entry.Atom(a2), _)) =>
            if (Atom.same(a1, a2)) Verdict.Equal else Verdict.Needs
    }

    ///
    /// Proves that the entries `g1` and `g2` agree, and emits the constraints that takes.
    /// Returns `false` if nothing proves it.
    ///
    pub def entries(env: ConstrEnv, g1: Guarded, g2: Guarded): Bool \ {Emit, Report} = match decide(g1, g2) {
        case Verdict.Holds => true
        case Verdict.Equal => {
            Relate.entries(env, Variance.Invariant, Guarded.generator(g1), Guarded.generator(g2));
            true
        }
        case Verdict.Needs => match byFacts(env#givens, g1, g2) {
            case ByFacts.Proved(pairs) => {
                foreach ((x, y) <- pairs) Relate.entries(env, Variance.Invariant, x, y);
                true
            }
            case ByFacts.Unproved => false
            case ByFacts.Ambiguous(facts) => {
                Report.report(TypeError.AmbiguousAgreement(Row.ofGuarded(g1), Row.ofGuarded(g2), facts));
                true
            }
        }
    }

    ///
    /// Proves `g1 ~ g2` from the facts `ps`, without depending on their order.
    ///
    /// A fact proves the agreement up to equating its generators with the goal's. A fact that
    /// equates nothing new is taken when there is one. Otherwise the facts that apply must all
    /// equate the same; facts that equate different lifetimes are not chosen between.
    ///
    pub def byFacts(ps: List[Pred], g1: Guarded, g2: Guarded): ByFacts =
        let found = List.filterMap(p -> Option.map(pairs -> (p, pairs), given(g1, g2, p)), ps);
        let free = List.find(match (_, pairs) -> List.forAll(match (x, y) -> x == y, pairs), found);
        match (free, List.distinct(List.map(snd, found))) {
            case (Some(_), _)       => ByFacts.Proved(Nil)
            case (None, Nil)        => ByFacts.Unproved
            case (None, pairs :: Nil) => ByFacts.Proved(pairs)
            case (None, _)          => ByFacts.Ambiguous(List.map(fst, found))
        }

    ///
    /// Proves that the rows `e1` and `e2` agree. The rows are reduced and have no inference
    /// variable.
    ///
    pub def rows(env: ConstrEnv, e1: Type, e2: Type): Unit \ {Emit, Report} =
        foreach (g1 <- Row.view(e1)) {
            foreach (g2 <- Row.view(e2)) {
                if (entries(env, g1, g2)) () else Report.report(TypeError.NotAgreed(Row.ofGuarded(g1), Row.ofGuarded(g2)))
            }
        }

    ///
    /// Returns the generators to equate if the fact `p` gives `g1 ~ g2`.
    ///
    /// The fact is about entries `h1 ~ h2`, and it gives `g1 ~ g2` when `h1` speaks for `g1`
    /// and `h2` for `g2` (see `speaksFor`), in either order.
    ///
    pub def given(g1: Guarded, g2: Guarded, p: Pred): Option[List[(Entry, Entry)]] = match p {
        case Pred.Agree(e1, e2) =>
            let hs1 = Row.view(e1);
            let hs2 = Row.view(e2);
            let pairs = (h1, h2) -> Some((Guarded.generator(g1), Guarded.generator(h1)) :: (Guarded.generator(g2), Guarded.generator(h2)) :: Nil);
            match (List.find(h -> speaksFor(h, g1, g2), hs1), List.find(h -> speaksFor(h, g2, g1), hs2)) {
                case (Some(h1), Some(h2)) => pairs(h1, h2)
                case _ => match (List.find(h -> speaksFor(h, g2, g1), hs1), List.find(h -> speaksFor(h, g1, g2), hs2)) {
                    case (Some(h2), Some(h1)) => pairs(h1, h2)
                    case _                    => None
                }
            }
        case _ => None
    }

    ///
    /// Returns `true` if what a fact says about `h` holds for `g`, in an agreement with `other`.
    ///
    /// Agreement is only about the instances that both sides may have. So `h` speaks for `g`
    /// when it has the same generator and keeps every instance of `g` that `other` may have:
    /// each label that `h` leaves out is left out by `g` as well, or is one that `other`
    /// cannot have, or has no place for a lifetime (two labels of that instance always agree).
    ///
    ///     a − Fs   speaks for  a − Fs − Net     with anything: a part of a row agrees with
    ///                                           whatever the row agrees with
    ///     a − Net  speaks for  a                with {Log['q]}: removing Net cannot remove a Log
    ///     a − Yield[int32]  speaks for  a       with {Yield[t]}: at t = int32 the instance left
    ///                                           out has nothing to disagree about
    ///     a − Log  does not speak for  a        with {Log['q]}: the Log of `a` is what it lacks
    ///
    pub def speaksFor(h: Guarded, g: Guarded, other: Guarded): Bool =
        Entry.same(Guarded.generator(h), Guarded.generator(g)) and
        List.forAll(k -> Guarded.excludes(g, k) or cannotHave(other, k) or Label.isPlain(k), Guarded.guard(h))

    ///
    /// Returns `true` if the entry `g` has no instance `k`, under every substitution: its guard
    /// removes it, or `g` is a label apart from it.
    ///
    pub def cannotHave(g: Guarded, k: Label): Bool =
        Guarded.excludes(g, k) or (match Guarded.generator(g) {
            case Entry.Lbl(l)  => Compare.labels(l, k) == Outcome.Apart
            case Entry.Atom(_) => false
        })

    ///
    /// Splits `ε₁ ~ ε₂` into what a signature has to state: nothing for the pairs that always
    /// agree, the equality of their lifetimes for the pairs that are the same, and a fact
    /// `x ~ y` for every other pair. The rows are reduced.
    ///
    pub def facts(env: ConstrEnv, e1: Type, e2: Type): List[Pred] =
        List.flatMap(g1 -> List.flatMap(g2 -> match decide(g1, g2) {
            case Verdict.Holds => Nil
            case Verdict.Needs => Pred.Agree(Row.ofGuarded(g1), Row.ofGuarded(g2)) :: Nil
            case Verdict.Equal =>
                let ((_, cs), errs) = Run.reports(() -> Run.emits(() -> Relate.entries(env, Variance.Invariant, Guarded.generator(g1), Guarded.generator(g2))));
                if (List.isEmpty(errs)) List.filterMap(c -> match c {
                    case Constraint.Holds(Pred.Outlives(a, b)) => if (a == b) None else Some(Pred.Outlives(a, b))
                    case _                                     => None
                }, cs) else Nil
        }, Row.view(e2)), Row.view(e1))

}
