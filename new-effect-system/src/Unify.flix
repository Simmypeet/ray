///
/// Unification of types, up to lifetimes.
///
/// A type inference variable is bound in the store. Two types that both have a shape are taken
/// apart by `Relate.types`, which emits the constraints on their parts. Lifetimes are never
/// unified: relating two of them gives an outlives constraint. Rows are never unified either;
/// a row inside a type becomes a row equation, which `Flow` solves.
///
mod Unify {

    // -- the store -------------------------------------------------------------------------

    pub def zonk(t: Type): Type \ Store = Type.mapLeaves(zonkLeaf, t)

    pub def zonkLeaf(l: Type): Type \ Store = match l {
        case Type.Infer(v) => match Store.probe(v) {
            case Some(b) => zonk(b)
            case None    => l
        }
        case _ => l
    }

    ///
    /// Returns the normal form of `t` under what is known now.
    ///
    pub def norm(env: ConstrEnv, t: Type): Type \ {Store, Emit} = Reduce.reduce(env, zonk(t))

    pub def normLabel(env: ConstrEnv, l: Label): Label \ {Store, Emit} = Reduce.label(env, Label.mapLeaves(zonkLeaf, l))

    pub def settle(env: ConstrEnv, t: Type): Type \ Store = Run.quiet(() -> norm(env, t))

    // -- types -----------------------------------------------------------------------------

    ///
    /// `τ₁ ≤[v] τ₂`: unification, up to lifetimes.
    ///
    pub def types(env: ConstrEnv, v: Variance, t1: Type, t2: Type): Status \ {Fresh, Store, Emit, Report} =
        let a = norm(env, t1);
        let b = norm(env, t2);
        if (Type.isLifetime(a) and Type.isLifetime(b)) {
            Relate.lifetimes(v, a, b);
            Status.Done
        } else if (Type.isEffect(a) or Type.isEffect(b)) {
            Emit.emit(Constraint.RowEq(v, a, b));
            Status.Done
        } else match (a, b) {
            case (Type.Infer(x), Type.Infer(y)) => {
                if (x == y) () else Store.bind(x, b);
                Status.Done
            }
            case (Type.Infer(x), _) => bindVar(env, v, x, b, true)
            case (_, Type.Infer(y)) => bindVar(env, v, y, a, false)
            case _ =>
                if (Type.erase(a) != Type.erase(b) and (Relate.isStuck(a) or Relate.isStuck(b)))
                    // A projection that may still reduce: wait for it.
                    Status.Wait(Type.sinks(a) ::: Type.sinks(b), Nil)
                else {
                    Relate.types(env, v, a, b);
                    Status.Done
                }
        }

    ///
    /// Returns `t` with every lifetime replaced by a region of its own.
    ///
    pub def generalize(t: Type): Type \ Fresh =
        Type.mapLeaves(l -> if (Type.isLifetime(l)) Fresh.fresh(Kind.Lifetime) else l, t)

    ///
    /// Binds `?x` to the shape of `t`. The lifetimes of the binding are regions of its own,
    /// which are then related to the lifetimes of `t` at `v`. This is what keeps variance when
    /// a type is inferred: `?x ≤ &'a int32` gives `?x := &'r int32` with `'r: 'a`.
    ///
    pub def bindVar(env: ConstrEnv, v: Variance, x: IVar, t: Type, varOnLeft: Bool): Status \ {Fresh, Store, Emit, Report} =
        if (List.memberOf(x, Type.ivars(t))) {
            Report.report(TypeError.Mismatch(Type.Infer(x), t));
            Status.Done
        } else {
            let copy = generalize(t);
            Store.bind(x, copy);
            if (varOnLeft) Relate.types(env, v, copy, t) else Relate.types(env, v, t, copy);
            Status.Done
        }

}
