///
/// The type of a function:  `∀ α… . Φ ⇒ (τ…) → τ ! ε`.
///
/// `Φ` holds the where clause and the bounds that the signature implies. The body may assume
/// them, and every caller proves them.
///
pub enum Scheme {
    case Forall(List[TVar], List[Pred], Type)
}

mod Scheme {

    ///
    /// Instantiates `sc`. A quantified variable takes its explicit argument when there is one,
    /// and a new inference variable of its kind otherwise.
    ///
    pub def instantiate(sc: Scheme, explicit: List[Type]): (List[Pred], Type) \ Fresh = match sc {
        case Scheme.Forall(vars, preds, t) =>
            let s = Subst.ofList(fill(vars, explicit));
            (List.map(Subst.applyPred(s), preds), Subst.apply(s, t))
    }

    pub def fill(vars: List[TVar], explicit: List[Type]): List[(TVar, Type)] \ Fresh = match (vars, explicit) {
        case (Nil, _)             => Nil
        case (v :: vs, t :: ts)   => (v, t) :: fill(vs, ts)
        case (TVar.TVar(n, k) :: vs, Nil) =>
            let t = Fresh.fresh(k);
            (TVar.TVar(n, k), t) :: fill(vs, Nil)
    }

    pub def fmt(sc: Scheme): String = match sc {
        case Scheme.Forall(_, Nil, t)   => Type.fmt(t)
        case Scheme.Forall(_, preds, t) => "${Type.fmt(t)} where ${List.joinWith(Pred.fmt, ", ", preds)}"
    }

}
