///
/// The relations between types, labels and atoms that are known.
///
/// Each function is one judgment `Γ ⊢ … ⇝ C`. The constraints `C` are emitted. They are outlives
/// constraints, and whatever the judgment has to leave to the solver: a pair with an inference
/// variable, a projection that is stuck, a row inside a type.
///
mod Relate {

    ///
    /// `Γ ⊢ τ₁ ≤[v] τ₂ ⇝ C`
    ///
    pub def types(env: ConstrEnv, v: Variance, t1: Type, t2: Type): Unit \ {Emit, Report} =
        if (Type.isLifetime(t1) and Type.isLifetime(t2)) lifetimes(v, t1, t2)
        else if (Type.isEffect(t1) or Type.isEffect(t2)) Emit.emit(Constraint.RowEq(v, t1, t2))
        else match (t1, t2) {
            case (Type.Infer(_), _) => Emit.emit(Constraint.Relate(v, t1, t2))
            case (_, Type.Infer(_)) => Emit.emit(Constraint.Relate(v, t1, t2))
            case (Type.Con(c1, args1), Type.Con(c2, args2)) =>
                if (c1 == c2 and List.length(args1) == List.length(args2))
                    foreach ((w, (x, y)) <- List.zip(ConstrEnv.conVariances(env, c1), List.zip(args1, args2)))
                        types(env, Variance.xform(v, w), x, y)
                else Report.report(TypeError.Mismatch(t1, t2))
            case (Type.Fn(ps1, r1, e1), Type.Fn(ps2, r2, e2)) =>
                if (List.length(ps1) == List.length(ps2)) {
                    foreach ((x, y) <- List.zip(ps1, ps2)) types(env, Variance.xform(v, Variance.Contravariant), x, y);
                    types(env, v, r1, r2);
                    // The two rows have the same instances and atoms, and their labels are related at `v`.
                    types(env, v, e1, e2)
                } else Report.report(TypeError.Mismatch(t1, t2))
            case _ =>
                if (Type.erase(t1) == Type.erase(t2)) atoms(env, t1, t2)
                // A projection that mentions an inference variable may still reduce: the solver waits for it.
                else if (isStuck(t1) or isStuck(t2)) Emit.emit(Constraint.Relate(v, t1, t2))
                else Report.report(TypeError.Mismatch(t1, t2))
        }

    pub def isStuck(t: Type): Bool = match t {
        case Type.Proj(_, _, _, _, _) => not Type.isKnown(t)
        case _                        => false
    }

    ///
    /// Relates two lifetimes at `v`. Covariantly, `'a ≤ 'b` is `'a: 'b`.
    ///
    pub def lifetimes(v: Variance, a: Type, b: Type): Unit \ Emit = match v {
        case Variance.Covariant     => Emit.emit(Constraint.Holds(Pred.Outlives(a, b)))
        case Variance.Contravariant => Emit.emit(Constraint.Holds(Pred.Outlives(b, a)))
        case Variance.Invariant     =>
            Emit.emit(Constraint.Holds(Pred.Outlives(a, b)));
            Emit.emit(Constraint.Holds(Pred.Outlives(b, a)))
    }

    ///
    /// `a₁ ≡ a₂` for two atoms that are the same.
    ///
    /// An atom is invariant in its arguments: `d.A['x]` and `d.A['y]` are related only by
    /// `'x = 'y`, because an instance may define `d.A` with either variance.
    ///
    pub def atoms(env: ConstrEnv, a1: Type, a2: Type): Unit \ {Emit, Report} = match (a1, a2) {
        case (Type.Proj(_, _, targs1, _, args1), Type.Proj(_, _, targs2, _, args2)) =>
            foreach ((x, y) <- List.zip(targs1 ::: args1, targs2 ::: args2)) types(env, Variance.Invariant, x, y)
        case _ => ()
    }

    ///
    /// `Γ ⊢ E[τ…] ≤[v] E[υ…] ⇝ C`
    ///
    /// Each pair of arguments is related at `v ∘ vᵢ`, where `vᵢ` is the variance of the parameter.
    ///
    pub def labels(env: ConstrEnv, v: Variance, l1: Label, l2: Label): Unit \ {Emit, Report} = match (l1, l2) {
        case (Label.Label(e, args1), Label.Label(_, args2)) =>
            foreach ((w, (x, y)) <- List.zip(ConstrEnv.effectVariances(env, e), List.zip(args1, args2)))
                types(env, Variance.xform(v, w), x, y)
    }

    ///
    /// Relates two generators that are the same: two labels at `v`, two atoms invariantly.
    ///
    pub def entries(env: ConstrEnv, v: Variance, x: Entry, y: Entry): Unit \ {Emit, Report} = match (x, y) {
        case (Entry.Lbl(l1), Entry.Lbl(l2))   => labels(env, v, l1, l2)
        case (Entry.Atom(a1), Entry.Atom(a2)) => atoms(env, a1, a2)
        case _                                => ()
    }

}
