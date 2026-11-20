///
/// A substitution: a map from rigid variables to types.
///
/// It instantiates a scheme or the head of an instance, and it is what matching returns.
/// Inference variables are not solved by a substitution of this kind; see `Store`.
///
pub type alias Subst = Map[TVar, Type]

mod Subst {

    pub def empty(): Subst = Map.empty()

    pub def ofList(l: List[(TVar, Type)]): Subst = List.toMap(l)

    ///
    /// Applies `s` to `t`. A row that replaces an atom is merged into the row around it, and the
    /// guards are decided again: `(e − Yield[t])[e := {Yield[int32]}, t := int32]` is `{}`.
    ///
    pub def apply(s: Subst, t: Type): Type =
        Type.mapLeaves(l -> match l {
            case Type.Var(v) => Map.getWithDefault(v, l, s)
            case _           => l
        }, t)

    pub def applyLabel(s: Subst, l: Label): Label = match l {
        case Label.Label(e, args) => Label.Label(e, List.map(apply(s), args))
    }

    pub def applyPred(s: Subst, p: Pred): Pred = match p {
        case Pred.Implements(tr, args) => Pred.Implements(tr, List.map(apply(s), args))
        case Pred.Equal(t1, t2)        => Pred.Equal(apply(s, t1), apply(s, t2))
        case Pred.Agree(e1, e2)        => Pred.Agree(apply(s, e1), apply(s, e2))
        case Pred.Outlives(a, b)       => Pred.Outlives(apply(s, a), apply(s, b))
    }

}
