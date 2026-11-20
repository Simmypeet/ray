///
/// Short names for writing programs as values. There is no parser.
///
mod Dsl {

    // -- types -----------------------------------------------------------------------------

    pub def n(name: String): Ty = Ty.Name(name, Nil)

    pub def ap(name: String, args: List[Ty]): Ty = Ty.Name(name, args)

    pub def int32(): Ty = n("int32")

    pub def bool(): Ty = n("bool")

    pub def unit(): Ty = n("unit")

    pub def lt(name: String): Ty = Ty.Lt(name)

    /// `&'l t`
    pub def refTo(l: String, t: Ty): Ty = Ty.Name("Ref", Ty.Lt(l) :: t :: Nil)

    /// `def(ps…) -> r \ row`
    pub def fnTy(ps: List[Ty], r: Ty, row: Ty): Ty = Ty.Fn(ps, r, row)

    /// `{}`
    pub def none(): Ty = Ty.Row(Nil)

    /// `{ℓ, …}`
    pub def labels(ls: List[Ty]): Ty = Ty.Row(ls)

    /// `a + b`: the merge. The operands may overlap, and agree where they do.
    pub def plus(a: Ty, b: Ty): Ty = Ty.Union(a, b)

    /// `a - ℓ`: the row `a` without the instance of the label `ℓ`.
    pub def minus(a: Ty, l: Ty): Ty = Ty.Minus(a, l)

    /// `tr[targs…].a`
    pub def proj(tr: String, targs: List[Ty], a: String): Ty = Ty.Proj(tr, targs, a, Nil)

    // -- parameters ------------------------------------------------------------------------

    pub def tyParam(name: String): Param = Param.Param(name, Kind.Star, Variance.Invariant)

    pub def effParam(name: String): Param = Param.Param(name, Kind.Effect, Variance.Invariant)

    pub def ltParam(name: String): Param = Param.Param(name, Kind.Lifetime, Variance.Invariant)

    pub def co(p: Param): Param = match p {
        case Param.Param(name, k, _) => Param.Param(name, k, Variance.Covariant)
    }

    pub def contra(p: Param): Param = match p {
        case Param.Param(name, k, _) => Param.Param(name, k, Variance.Contravariant)
    }

    // -- declarations ----------------------------------------------------------------------

    /// `def name() -> unit \ {}`, to be refined with the functions below.
    pub def sig(name: String): Sig = { name = name, tparams = Nil, params = Nil, ret = unit(), row = none(), bounds = Nil }

    pub def generic(ps: List[Param], s: Sig): Sig = { tparams = ps | s }

    pub def taking(ps: List[(String, Ty)], s: Sig): Sig = { params = ps | s }

    pub def returning(t: Ty, s: Sig): Sig = { ret = t | s }

    pub def performing(row: Ty, s: Sig): Sig = { row = row | s }

    pub def given(bs: List[Bound], s: Sig): Sig = { bounds = bs | s }

    pub def defn(s: Sig, body: Expr): Decl = Decl.Def(s, body)

    pub def op(name: String, params: List[Ty], ret: Ty): OpDecl = { name = name, params = params, ret = ret }

    /// `eff name { def op(): unit }` with no parameters.
    pub def simpleEffect(name: String, opName: String): Decl = Decl.Effect(name, Nil, op(opName, Nil, unit()) :: Nil)

    /// `inst name[tparams] for traitName[args]`, to be refined with the functions below.
    pub def inst(name: String, tparams: List[Param], traitName: String, args: List[Ty]): InstSig =
        { name = name, tparams = tparams, traitName = traitName, args = args, bounds = Nil, assocs = Nil, methods = Nil }

    pub def requiring(bs: List[Bound], i: InstSig): InstSig = { bounds = bs | i }

    pub def defining(name: String, body: Ty, i: InstSig): InstSig =
        { assocs = i#assocs ::: ({ name = name, params = Nil, body = body } :: Nil) | i }

    pub def implementing(name: String, body: Expr, i: InstSig): InstSig =
        { methods = i#methods ::: ((name, body) :: Nil) | i }

    // -- expressions -----------------------------------------------------------------------

    pub def v(x: String): Expr = Expr.Var(x)

    pub def call(f: String, args: List[Expr]): Expr = Expr.Call(f, Nil, args)

    /// `E.op(args…)`: the arguments of the effect are inferred.
    pub def perform(e: String, opName: String, args: List[Expr]): Expr = Expr.Perform(e, Nil, opName, args)

    /// `E[targs…].op(args…)`
    pub def performAt(e: String, targs: List[Ty], opName: String, args: List[Expr]): Expr = Expr.Perform(e, targs, opName, args)

    /// `e₁; e₂; …`
    pub def seq(es: List[Expr]): Expr = match es {
        case Nil       => Expr.Unit
        case e :: Nil  => e
        case e :: rest => Expr.Seq(e, seq(rest))
    }

    /// `() -> body`
    pub def thunk(body: Expr): Expr = Expr.Lambda(Nil, None, body)

    /// `run body with E { clauses }`: the arguments of the effect are inferred.
    pub def handle(body: Expr, e: String, clauses: List[Clause]): Expr = Expr.Run(body, e, Nil, clauses)

    /// `run body with E[targs…] { clauses }`
    pub def handleAt(body: Expr, e: String, targs: List[Ty], clauses: List[Clause]): Expr = Expr.Run(body, e, targs, clauses)

    /// `def op(params…): body`
    pub def on(opName: String, params: List[String], body: Expr): Clause = Clause.Clause(opName, params, body)

    pub def probe(name: String, e: Expr): Expr = Expr.Probe(name, e)

    pub def borrow(e: Expr): Expr = Expr.Borrow(e)

}
