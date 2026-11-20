///
/// The result of checking a program: the errors, each with the declaration it is in, and the
/// type and row of every probe, under the name `declaration.probe`.
///
pub type alias Checked = {
    errors = List[(String, TypeError)],
    probes = Map[String, (Type, Type)]
}

///
/// Checks a program: declarations first, then the body of every function and method.
///
mod Check {

    pub def program(decls: List[Decl]): Checked = Run.fresh(() -> {
        let (env, errs1) = environmentOf(decls);
        let results = List.map(d -> {
            let (probes, errs) = Run.reports(() -> bodies(env, d));
            (probes, tagged(d, errs))
        }, decls);
        {
            errors = errs1 ::: List.flatMap(snd, results),
            probes = List.foldLeft((acc, r) -> Map.union(acc, fst(r)), Map.empty(), results)
        }
    })

    ///
    /// Returns the environment of a program: its declarations, with no givens.
    ///
    pub def environment(decls: List[Decl]): ConstrEnv = Run.fresh(() -> fst(environmentOf(decls)))

    pub def environmentOf(decls: List[Decl]): (ConstrEnv, List[(String, TypeError)]) \ Fresh =
        let (env, errs) = signatures(headers(decls), decls);
        (settle(env), errs)

    pub def nameOf(d: Decl): String = match d {
        case Decl.Struct(n, _)      => n
        case Decl.Effect(n, _, _)   => n
        case Decl.Trait(n, _, _, _) => n
        case Decl.Inst(i)           => i#name
        case Decl.Def(s, _)         => s#name
    }

    pub def tagged(d: Decl, errs: List[TypeError]): List[(String, TypeError)] =
        List.map(e -> (nameOf(d), e), errs)

    // -- declarations ----------------------------------------------------------------------

