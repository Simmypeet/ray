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
        case Verdict.Needs => match List.findMap(given(g1, g2), env#givens) {
            case Some(pairs) => {
                foreach ((x, y) <- pairs) Relate.entries(env, Variance.Invariant, x, y);
                true
            }
            case None => false
        }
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
    /// A fact about `x ∖ K` covers `x ∖ K'` when `K ⊆ K'`: a part of a row agrees with whatever
    /// the row agrees with.
    ///
    pub def given(g1: Guarded, g2: Guarded, p: Pred): Option[List[(Entry, Entry)]] = match p {
        case Pred.Agree(e1, e2) =>
            let hs1 = Row.view(e1);
            let hs2 = Row.view(e2);
            match (List.find(h -> Guarded.subsumes(h, g1), hs1), List.find(h -> Guarded.subsumes(h, g2), hs2)) {
                case (Some(h1), Some(h2)) => Some((Guarded.generator(g1), Guarded.generator(h1)) :: (Guarded.generator(g2), Guarded.generator(h2)) :: Nil)
                case _ => match (List.find(h -> Guarded.subsumes(h, g2), hs1), List.find(h -> Guarded.subsumes(h, g1), hs2)) {
                    case (Some(h2), Some(h1)) => Some((Guarded.generator(g1), Guarded.generator(h1)) :: (Guarded.generator(g2), Guarded.generator(h2)) :: Nil)
                    case _                    => None
                }
            }
        case _ => None
    }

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
