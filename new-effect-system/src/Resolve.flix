// The type variables in scope, with their kinds.
pub type alias Scope = Map[String, Kind]

///
/// Resolution turns a surface type into a type.
///
/// A row is built with these operations, and no other representation exists:
///
///     ε₁ + ε₂   =  the entries of both, in normal form        and requires  ε₁ ~ ε₂
///     ε − ℓ     =  every entry of ε, with ⌊ℓ⌋ added to its guard
///
/// The requirement of `+` is not part of the type. It is emitted as an obligation. In a body the
/// solver proves it; in a signature it becomes an implied bound (see `Check.settle`).
///
mod Resolve {

    pub def scopeOf(vars: List[TVar]): Scope = List.toMap(List.map(match TVar.TVar(n, k) -> (n, k), vars))

    pub def tvar(p: Param): TVar = match p {
        case Param.Param(n, k, _) => TVar.TVar(n, k)
    }

    pub def ty(env: ConstrEnv, scope: Scope, k: Kind, t: Ty): Type \ {Fresh, Emit, Report} = match t {
        case Ty.Hole => Fresh.fresh(k)
        case Ty.Lt(n) =>
            if (k != Kind.Lifetime) { Report.report(TypeError.KindMismatch("'${n}", k, Kind.Lifetime)); Fresh.fresh(k) }
            else if (n == "static") Type.Forever
            else if (Map.get(n, scope) == Some(Kind.Lifetime)) Type.Var(TVar.TVar(n, Kind.Lifetime))
            else { Report.report(TypeError.Unbound("'${n}")); Type.Forever }
        case Ty.Name(n, args) => match (Map.get(n, scope), Map.get(n, env#tycons)) {
            case (Some(k1), _) =>
                if (k1 != k) Report.report(TypeError.KindMismatch(n, k, k1)) else ();
                if (List.nonEmpty(args)) Report.report(TypeError.Arity(n, 0, List.length(args))) else ();
                Type.Var(TVar.TVar(n, k1))
            case (None, Some(d)) =>
                if (k != Kind.Star) Report.report(TypeError.KindMismatch(n, k, Kind.Star)) else ();
                Type.Con(n, arguments(env, scope, n, List.map(fst, d#params), args))
            case (None, None) => { Report.report(TypeError.Unbound(n)); Fresh.fresh(k) }
        }
        case Ty.Fn(ps, r, e) =>
            let ps1 = List.map(ty(env, scope, Kind.Star), ps);
            let r1 = ty(env, scope, Kind.Star, r);
            let e1 = ty(env, scope, Kind.Effect, e);
            Type.Fn(ps1, r1, e1)
        case Ty.Proj(tr, targs, a, args) => match Map.get(tr, env#traits) {
            case Some(d) => match List.find(x -> x#name == a, d#assocs) {
                case Some(assoc) =>
                    if (assoc#kind != k) Report.report(TypeError.KindMismatch("${tr}.${a}", k, assoc#kind)) else ();
                    let targs1 = arguments(env, scope, tr, List.map(match TVar.TVar(_, k1) -> k1, d#params), targs);
                    let args1 = arguments(env, scope, a, List.map(match TVar.TVar(_, k1) -> k1, assoc#params), args);
                    Type.Proj(assoc#kind, tr, targs1, a, args1)
                case None => { Report.report(TypeError.Unbound("${tr}.${a}")); Fresh.fresh(k) }
            }
            case None => { Report.report(TypeError.Unbound(tr)); Fresh.fresh(k) }
        }
        case Ty.Row(_)      => row(env, scope, k, t)
        case Ty.Union(_, _) => row(env, scope, k, t)
        case Ty.Minus(_, _) => row(env, scope, k, t)
    }

    ///
    /// Resolves a row that is written with `{…}`, `+` or `-`.
    ///
    pub def row(env: ConstrEnv, scope: Scope, k: Kind, t: Ty): Type \ {Fresh, Emit, Report} = {
        if (k != Kind.Effect) Report.report(TypeError.KindMismatch("a row", k, Kind.Effect)) else ();
        match t {
            // `{ℓ₁, ℓ₂}` is `{ℓ₁} + {ℓ₂}`.
            case Ty.Row(ls) =>
                List.foldLeft((acc, l) -> merge(acc, Row.ofLabel(l)), Row.empty(), List.filterMap(label(env, scope), ls))
            case Ty.Union(a, b) =>
                let e1 = ty(env, scope, Kind.Effect, a);
                let e2 = ty(env, scope, Kind.Effect, b);
                merge(e1, e2)
            case Ty.Minus(a, l) =>
                let e = ty(env, scope, Kind.Effect, a);
                match label(env, scope, l) {
                    case Some(l1) => Row.minus(e, l1)
                    case None     => e
                }
            case _ => ty(env, scope, Kind.Effect, t)
        }
    }

    ///
    /// `ε₁ + ε₂`, with the obligation `ε₁ ~ ε₂`.
    ///
    pub def merge(e1: Type, e2: Type): Type \ Emit =
        if (e1 == Row.empty() or e2 == Row.empty()) Row.union(e1, e2)
        else {
            Emit.emit(Constraint.Holds(Pred.Agree(e1, e2)));
            Row.union(e1, e2)
        }

    ///
    /// Resolves the arguments of `n` against the kinds of its parameters.
    ///
    pub def arguments(env: ConstrEnv, scope: Scope, n: String, kinds: List[Kind], args: List[Ty]): List[Type] \ {Fresh, Emit, Report} =
        if (List.length(kinds) != List.length(args)) {
            Report.report(TypeError.Arity(n, List.length(kinds), List.length(args)));
            List.map(k -> Fresh.fresh(k), kinds)
        } else List.zipWith((k, a) -> ty(env, scope, k, a), kinds, args)

    ///
    /// Resolves a label `E[τ…]`.
    ///
    pub def label(env: ConstrEnv, scope: Scope, t: Ty): Option[Label] \ {Fresh, Emit, Report} = match t {
        case Ty.Name(n, args) => match Map.get(n, env#effects) {
            case Some(d) => Some(Label.Label(n, arguments(env, scope, n, List.map(match (TVar.TVar(_, k), _) -> k, d#params), args)))
            case None    => { Report.report(TypeError.Unbound(n)); None }
        }
        case _ => { Report.report(TypeError.IllFormed("a label is an effect with its arguments")); None }
    }

    ///
    /// Resolves a predicate of a where clause.
    ///
    pub def bound(env: ConstrEnv, scope: Scope, b: Bound): List[Pred] \ {Fresh, Emit, Report} = match b {
        case Bound.Implements(tr, args) => match Map.get(tr, env#traits) {
            case Some(d) => Pred.Implements(tr, arguments(env, scope, tr, List.map(match TVar.TVar(_, k) -> k, d#params), args)) :: Nil
            case None    => { Report.report(TypeError.Unbound(tr)); Nil }
        }
        case Bound.Equal(lhs, rhs) =>
            let k = kindOfProj(env, lhs);
            let t1 = ty(env, scope, k, lhs);
            let t2 = ty(env, scope, k, rhs);
            Pred.Equal(t1, t2) :: Nil
        case Bound.Agree(a, c) =>
            let e1 = ty(env, scope, Kind.Effect, a);
            let e2 = ty(env, scope, Kind.Effect, c);
            Pred.Agree(e1, e2) :: Nil
        case Bound.Outlives(a, c) =>
            let a1 = ty(env, scope, Kind.Lifetime, Ty.Lt(a));
            let c1 = ty(env, scope, Kind.Lifetime, Ty.Lt(c));
            Pred.Outlives(a1, c1) :: Nil
    }

    pub def kindOfProj(env: ConstrEnv, t: Ty): Kind = match t {
        case Ty.Proj(tr, _, a, _) => match Map.get(tr, env#traits) {
            case Some(d) => match List.find(x -> x#name == a, d#assocs) {
                case Some(assoc) => assoc#kind
                case None        => Kind.Star
            }
            case None => Kind.Star
        }
        case _ => Kind.Star
    }

    ///
    /// The agreements that the rows of a declaration need, as predicates.
    ///
    pub def agreements(obligations: List[Constraint]): List[Pred] =
        List.filterMap(c -> match c {
            case Constraint.Holds(Pred.Agree(e1, e2)) => Some(Pred.Agree(e1, e2))
            case _                                    => None
        }, obligations)

}
