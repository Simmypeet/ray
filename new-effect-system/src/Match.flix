///
/// The result of matching the head of an instance against a goal.
///
pub enum MatchResult {
    // The bindings of the head's variables, and the pairs of types that must be related
    // invariantly so that the lifetimes agree.
    case Matched(Subst, List[(Type, Type)])
    case NoMatch
    // A label has several candidates and nothing in the head decides, or the head has two
    // rests that nothing binds.
    case Ambiguous
}

///
/// One step of matching.
///
pub enum MatchStep {
    case Next(Subst, List[(Type, Type)])
    case Fail
    // This part cannot be decided yet; another argument of the head may bind what it needs.
    case Later
}

///
/// Matching takes a pattern, from the head of an instance, and a target, from the goal.
///
/// The variables of the pattern may be bound. Nothing in the target is bound: its type variables
/// and its atoms belong to the site that asks, and are held fixed. The substitution is never
/// applied to the pattern while matching goes on, so a variable of the head and a variable of
/// the site may have the same name.
///
/// A row of the head is `{ℓ, …} + a… + e`, with at most one effect variable `e` that nothing else
/// binds: the *rest*. Matching it against the target `T` has one answer:
///
///     every ℓ and every a is in T,        and        e := T − ℓ − …
///
/// The rest is the least row that makes the two sides equal. Because the difference is part of
/// the language, that answer exists for every target, opaque or not, and it is the same answer
/// before and after the target is instantiated:  match(P, σT) = σ ∘ match(P, T).
///
mod Match {

    pub def head(patterns: List[Type], targets: List[Type]): MatchResult =
        if (List.length(patterns) != List.length(targets)) MatchResult.NoMatch
        else rounds(Subst.empty(), Nil, List.zip(patterns, targets))

    ///
    /// Matches the pairs in order. A pair that has to wait is tried again once the others have
    /// been matched, and fails as ambiguous if a round makes no progress.
    ///
    pub def rounds(s: Subst, eqs: List[(Type, Type)], pairs: List[(Type, Type)]): MatchResult =
        match sweep(s, eqs, pairs, Nil) {
            case None                    => MatchResult.NoMatch
            case Some((s1, eqs1, Nil))   => MatchResult.Matched(s1, eqs1)
            case Some((s1, eqs1, later)) =>
                if (List.length(later) == List.length(pairs)) MatchResult.Ambiguous
                else rounds(s1, eqs1, later)
        }

    pub def sweep(s: Subst, eqs: List[(Type, Type)], pairs: List[(Type, Type)], later: List[(Type, Type)]): Option[(Subst, List[(Type, Type)], List[(Type, Type)])] =
        match pairs {
            case Nil            => Some((s, eqs, List.reverse(later)))
            case (p, t) :: rest => match types(s, eqs, p, t) {
                case MatchStep.Next(s1, eqs1) => sweep(s1, eqs1, rest, later)
                case MatchStep.Fail           => None
                case MatchStep.Later          => sweep(s, eqs, rest, (p, t) :: later)
            }
        }

    pub def types(s: Subst, eqs: List[(Type, Type)], p: Type, t: Type): MatchStep = match (p, t) {
        // A head variable is bound to whatever it meets first. When it is met again, the two
        // types must be the same, and their lifetimes are related in both directions.
        case (Type.Var(v), _) => match Map.get(v, s) {
            case None    => MatchStep.Next(Map.insert(v, t, s), eqs)
            case Some(b) =>
                if (Type.isEffect(t)) (if (Cover.equal(b, t)) MatchStep.Next(s, (b, t) :: eqs) else MatchStep.Fail)
                else if (Type.erase(b) == Type.erase(t)) MatchStep.Next(s, (b, t) :: eqs) else MatchStep.Fail
        }
        case (Type.Forever, _) =>
            if (Type.isLifetime(t)) MatchStep.Next(s, (p, t) :: eqs) else MatchStep.Fail
        case (Type.Con(c1, ps), Type.Con(c2, ts)) =>
            if (c1 == c2 and List.length(ps) == List.length(ts)) all(s, eqs, List.zip(ps, ts)) else MatchStep.Fail
        case (Type.Fn(ps, pr, pe), Type.Fn(ts, tr, te)) =>
            if (List.length(ps) == List.length(ts)) all(s, eqs, List.zip(pr :: pe :: ps, tr :: te :: ts)) else MatchStep.Fail
        case (Type.Row(_), _) =>
            if (Type.isEffect(t)) row(s, eqs, p, t) else MatchStep.Fail
        case (Type.Proj(_, _, _, _, _), _) =>
            let p1 = Subst.apply(s, p);
            if (Type.isEffect(p1) and Type.isEffect(t)) (if (Cover.equal(p1, t)) MatchStep.Next(s, eqs) else MatchStep.Fail)
            else if (Type.erase(p1) == Type.erase(t)) MatchStep.Next(s, (p1, t) :: eqs) else MatchStep.Fail
        case _ => MatchStep.Fail
    }

