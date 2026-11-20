///
/// A constraint that inference generates and the solver discharges.
///
pub enum Constraint with Eq, Order {
    // τ₁ ≤[v] τ₂                 types; this is unification, up to lifetimes
    case Relate(Variance, Type, Type)
    // ε₁ ≤[v] ε₂                 rows inside types: the same instances and atoms on both sides
    case RowEq(Variance, Type, Type)
    // ε ≤ ℓ₁ ▷ … ▷ ℓₙ ▷ ε'       `ε` is performed under the handlers ℓ₁ … ℓₙ, innermost first,
    //                            where the row `ε'` is allowed. Matched labels are related at v.
    case Sub(Variance, Type, List[Label], Type)
    // x ◁ ℓ                      the handler of ℓ may capture what the row `x` stands for at its instance
    case Capture(Type, Label)
    // Γ ⊢ p                      a predicate to prove
    case Holds(Pred)
    // records a type and a row under a name
    case Probe(String, Type, Type)
}

mod Constraint {

    pub def mapLeaves(f: Type -> Type \ ef, c: Constraint): Constraint \ ef = match c {
        case Constraint.Relate(v, t1, t2) =>
            let t3 = Type.mapLeaves(f, t1);
            let t4 = Type.mapLeaves(f, t2);
            Constraint.Relate(v, t3, t4)
        case Constraint.RowEq(v, e1, e2) =>
            let e3 = Type.mapLeaves(f, e1);
            let e4 = Type.mapLeaves(f, e2);
            Constraint.RowEq(v, e3, e4)
        case Constraint.Sub(v, e1, hs, e2) =>
            let e3 = Type.mapLeaves(f, e1);
            let hs1 = List.map(Label.mapLeaves(f), hs);
            let e4 = Type.mapLeaves(f, e2);
            Constraint.Sub(v, e3, hs1, e4)
        case Constraint.Capture(x, l) =>
            let x1 = Type.mapLeaves(f, x);
            let l1 = Label.mapLeaves(f, l);
            Constraint.Capture(x1, l1)
        case Constraint.Holds(p) => Constraint.Holds(Pred.mapLeaves(f, p))
        case Constraint.Probe(n, t, e) =>
            let t1 = Type.mapLeaves(f, t);
            let e1 = Type.mapLeaves(f, e);
            Constraint.Probe(n, t1, e1)
    }

    pub def types(c: Constraint): List[Type] = match c {
        case Constraint.Relate(_, t1, t2)   => t1 :: t2 :: Nil
        case Constraint.RowEq(_, e1, e2)    => e1 :: e2 :: Nil
        case Constraint.Sub(_, e1, hs, e2)  => e1 :: e2 :: List.flatMap(match Label.Label(_, args) -> args, hs)
        case Constraint.Capture(x, Label.Label(_, args)) => x :: args
        case Constraint.Holds(p)            => Pred.types(p)
        case Constraint.Probe(_, t, e)      => t :: e :: Nil
    }

    pub def fmt(c: Constraint): String = match c {
        case Constraint.Relate(Variance.Invariant, t1, t2) => "${Type.fmt(t1)} = ${Type.fmt(t2)}"
        case Constraint.Relate(_, t1, t2)                  => "${Type.fmt(t1)} <: ${Type.fmt(t2)}"
        case Constraint.RowEq(_, e1, e2)                   => "${Type.fmt(e1)} = ${Type.fmt(e2)}"
        case Constraint.Sub(_, e1, Nil, e2)                => "${Type.fmt(e1)} <= ${Type.fmt(e2)}"
        case Constraint.Sub(_, e1, hs, e2)                 => "${Type.fmt(e1)} <= ${List.joinWith(Label.fmt, " |> ", hs)} |> ${Type.fmt(e2)}"
        case Constraint.Capture(x, l)                      => "the handler of ${Label.fmt(l)} captures ${Type.fmt(x)}"
        case Constraint.Holds(p)                           => Pred.fmt(p)
        case Constraint.Probe(n, t, e)                     => "${n}: ${Type.fmt(t)} ! ${Type.fmt(e)}"
    }

}
