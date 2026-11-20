///
/// Reduction brings a type into normal form.
///
/// In a normal form every atom is an effect variable, a projection that does not reduce, or an
/// inference variable. A row that an atom reduces to is merged into the row around it, with the
/// guard of the atom.
///
mod Reduce {

    pub def reduce(env: ConstrEnv, t: Type): Type \ Emit = match t {
        case Type.Con(c, args) => Type.Con(c, List.map(reduce(env), args))
        case Type.Fn(ps, r, e) =>
            let ps1 = List.map(reduce(env), ps);
            let r1 = reduce(env, r);
            let e1 = reduce(env, e);
            Type.Fn(ps1, r1, e1)
        case Type.Row(gs) => Row.mk(List.map(guarded(env), gs))
        case Type.Proj(k, tr, targs, a, args) =>
            let targs1 = List.map(reduce(env), targs);
            let args1 = List.map(reduce(env), args);
            match step(env, tr, targs1, a, args1) {
                case Some(t1) => reduce(env, t1)
                case None     => Type.Proj(k, tr, targs1, a, args1)
            }
        case _ => t
    }

    pub def guarded(env: ConstrEnv, g: Guarded): Guarded \ Emit = match g {
        case Guarded.Guarded(Entry.Lbl(l), ks) =>
            let l1 = label(env, l);
            let ks1 = List.map(label(env), ks);
            Guarded.Guarded(Entry.Lbl(l1), ks1)
        case Guarded.Guarded(Entry.Atom(a), ks) =>
            let a1 = reduce(env, a);
            let ks1 = List.map(label(env), ks);
            Guarded.Guarded(Entry.Atom(a1), ks1)
    }

    pub def label(env: ConstrEnv, l: Label): Label \ Emit = match l {
        case Label.Label(e, args) => Label.Label(e, List.map(reduce(env), args))
    }

    ///
    /// One step of `tr[targs].a[args]`, whose arguments are reduced. Returns `None` when the
    /// projection is rigid or stuck.
    ///
    pub def step(env: ConstrEnv, tr: String, targs: List[Type], a: String, args: List[Type]): Option[Type] \ Emit =
        match List.findMap(given(tr, targs, a, args), env#givens) {
            // (π' = ε) ∈ Γ and ⌊π⌋ = ⌊π'⌋ give π ⟶ ε, with π ≡ π'.
            case Some((rhs, pairs)) =>
                foreach ((x, y) <- pairs) Emit.emit(Constraint.Relate(Variance.Invariant, x, y));
                Some(rhs)
            case None =>
                // A projection that mentions an inference variable is stuck: it may still reduce.
                if (not List.forAll(Type.isKnown, targs)) None
                else match Entail.resolve(env, tr, targs) {
                    // The instance defines the associated type.
                    case Resolution.ByInst(i, s, eqs) => match List.find(d -> d#name == a, i#assocs) {
                        case Some(d) =>
                            foreach ((x, y) <- eqs) Emit.emit(Constraint.Relate(Variance.Invariant, x, y));
                            Some(Subst.apply(Map.union(Subst.ofList(List.zip(d#params, args)), s), d#body))
                        case None => None
                    }
                    // The trait is a given: the projection is rigid. It stands for a row that is
                    // fixed, but unknown here.
                    case _ => None
                }
        }

    pub def given(tr: String, targs: List[Type], a: String, args: List[Type], p: Pred): Option[(Type, List[(Type, Type)])] = match p {
        case Pred.Equal(Type.Proj(_, tr1, targs1, a1, args1), rhs) =>
            let mine = targs ::: args;
            let theirs = targs1 ::: args1;
            if (tr == tr1 and a == a1 and List.map(Type.erase, mine) == List.map(Type.erase, theirs)) Some((rhs, List.zip(mine, theirs)))
            else None
        case _ => None
    }

}