    pub def all(s: Subst, eqs: List[(Type, Type)], pairs: List[(Type, Type)]): MatchStep = match pairs {
        case Nil            => MatchStep.Next(s, eqs)
        case (p, t) :: rest => match types(s, eqs, p, t) {
            case MatchStep.Next(s1, eqs1) => all(s1, eqs1, rest)
            case other                    => other
        }
    }

    pub def label(s: Subst, eqs: List[(Type, Type)], lp: Label, lt: Label): MatchStep = match (lp, lt) {
        case (Label.Label(e1, ps), Label.Label(e2, ts)) =>
            if (e1 == e2 and List.length(ps) == List.length(ts)) all(s, eqs, List.zip(ps, ts)) else MatchStep.Fail
    }

    ///
    /// Matches the row `p` of a head against the row `t` of a goal.
    ///
    pub def row(s: Subst, eqs: List[(Type, Type)], p: Type, t: Type): MatchStep =
        let pg = Row.view(p);
        // A head does not guard its entries: `Runner[e − IO]` is rejected where it is declared.
        if (List.exists(g -> List.nonEmpty(Guarded.guard(g)), pg)) MatchStep.Fail
        else {
            let lp = List.filterMap(g -> match g {
                case Guarded.Guarded(Entry.Lbl(l), _) => Some(l)
                case _                                => None
            }, pg);
            let atoms = List.filterMap(g -> match g {
                case Guarded.Guarded(Entry.Atom(a), _) => Some(a)
                case _                                 => None
            }, pg);
            match labels(s, eqs, lp, t) {
                case None                   => MatchStep.Fail
                case Some(None)             => MatchStep.Later
                case Some(Some((s1, eqs1))) =>
                    // The rests: the effect variables of the head that are not bound yet.
                    let rests = List.filter(a -> isUnbound(s1, a), atoms);
                    // The known part of the pattern, with the bindings applied.
                    let ls1 = List.map(Subst.applyLabel(s1), lp);
                    let known = Row.mk(List.map(Guarded.ofLabel, ls1) :::
                        List.map(a -> Guarded.of(Entry.Atom(Subst.apply(s1, a))), List.filter(a -> not isUnbound(s1, a), atoms)));
                    // Every entry of the known part is in the target.
                    let covers = List.map(g -> (g, Cover.entry(g, Row.view(t))), Row.view(known));
                    if (List.exists(match (_, c) -> Option.isEmpty(c), covers)) MatchStep.Fail
                    else {
                        let eqs2 = List.flatMap(match (g, c) -> match c {
                            case Some(Step.Match(y) :: _) => (entryType(Guarded.generator(g)), entryType(Guarded.generator(y))) :: Nil
                            case _                        => Nil
                        }, covers) ::: eqs1;
                        match rests {
                            // No rest: the target has nothing else.
                            case Nil => if (Cover.row(t, known)) MatchStep.Next(s1, eqs2) else MatchStep.Fail
                            // One rest: it is the target without the labels of the pattern.
                            case Type.Var(e) :: Nil => MatchStep.Next(Map.insert(e, Row.minusAll(t, ls1), s1), eqs2)
                            case _ => MatchStep.Later
                        }
                    }
            }
        }

    pub def entryType(x: Entry): Type = match x {
        case Entry.Lbl(l)  => Row.ofLabel(l)
        case Entry.Atom(a) => a
    }

    pub def isUnbound(s: Subst, a: Type): Bool = match a {
        case Type.Var(v) => not Map.memberOf(v, s)
        case _           => false
    }

    ///
    /// Matches each label of the pattern with the label of the one instance it can become.
    /// Returns `None` on failure and `Some(None)` when a label has to wait.
    ///
    pub def labels(s: Subst, eqs: List[(Type, Type)], lp: List[Label], t: Type): Option[Option[(Subst, List[(Type, Type)])]] =
        match lp {
            case Nil       => Some(Some((s, eqs)))
            case l :: rest =>
                // The candidates of `l`: the labels of the target that `l` can become by binding
                // head variables. The target is held fixed.
                let cands = List.filter(c -> canMatch(s, l, c), List.map(fst, Row.labels(t)));
                match List.distinct(List.map(Label.erase, cands)) {
                    case Nil      => None
                    case _ :: Nil => match everyLabel(s, eqs, l, cands) {
                        case MatchStep.Next(s1, eqs1) => labels(s1, eqs1, rest, t)
                        case MatchStep.Fail           => None
                        case MatchStep.Later          => Some(None)
                    }
                    case _ => Some(None)
                }
        }

    pub def canMatch(s: Subst, lp: Label, lt: Label): Bool = match label(s, Nil, lp, lt) {
        case MatchStep.Fail => false
        case _              => true
    }

    pub def everyLabel(s: Subst, eqs: List[(Type, Type)], lp: Label, cands: List[Label]): MatchStep = match cands {
        case Nil       => MatchStep.Next(s, eqs)
        case c :: rest => match label(s, eqs, lp, c) {
            case MatchStep.Next(s1, eqs1) => everyLabel(s1, eqs1, lp, rest)
            case other                    => other
        }
    }

}