    ///
    /// The names and the parameters of structs, effects and traits. These are needed to resolve
    /// any type.
    ///
    pub def headers(decls: List[Decl]): ConstrEnv =
        List.foldLeft((env, d) -> match d {
            case Decl.Struct(n, ps) =>
                let decl = { name = n, params = List.map(match Param.Param(_, k, v) -> (k, v), ps) };
                { tycons = Map.insert(n, decl, env#tycons) | env }
            case Decl.Effect(n, ps, _) =>
                let decl = { name = n, params = List.map(p -> (Resolve.tvar(p), variance(p)), ps), ops = Nil };
                { effects = Map.insert(n, decl, env#effects) | env }
            case Decl.Trait(n, ps, assocs, sigs) =>
                let decl = {
                    name    = n,
                    params  = List.map(Resolve.tvar, ps),
                    assocs  = List.map(a -> { name = a#name, params = List.map(Resolve.tvar, a#params), kind = a#kind }, assocs),
                    methods = List.map(s -> (s#name, List.map(fst, s#params)), sigs)
                };
                { traits = Map.insert(n, decl, env#traits) | env }
            case _ => env
        }, ConstrEnv.prelude(), decls)

    pub def variance(p: Param): Variance = match p {
        case Param.Param(_, _, v) => v
    }

    pub def kinds(vars: List[TVar]): List[Kind] = List.map(match TVar.TVar(_, k) -> k, vars)

    ///
    /// Resolves the signatures: operations, methods, instances and functions.
    ///
    pub def signatures(env0: ConstrEnv, decls: List[Decl]): (ConstrEnv, List[(String, TypeError)]) \ Fresh =
        List.foldLeft((acc, d) -> {
            let (env, errs) = acc;
            let (env1, errs1) = Run.reports(() -> signature(env, d));
            (env1, errs ::: tagged(d, errs1))
        }, (env0, Nil), decls)

    pub def signature(env: ConstrEnv, d: Decl): ConstrEnv \ {Fresh, Report} = match d {
        case Decl.Struct(_, _) => env
        case Decl.Effect(n, ps, ops) =>
            let vars = List.map(Resolve.tvar, ps);
            let scope = Resolve.scopeOf(vars);
            let ops1 = Run.quiet(() -> List.map(o -> {
                let params = List.map(Resolve.ty(env, scope, Kind.Star), o#params);
                let ret = Resolve.ty(env, scope, Kind.Star, o#ret);
                { name = o#name, params = params, ret = ret }
            }, ops));
            let decl = { name = n, params = List.map(p -> (Resolve.tvar(p), variance(p)), ps), ops = ops1 };
            { effects = Map.insert(n, decl, env#effects) | env }
        case Decl.Trait(n, ps, _, sigs) =>
            // A method is a function with the parameters of the trait, and the trait as a bound.
            let vars = List.map(Resolve.tvar, ps);
            let self = Pred.Implements(n, List.map(v -> Type.Var(v), vars));
            let fns = List.foldLeft((acc, s) -> Map.insert("${n}.${s#name}", scheme(env, vars, self :: Nil, s), acc), env#fns, sigs);
            { fns = fns | env }
        case Decl.Inst(i) => match instDecl(env, i) {
            case Some(decl) => { insts = env#insts ::: (decl :: Nil) | env }
            case None       => env
        }
        case Decl.Def(s, _) => { fns = Map.insert(s#name, scheme(env, Nil, Nil, s), env#fns) | env }
    }

    ///
    /// Resolves a signature into a scheme `∀ α… . Φ ⇒ (τ…) → τ ! ε`.
    ///
    /// `Φ` is the where clause, and the agreements that the rows of the signature need: one for
    /// each `+` that is written. `settle` turns them into the bounds the signature implies.
    ///
    pub def scheme(env: ConstrEnv, outer: List[TVar], first: List[Pred], s: Sig): Scheme \ {Fresh, Report} =
        let vars = outer ::: List.map(Resolve.tvar, s#tparams);
        let scope = Resolve.scopeOf(vars);
        let ((t, bounds), obligations) = Run.emits(() -> {
            let ps = List.map(match (_, p) -> Resolve.ty(env, scope, Kind.Star, p), s#params);
            let r = Resolve.ty(env, scope, Kind.Star, s#ret);
            let e = Resolve.ty(env, scope, Kind.Effect, s#row);
            let bs = List.flatMap(Resolve.bound(env, scope), s#bounds);
            (Type.Fn(ps, r, e), bs)
        });
        Scheme.Forall(vars, List.distinct(first ::: bounds ::: Resolve.agreements(obligations)), t)

    pub def instDecl(env: ConstrEnv, i: InstSig): Option[InstDecl] \ {Fresh, Report} = match Map.get(i#traitName, env#traits) {
        case Some(tr) =>
            let vars = List.map(Resolve.tvar, i#tparams);
            let scope = Resolve.scopeOf(vars);
            let ((head, bounds, assocs), obligations) = Run.emits(() -> {
                let h = Resolve.arguments(env, scope, i#traitName, kinds(tr#params), i#args);
                let bs = List.flatMap(Resolve.bound(env, scope), i#bounds);
                let ds = List.filterMap(assocDef(env, scope, tr), i#assocs);
                (h, bs, ds)
            });
            headShape(head);
            foreach (a <- tr#assocs) {
                if (List.exists(d -> d#name == a#name, assocs)) ()
                else Report.report(TypeError.IllFormed("the instance does not define `${a#name}`"))
            };
            Some({
                name      = i#name,
                vars      = vars,
                traitName = i#traitName,
                head      = head,
                preds     = List.distinct(bounds ::: Resolve.agreements(obligations)),
                assocs    = assocs
            })
        case None => {
            Report.report(TypeError.Unbound(i#traitName));
            None
        }
    }

    pub def assocDef(env: ConstrEnv, scope: Scope, tr: TraitDecl, a: AssocImpl): Option[AssocDef] \ {Fresh, Emit, Report} =
        match List.find(d -> d#name == a#name, tr#assocs) {
            case Some(d) =>
                if (List.length(d#params) != List.length(a#params)) Report.report(TypeError.Arity(a#name, List.length(d#params), List.length(a#params))) else ();
                let params = List.zipWith((n, k) -> TVar.TVar(n, k), a#params, kinds(d#params));
                let body = Resolve.ty(env, Map.union(Resolve.scopeOf(params), scope), d#kind, a#body);
                Some({ name = a#name, params = params, body = body })
            case None => {
                Report.report(TypeError.Unbound("${tr#name}.${a#name}"));
                None
            }
        }

    ///
    /// Rejects a head that can never match in one way only:
    ///
    /// - a row with two effect variables that no other argument of the head binds, such as
    ///   `Runner[e₁ + e₂]`: the entries of the goal could go to either;
    /// - a row with a guard, such as `Runner[e − IO]`: `e` could have `IO` or not.
    ///
    pub def headShape(head: List[Type]): Unit \ Report =
        let bare = List.filterMap(t -> match t {
            case Type.Var(v) => Some(v)
            case _           => None
        }, head);
        foreach (row <- List.flatMap(Type.rowsIn, head)) {
            let gs = Row.view(row);
            let rests = List.filterMap(g -> match g {
                case Guarded.Guarded(Entry.Atom(Type.Var(v)), _) => if (List.memberOf(v, bare)) None else Some(Type.Var(v))
                case _                                           => None
            }, gs);
            if (List.length(rests) > 1)
                Report.report(TypeError.IllFormed("the row `${Type.fmt(row)}` of the head has several rests (${Type.fmtAll(rests)}), and no other argument binds them"))
            else ();
            if (List.exists(g -> List.nonEmpty(Guarded.guard(g)), gs))
                Report.report(TypeError.IllFormed("the row `${Type.fmt(row)}` of the head removes an instance: write the head without `-`"))
            else ()
        }

    // -- implied bounds --------------------------------------------------------------------

    ///
    /// Turns the agreements of every signature into the bounds it implies, as `&'a t` implies
    /// `t: 'a`. The body may assume them, and every caller proves them.
    ///
    /// This runs once all the declarations are known, because a row of a signature is reduced
    /// first: `Reader[(a, b)].Eff` implies what the row it reduces to implies.
    ///
    pub def settle(env: ConstrEnv): ConstrEnv =
        let fns = Map.map(sc -> match sc {
            case Scheme.Forall(vars, preds, t) => Scheme.Forall(vars, implied(env, preds, t :: Nil), t)
        }, env#fns);
        let insts = List.map(i -> { preds = implied(env, i#preds, Nil) | i }, env#insts);
        { fns = fns, insts = insts | env }

    ///
    /// Splits each agreement of `preds` into facts about single entries, and adds the facts that
    /// the rows of `types` need once they are reduced.
    ///
    pub def implied(env: ConstrEnv, preds: List[Pred], types: List[Type]): List[Pred] =
        let others = List.filter(p -> match p {
            case Pred.Agree(_, _) => false
            case _                => true
        }, preds);
        let env1 = ConstrEnv.withGivens(others, env);
        let reduce = t -> Run.quiet(() -> Reduce.reduce(env1, t));
        let stated = List.flatMap(p -> match p {
            case Pred.Agree(e1, e2) => Agree.facts(env1, reduce(e1), reduce(e2))
            case _                  => p :: Nil
        }, preds);
        let formed = List.flatMap(row -> pairwise(env1, Row.view(reduce(row))), List.flatMap(Type.rowsIn, types));
        List.distinct(stated ::: formed)

    ///
    /// The facts that make the entries `gs` of one row agree with each other.
    ///
    pub def pairwise(env: ConstrEnv, gs: List[Guarded]): List[Pred] = match gs {
        case Nil       => Nil
        case g :: rest => List.flatMap(h -> Agree.facts(env, Row.ofGuarded(g), Row.ofGuarded(h)), rest) ::: pairwise(env, rest)
    }

    // -- bodies ----------------------------------------------------------------------------

    pub def bodies(env: ConstrEnv, d: Decl): Map[String, (Type, Type)] \ {Fresh, Report} = match d {
        case Decl.Def(s, e) => match Map.get(s#name, env#fns) {
            case Some(Scheme.Forall(vars, preds, Type.Fn(ps, r, row))) =>
                let locals = List.toMap(List.zip(List.map(fst, s#params), ps));
                named(s#name, body(ConstrEnv.withGivens(preds, env), Resolve.scopeOf(vars), locals, e, r, row))
            case _ => Map.empty()
        }
        case Decl.Inst(i) => match List.find(x -> x#name == i#name, env#insts) {
            case Some(inst) =>
                List.foldLeft((acc, m) -> Map.union(acc, named("${i#name}.${fst(m)}", method(env, inst, fst(m), snd(m)))), Map.empty(), i#methods)
            case None => Map.empty()
        }
        case _ => Map.empty()
    }

    pub def named(prefix: String, probes: Map[String, a]): Map[String, a] =
        Map.foldLeftWithKey((acc, k, v) -> Map.insert("${prefix}.${k}", v, acc), Map.empty(), probes)

    ///
    /// Checks a method of an instance against the signature of the trait, with the parameters of
    /// the trait replaced by the head of the instance.
    ///
    pub def method(env: ConstrEnv, inst: InstDecl, m: String, e: Expr): Map[String, (Type, Type)] \ {Fresh, Report} =
        match (Map.get(inst#traitName, env#traits), Map.get("${inst#traitName}.${m}", env#fns)) {
            case (Some(tr), Some(Scheme.Forall(vars, preds, Type.Fn(ps, r, row)))) =>
                let s = Subst.ofList(List.zip(tr#params, inst#head));
                let own = List.filter(v -> not List.memberOf(v, tr#params), vars);
                let names = match List.find(x -> fst(x) == m, tr#methods) {
                    case Some((_, xs)) => xs
                    case None          => Nil
                };
                // The first bound of a method is the trait itself. Inside the instance it is not a
                // given: the trait is implemented by this instance, whose associated types are known.
                let givens = implied(env, inst#preds ::: List.map(Subst.applyPred(s), List.drop(1, preds)), Nil);
                let locals = List.toMap(List.zip(names, List.map(Subst.apply(s), ps)));
                body(ConstrEnv.withGivens(givens, env), Resolve.scopeOf(inst#vars ::: own), locals, e, Subst.apply(s, r), Subst.apply(s, row))
            case _ => {
                Report.report(TypeError.Unbound("${inst#traitName}.${m}"));
                Map.empty()
            }
        }

    ///
    /// (T-Def) Checks the body `e` against the result type, with the declared row as the ambient
    /// row. A function may declare more than it performs.
    ///
    /// The givens of `env` are the where clause and the implied bounds of the signature.
    ///
    pub def body(env: ConstrEnv, scope: Scope, locals: Locals, e: Expr, ret: Type, row: Type): Map[String, (Type, Type)] \ {Fresh, Report} =
        let (_, wanted) = Run.emits(() -> {
            let (t, _) = Infer.expr(env, scope, locals, { base = row, handlers = Nil }, e);
            // A function that returns `unit` discards the value of its body.
            if (ret == Infer.unit()) () else Emit.emit(Constraint.Relate(Variance.Covariant, t, ret))
        });
        let sol = Solve.solution(env, wanted);
        foreach (err <- sol#errors) Report.report(err);
        Regions.check(env, sol#outlives);
        sol#probes

}

mod Checked {

    ///
    /// Returns the kinds of the errors, in order.
    ///
    pub def tags(c: Checked): List[String] = List.map(match (_, e) -> TypeError.tag(e), c#errors)

    pub def isOk(c: Checked): Bool = List.isEmpty(c#errors)

    ///
    /// Returns the type of the probe `name`.
    ///
    pub def typeOf(name: String, c: Checked): String = match Map.get(name, c#probes) {
        case Some((t, _)) => Type.fmt(t)
        case None         => "no probe `${name}`"
    }

    ///
    /// Returns the row of the probe `name`: what that call, application or operation introduces.
    ///
    pub def rowOf(name: String, c: Checked): String = match Map.get(name, c#probes) {
        case Some((_, e)) => Type.fmt(e)
        case None         => "no probe `${name}`"
    }

    pub def fmt(c: Checked): String =
        let errors = List.map(match (d, e) -> "  error in `${d}`: ${TypeError.fmt(e)}", c#errors);
        let probes = List.map(match (n, (t, e)) -> "  ${n} : ${Type.fmt(t)} ! ${Type.fmt(e)}", Map.toList(c#probes));
        let verdict = if (List.isEmpty(errors)) "  accepted" else "  rejected";
        List.join(String.lineSeparator(), verdict :: errors ::: probes)

}
