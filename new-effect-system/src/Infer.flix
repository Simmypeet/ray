// The local variables in scope, with their types.
pub type alias Locals = Map[String, Type]

///
/// The ambient row: what the code at this point may perform.
///
/// `base` is the row of the enclosing function or lambda. `handlers` are the labels of the
/// `run`s between this point and that function, innermost first. Together they stand for
///
///     {ℓ₁} + (({ℓ₂} + ((… base …) − ⌊ℓ₂⌋)) − ⌊ℓ₁⌋)
///
/// A handler replaces one handler of the record it was given, and passes the rest on.
///
pub type alias Ambient = { base = Type, handlers = List[Label] }

///
/// Constraint generation: `Γ; A ⊢ t : τ`.
///
/// An expression is checked against the ambient row `A`. Nothing computes "the effect of an
/// expression": every call and every operation is compared with `A` where it stands. A row
/// meets another row only there, and where a function value is given a type.
///
/// Every function returns the type of the expression, and the row it introduces if it is a call,
/// an application or an operation. That row is only used by `Probe`.
///
mod Infer {

    pub def int32(): Type = Type.Con("int32", Nil)

    pub def bool(): Type = Type.Con("bool", Nil)

    pub def unit(): Type = Type.Con("unit", Nil)

    pub def expr(env: ConstrEnv, scope: Scope, locals: Locals, amb: Ambient, e0: Expr): (Type, Type) \ {Fresh, Emit, Report} = match e0 {
        case Expr.Var(x)                           => variable(locals, x)
        case Expr.Int(_)                           => (int32(), Row.empty())
        case Expr.Bool(_)                          => (bool(), Row.empty())
        case Expr.Unit                             => (unit(), Row.empty())
        case Expr.Let(x, e1, e2)                   => letIn(env, scope, locals, amb, x, e1, e2)
        case Expr.Seq(e1, e2)                      => sequence(env, scope, locals, amb, e1, e2)
        case Expr.If(c, e1, e2)                    => ifElse(env, scope, locals, amb, c, e1, e2)
        case Expr.Borrow(e1)                       => borrow(env, scope, locals, amb, e1)
        case Expr.Ann(e1, t)                       => annotated(env, scope, locals, amb, e1, t)
        case Expr.Probe(name, e1)                  => probe(env, scope, locals, amb, name, e1)
        case Expr.Lambda(params, annotation, body) => lambda(env, scope, locals, params, annotation, body)
        case Expr.Apply(f, args)                   => apply(env, scope, locals, amb, f, args)
        case Expr.Call(f, explicit, args)          => call(env, scope, locals, amb, f, explicit, args)
        case Expr.Perform(eff0, explicit, op, args) => perform(env, scope, locals, amb, eff0, explicit, op, args)
        case Expr.Run(body, eff0, explicit, clauses) => runWith(env, scope, locals, amb, body, eff0, explicit, clauses)
    }

