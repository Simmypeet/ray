///
/// The outcome of comparing two labels. Lifetimes are ignored: an instance erases them.
///
pub enum Outcome with Eq, Order, ToString {
    // ℓ₁ ≈ ℓ₂: the erasures are equal
    case Same
    // ℓ₁ # ℓ₂: no substitution makes the erasures equal
    case Apart
    // not the same yet, but solving inference variables alone can make them the same
    case Unifiable
    // neither: they coincide only if a type variable or a projection is instantiated a certain way
    case Blocked
}

///
/// Label identity.
///
/// `Same` and `Apart` are stable under substitution. `Unifiable` becomes one of them as inference
/// goes on. `Blocked` stays as it is for as long as the code is generic; a guard records it.
///
mod Compare {

    pub def labels(l1: Label, l2: Label): Outcome = match (l1, l2) {
        case (Label.Label(e1, args1), Label.Label(e2, args2)) =>
            if (e1 != e2) Outcome.Apart else all(args1, args2)
    }

    pub def types(t1: Type, t2: Type): Outcome =
        if (Type.isLifetime(t1) and Type.isLifetime(t2)) Outcome.Same
        else if (Type.erase(t1) == Type.erase(t2)) Outcome.Same
        else match (t1, t2) {
            case (Type.Infer(_), _)                         => Outcome.Unifiable
            case (_, Type.Infer(_))                         => Outcome.Unifiable
            case (Type.Con(c1, args1), Type.Con(c2, args2)) => if (c1 != c2) Outcome.Apart else all(args1, args2)
            case (Type.Fn(ps1, r1, e1), Type.Fn(ps2, r2, e2)) =>
                if (List.length(ps1) != List.length(ps2)) Outcome.Apart else all(r1 :: e1 :: ps1, r2 :: e2 :: ps2)
            case (Type.Con(_, _), Type.Fn(_, _, _))         => Outcome.Apart
            case (Type.Fn(_, _, _), Type.Con(_, _))         => Outcome.Apart
            // A type variable and an irreducible projection are never apart from anything. Neither
            // are two rows: when two rows are apart is not defined, so they never are.
            case _ => if (Type.isKnown(t1) and Type.isKnown(t2)) Outcome.Blocked else Outcome.Unifiable
        }

    pub def all(ts1: List[Type], ts2: List[Type]): Outcome =
        if (List.length(ts1) != List.length(ts2)) Outcome.Apart
        else combine(List.zipWith(types, ts1, ts2))

    ///
    /// One apart pair makes the whole apart. Otherwise one blocked pair blocks the whole.
    ///
    pub def combine(os: List[Outcome]): Outcome =
        if (List.memberOf(Outcome.Apart, os)) Outcome.Apart
        else if (List.memberOf(Outcome.Blocked, os)) Outcome.Blocked
        else if (List.memberOf(Outcome.Unifiable, os)) Outcome.Unifiable
        else Outcome.Same

}