    ///
    /// The row `row` is introduced where `amb` is allowed.
    ///
    pub def introduce(amb: Ambient, row: Type): Unit \ Emit =
        Emit.emit(Constraint.Sub(Variance.Covariant, row, amb#handlers, amb#base))

    ///
    /// (T-Var) A variable performs nothing.
    ///
    pub def variable(locals: Locals, x: String): (Type, Type) \ {Fresh, Report} = match Map.get(x, locals) {
        case Some(t) => (t, Row.empty())
        case None    => {
            Report.report(TypeError.Unbound(x));
            (Fresh.fresh(Kind.Star), Row.empty())
        }
    }

    ///
    /// The parts of an expression are checked against the same ambient row. No rule relates
    /// what one part performs to what another performs.
    ///
    pub def letIn(env: ConstrEnv, scope: Scope, locals: Locals, amb: Ambient, x: String, e1: Expr, e2: Expr): (Type, Type) \ {Fresh, Emit, Report} =
        let (t1, _) = expr(env, scope, locals, amb, e1);
        let (t2, _) = expr(env, scope, Map.insert(x, t1, locals), amb, e2);
        (t2, Row.empty())

    pub def sequence(env: ConstrEnv, scope: Scope, locals: Locals, amb: Ambient, e1: Expr, e2: Expr): (Type, Type) \ {Fresh, Emit, Report} =
        let _ = expr(env, scope, locals, amb, e1);
        let (t2, _) = expr(env, scope, locals, amb, e2);
        (t2, Row.empty())

    pub def ifElse(env: ConstrEnv, scope: Scope, locals: Locals, amb: Ambient, c: Expr, e1: Expr, e2: Expr): (Type, Type) \ {Fresh, Emit, Report} =
        let (tc, _) = expr(env, scope, locals, amb, c);
        let (t1, _) = expr(env, scope, locals, amb, e1);
        let (t2, _) = expr(env, scope, locals, amb, e2);
        let t = Fresh.fresh(Kind.Star);
        Emit.emit(Constraint.Relate(Variance.Covariant, tc, bool()));
        Emit.emit(Constraint.Relate(Variance.Covariant, t1, t));
        Emit.emit(Constraint.Relate(Variance.Covariant, t2, t));
        (t, Row.empty())

    pub def borrow(env: ConstrEnv, scope: Scope, locals: Locals, amb: Ambient, e1: Expr): (Type, Type) \ {Fresh, Emit, Report} =
        let (t1, _) = expr(env, scope, locals, amb, e1);
        (Type.Con("Ref", Fresh.fresh(Kind.Lifetime) :: t1 :: Nil), Row.empty())

    pub def annotated(env: ConstrEnv, scope: Scope, locals: Locals, amb: Ambient, e1: Expr, t: Ty): (Type, Type) \ {Fresh, Emit, Report} =
        let (t1, r1) = expr(env, scope, locals, amb, e1);
        let t2 = Resolve.ty(env, scope, Kind.Star, t);
        Emit.emit(Constraint.Relate(Variance.Covariant, t1, t2));
        (t2, r1)

    pub def probe(env: ConstrEnv, scope: Scope, locals: Locals, amb: Ambient, name: String, e1: Expr): (Type, Type) \ {Fresh, Emit, Report} =
        let (t1, r1) = expr(env, scope, locals, amb, e1);
        Emit.emit(Constraint.Probe(name, t1, r1));
        (t1, r1)

    ///
    /// (T-Lambda) Creating a closure performs nothing. Its body is checked against a row `ρ` of
    /// its own, which is part of the type of the closure. Inference picks the least such row:
    /// what flows into `ρ`. An annotation, or the type the closure is passed at, can ask for a
    /// larger one.
    ///
    pub def lambda(env: ConstrEnv, scope: Scope, locals: Locals, params: List[(String, Ty)], annotation: Option[Ty], body: Expr): (Type, Type) \ {Fresh, Emit, Report} =
        let ps = List.map(match (x, t) -> (x, Resolve.ty(env, scope, Kind.Star, t)), params);
        let rho = Fresh.fresh(Kind.Effect);
        let inner = { base = rho, handlers = Nil };
        let (tb, _) = expr(env, scope, List.foldLeft((acc, p) -> Map.insert(fst(p), snd(p), acc), locals, ps), inner, body);
        match annotation {
            case Some(a) => Emit.emit(Constraint.RowEq(Variance.Invariant, rho, Resolve.ty(env, scope, Kind.Effect, a)))
            case None    => ()
        };
        (Type.Fn(List.map(snd, ps), tb, rho), Row.empty())

    ///
    /// (T-Apply) A call of a function value introduces the row of its type.
    ///
    pub def apply(env: ConstrEnv, scope: Scope, locals: Locals, amb: Ambient, f: Expr, args: List[Expr]): (Type, Type) \ {Fresh, Emit, Report} =
        let (tf, _) = expr(env, scope, locals, amb, f);
        let targs = List.map(a -> fst(expr(env, scope, locals, amb, a)), args);
        let ps = List.map(_ -> Fresh.fresh(Kind.Star), args);
        let r = Fresh.fresh(Kind.Star);
        let rho = Fresh.fresh(Kind.Effect);
        Emit.emit(Constraint.Relate(Variance.Covariant, tf, Type.Fn(ps, r, rho)));
        foreach ((ta, p) <- List.zip(targs, ps)) Emit.emit(Constraint.Relate(Variance.Covariant, ta, p));
        introduce(amb, rho);
        (r, rho)

    ///
    /// (T-Call) `f : ∀ α… . (τ…) → τ ! ε_f where Φ`. The call introduces `σε_f`, and has to prove
    /// `σΦ`: the where clause of the callee, with the agreements its signature implies.
    ///
    pub def call(env: ConstrEnv, scope: Scope, locals: Locals, amb: Ambient, f: String, explicit: List[Ty], args: List[Expr]): (Type, Type) \ {Fresh, Emit, Report} =
        match Map.get(f, env#fns) {
            case Some(Scheme.Forall(vars, preds, body)) =>
                let given = List.zipWith((v, t) -> match v {
                    case TVar.TVar(_, k) => Resolve.ty(env, scope, k, t)
                }, vars, explicit);
                let (wanted, t) = Scheme.instantiate(Scheme.Forall(vars, preds, body), given);
                let targs = List.map(a -> fst(expr(env, scope, locals, amb, a)), args);
                match t {
                    case Type.Fn(ps, r, row) =>
                        if (List.length(ps) != List.length(args)) Report.report(TypeError.Arity(f, List.length(ps), List.length(args))) else ();
                        foreach (p <- wanted) Emit.emit(Constraint.Holds(p));
                        foreach ((ta, p) <- List.zip(targs, ps)) Emit.emit(Constraint.Relate(Variance.Covariant, ta, p));
                        introduce(amb, row);
                        (r, row)
                    case _ => (Fresh.fresh(Kind.Star), Row.empty())
                }
            case None => {
                Report.report(TypeError.Unbound(f));
                (Fresh.fresh(Kind.Star), Row.empty())
            }
        }

    ///
    /// (T-Perform) `E[υ…].op(t…)` introduces `{E[υ…]}`. Arguments of the effect that are not
    /// written are inference variables.
    ///
    pub def perform(env: ConstrEnv, scope: Scope, locals: Locals, amb: Ambient, eff0: String, explicit: List[Ty], op: String, args: List[Expr]): (Type, Type) \ {Fresh, Emit, Report} =
        match operation(env, scope, eff0, explicit, op) {
            case Some((l, ps, r)) =>
                let targs = List.map(a -> fst(expr(env, scope, locals, amb, a)), args);
                if (List.length(ps) != List.length(args)) Report.report(TypeError.Arity("${eff0}.${op}", List.length(ps), List.length(args))) else ();
                foreach ((ta, p) <- List.zip(targs, ps)) Emit.emit(Constraint.Relate(Variance.Covariant, ta, p));
                introduce(amb, Row.ofLabel(l));
                (r, Row.ofLabel(l))
            case None => (Fresh.fresh(Kind.Star), Row.empty())
        }

    ///
    /// (T-Run) The body is checked against the ambient row with the handled label in front:
    /// `{ℓ} + (A − ⌊ℓ⌋)`. The clauses are checked against `A`.
    ///
    /// Nothing is required of what the body performs besides `ℓ`. An effect that has the
    /// instance of `ℓ` without showing it, such as an opaque row, is handled here too, and that
    /// is the obligation `x ◁ ℓ` that `Flow.through` emits.
    ///
    pub def runWith(env: ConstrEnv, scope: Scope, locals: Locals, amb: Ambient, body: Expr, eff0: String, explicit: List[Ty], clauses: List[Clause]): (Type, Type) \ {Fresh, Emit, Report} =
        match handled(env, scope, eff0, explicit) {
            case Some((l, s, d)) =>
                let inner = { handlers = l :: amb#handlers | amb };
                let (tb, _) = expr(env, scope, locals, inner, body);
                foreach (c <- clauses) clause(env, scope, locals, amb, s, d, c);
                foreach (o <- d#ops) {
                    if (List.exists(match Clause.Clause(n, _, _) -> n == o#name, clauses)) ()
                    else Report.report(TypeError.IllFormed("the handler of `${eff0}` has no clause for `${o#name}`"))
                };
                (tb, Row.empty())
            case None => expr(env, scope, locals, amb, body)
        }

    ///
    /// Returns the label of `E[υ…].op`, with the parameter types and the result type of `op`.
    ///
    pub def operation(env: ConstrEnv, scope: Scope, eff0: String, explicit: List[Ty], op: String): Option[(Label, List[Type], Type)] \ {Fresh, Emit, Report} =
        match handled(env, scope, eff0, explicit) {
            case Some((l, s, d)) => match List.find(o -> o#name == op, d#ops) {
                case Some(o) => Some((l, List.map(Subst.apply(s), o#params), Subst.apply(s, o#ret)))
                case None    => { Report.report(TypeError.Unbound("${eff0}.${op}")); None }
            }
            case None => None
        }

    ///
    /// Returns the label `E[υ…]`, with the substitution `[parameters of E ↦ υ…]`.
    ///
    pub def handled(env: ConstrEnv, scope: Scope, eff0: String, explicit: List[Ty]): Option[(Label, Subst, EffectDecl)] \ {Fresh, Emit, Report} =
        match Map.get(eff0, env#effects) {
            case Some(d) =>
                let vars = List.map(fst, d#params);
                let given = List.zipWith((v, t) -> match v {
                    case TVar.TVar(_, k) => Resolve.ty(env, scope, k, t)
                }, vars, explicit);
                let pairs = Scheme.fill(vars, given);
                Some((Label.Label(eff0, List.map(snd, pairs)), Subst.ofList(pairs), d))
            case None => { Report.report(TypeError.Unbound(eff0)); None }
        }

    ///
    /// Checks one clause of a handler against its operation, under the ambient row of the `run`.
    ///
    pub def clause(env: ConstrEnv, scope: Scope, locals: Locals, amb: Ambient, s: Subst, d: EffectDecl, c: Clause): Unit \ {Fresh, Emit, Report} = match c {
        case Clause.Clause(op, xs, body) => match List.find(o -> o#name == op, d#ops) {
            case Some(o) =>
                if (List.length(xs) != List.length(o#params)) Report.report(TypeError.Arity("${d#name}.${op}", List.length(o#params), List.length(xs))) else ();
                let inner = List.foldLeft((acc, p) -> Map.insert(fst(p), Subst.apply(s, snd(p)), acc), locals, List.zip(xs, o#params));
                let (t, _) = expr(env, scope, inner, amb, body);
                let ret = Subst.apply(s, o#ret);
                // A clause of an operation that returns `unit` discards the value of its body.
                if (ret == unit()) () else Emit.emit(Constraint.Relate(Variance.Covariant, t, ret))
            case None => Report.report(TypeError.Unbound("${d#name}.${op}"))
        }
    }

}
