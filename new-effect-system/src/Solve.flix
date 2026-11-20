///
/// What a step of the solver made of a constraint.
///
pub enum Status {
    // Discharged for good.
    case Done
    // Holds for what is known so far, and is looked at again when more is known: a flow into or
    // out of a row variable.
    case Hold
    // Cannot be decided yet. The row variables may still receive entries because of it, and the
    // choices are the labels that wait.
    case Wait(List[IVar], List[Choice])
}

///
/// A label that waits: `Choice(v, ℓ, candidates, default)`.
///
/// `ℓ` is unifiable with each candidate. With `default`, it is matched with the first candidate
/// when nothing else decides.
///
pub enum Choice with Eq, Order {
    case Choice(Variance, Label, List[Label], Bool)
}

pub type alias Solution = {
    errors   = List[TypeError],
    outlives = List[(Type, Type)],
    probes   = Map[String, (Type, Type)]
}

///
/// The constraint solver.
///
/// Types are unified up to lifetimes (`Unify`). An effect variable is never unified: it collects
/// the entries that flow into it (`Flow`), and when nothing can still add to it, it is closed
/// with the value `low(ρ)`. That value is the least row that satisfies its constraints.
///
mod Solve {

    ///
    /// Solves `wanted` under `env`. The outlives constraints are returned, not checked;
    /// see `Regions.check`.
    ///
    pub def solution(env: ConstrEnv, wanted: List[Constraint]): Solution \ Fresh =
        let ((probes, errors), outlives) = Run.store(() -> Run.reports(() -> {
            let inert = saturate(env, wanted);
            leftovers(inert);
            probesOf(env, inert)
        }));
        { errors = errors, outlives = outlives, probes = probes }

    ///
    /// The solver alternates: propagate, close what can be closed, and only when neither makes
    /// progress, apply one default.
    ///
    pub def saturate(env: ConstrEnv, wanted: List[Constraint]): List[(Constraint, Status)] \ {Fresh, Store, Report} =
        let inert = propagate(env, wanted);
        let kept = List.map(fst, inert);
        match closeRows(env, inert) {
            case Some(formed) => saturate(env, formed ::: kept)
            case None => match defaulted(env, inert) {
                case Nil => inert
                case cs  => saturate(env, cs ::: kept)
            }
        }

    ///
    /// Steps every constraint until nothing changes.
    ///
    pub def propagate(env: ConstrEnv, wanted: List[Constraint]): List[(Constraint, Status)] \ {Fresh, Store, Report} =
        let inert = Map.toList(pass(env, wanted, Map.empty()));
        let kept = List.map(fst, inert);
        let moved = Store.changed();
        if (moved or kept != wanted) propagate(env, kept) else inert

    ///
    /// Steps each constraint once, and the constraints it emits. Returns the ones that remain.
    ///
    pub def pass(env: ConstrEnv, work: List[Constraint], acc: Map[Constraint, Status]): Map[Constraint, Status] \ {Fresh, Store, Report} =
        match work {
            case Nil       => acc
            case c :: rest =>
                let (status, emitted) = Run.emits(() -> step(env, c));
                match status {
                    case Status.Done => pass(env, emitted ::: rest, acc)
                    case _           => pass(env, emitted ::: rest, Map.insert(Constraint.mapLeaves(Unify.zonkLeaf, c), status, acc))
                }
        }

    pub def step(env: ConstrEnv, c: Constraint): Status \ {Fresh, Store, Emit, Report} = match c {
        case Constraint.Relate(v, t1, t2)                 => Unify.types(env, v, t1, t2)
        case Constraint.RowEq(v, e1, e2)                  => Flow.equation(env, v, e1, e2)
        case Constraint.Sub(v, e1, hs, e2)                => Flow.sub(env, v, e1, hs, e2)
        case Constraint.Capture(x, l)                     => Flow.capture(env, x, l)
        case Constraint.Holds(Pred.Implements(tr, args))  => implements(env, tr, args)
        case Constraint.Holds(Pred.Agree(e1, e2))         => Flow.agree(env, e1, e2)
        case Constraint.Holds(Pred.Equal(t1, t2))         => {
            Emit.emit(Constraint.Relate(Variance.Invariant, t1, t2));
            Status.Done
        }
        case Constraint.Holds(Pred.Outlives(a, b))        => {
            Store.outlives(Unify.zonk(a), Unify.zonk(b));
            Status.Done
        }
        case Constraint.Probe(_, _, _)                    => Status.Hold
    }

    ///
    /// `Trait[τ…]`. The goal is resolved once it is known; for a row, that is once its row
    /// variables are closed.
    ///
    pub def implements(env: ConstrEnv, tr: String, args: List[Type]): Status \ {Store, Emit, Report} =
        let args1 = List.map(Unify.norm(env), args);
        if (not List.forAll(Type.isKnown, args1)) Status.Wait(Nil, Nil)
        else match Entail.resolve(env, tr, args1) {
            case Resolution.ByGiven(gargs) => {
                foreach ((x, y) <- List.zip(args1, gargs)) Emit.emit(Constraint.Relate(Variance.Invariant, x, y));
                Status.Done
            }
            case Resolution.ByInst(i, s, eqs) => {
                foreach ((x, y) <- eqs) Emit.emit(Constraint.Relate(Variance.Invariant, x, y));
                foreach (p <- i#preds) Emit.emit(Constraint.Holds(Subst.applyPred(s, p)));
                Status.Done
            }
            case Resolution.NoInstance => {
                Report.report(TypeError.NoInstance(tr, args1));
                Status.Done
            }
            case Resolution.Ambiguous(names) => {
                Report.report(TypeError.AmbiguousInstance(tr, args1, names));
                Status.Done
            }
        }

    // -- deciding labels -------------------------------------------------------------------

    pub def choicesOf(inert: List[(Constraint, Status)]): List[Choice] =
        List.flatMap(match (_, st) -> match st {
            case Status.Wait(_, choices) => choices
            case _                       => Nil
        }, inert)

    ///
    /// Matches the first of `choices` with its first candidate, and returns the constraints that
    /// say so. A choice whose constraints are all there already is skipped: it was made before,
    /// and it is waiting for something else.
    ///
    pub def decide(env: ConstrEnv, kept: List[Constraint], choices: List[Choice]): List[Constraint] \ Report = match choices {
        case Nil => Nil
        case Choice.Choice(v, l, c :: _, _) :: rest =>
            let cs = snd(Run.emits(() -> Relate.labels(env, v, l, c)));
            if (List.forAll(x -> List.memberOf(x, kept), cs)) decide(env, kept, rest) else cs
        case _ :: rest => decide(env, kept, rest)
    }

    ///
    /// By default: when the solver can make no other progress, a label that still waits is
    /// matched with its first candidate. For a `run`, an operation whose effect arguments
    /// nothing else determines belongs to the nearest enclosing handler of that effect.
    ///
    /// One default is applied at a time, in the order the operations were written.
    ///
    pub def defaulted(env: ConstrEnv, inert: List[(Constraint, Status)]): List[Constraint] \ Report =
        let open = List.filter(match Choice.Choice(_, _, _, d) -> d, choicesOf(inert));
        decide(env, List.map(fst, inert), List.sortBy(rank, open))

    ///
    /// Inference variables are numbered in source order, so the least one in a label says where
    /// the label was written.
    ///
    pub def rank(ch: Choice): Int32 = match ch {
        case Choice.Choice(_, l, _, _) =>
            List.foldLeft((acc, v) -> match v {
                case IVar.IVar(n, _) => Int32.min(acc, n)
            }, Int32.maxValue(), List.flatMap(Type.ivars, Label.leaves(l)))
    }

    // -- closing ---------------------------------------------------------------------------

    ///
    /// Closes every row variable that nothing can still add to: no constraint that waits lies
    /// upstream of it. A closed variable takes the value `low(ρ)`; a variable that received
    /// nothing closes to `{}`.
    ///
    /// Closing forms a row, and a row is well formed only if its entries agree. The entries of
    /// one instance were merged as they flowed in. For every other pair, the agreement is
    /// returned as a constraint.
    ///
    /// Closing can release constraints that needed the row: a goal `Trait[ρ]`, or an equation
    /// that had two unknowns. Returns `None` if no variable could be closed.
    ///
    pub def closeRows(env: ConstrEnv, inert: List[(Constraint, Status)]): Option[List[Constraint]] \ Store =
        let cs = List.map(match (c, _) -> Constraint.mapLeaves(Unify.zonkLeaf, c), inert);
        let universe = List.distinct(List.flatMap(c -> List.flatMap(rowVars, Constraint.types(c)), cs));
        let waiting = List.flatMap(match (_, st) -> match st {
            case Status.Wait(sinks, _) => sinks
            case _                     => Nil
        }, inert);
        let open = Entail.reachable(List.flatMap(flowEdges, cs), waiting, Nil);
        let closable = List.filter(v -> not List.memberOf(v, open), universe);
        if (List.isEmpty(closable)) None
        else Some(List.flatMap(v -> {
            let gs = Flow.lowOf(env, v);
            Store.bind(v, Row.mk(gs));
            wellFormed(gs)
        }, closable))

    ///
    /// The pairs of entries of a row that agree only if a fact says so.
    ///
    pub def wellFormed(gs: List[Guarded]): List[Constraint] = match gs {
        case Nil       => Nil
        case g :: rest =>
            List.filterMap(h -> if (Agree.decide(g, h) == Verdict.Holds) None
                                else Some(Constraint.Holds(Pred.Agree(Row.ofGuarded(g), Row.ofGuarded(h)))), rest) ::: wellFormed(rest)
    }

    pub def rowVars(t: Type): List[IVar] =
        List.filter(match IVar.IVar(_, k) -> k == Kind.Effect, Type.ivars(t))

    ///
    /// The edges along which entries flow from one row variable to another.
    ///
    pub def flowEdges(c: Constraint): List[(IVar, IVar)] = match c {
        case Constraint.Sub(_, e1, _, e2) => cross(Row.flexVars(e1), Row.flexVars(e2))
        case _                            => Nil
    }

    pub def cross(xs: List[a], ys: List[b]): List[(a, b)] =
        List.flatMap(x -> List.map(y -> (x, y), ys), xs)

    // -- the end ---------------------------------------------------------------------------

    ///
    /// Reports the constraints that still wait when nothing can make progress. Each of them
    /// is a place where an annotation is needed.
    ///
    pub def leftovers(inert: List[(Constraint, Status)]): Unit \ Report =
        foreach ((c, st) <- inert) {
            match st {
                case Status.Wait(_, Nil)     => Report.report(TypeError.CannotInfer(Constraint.fmt(c)))
                case Status.Wait(_, choices) =>
                    foreach (Choice.Choice(_, l, cands, _) <- choices) Report.report(TypeError.AmbiguousLabel(l, cands))
                case _                       => ()
            }
        }

    pub def probesOf(env: ConstrEnv, inert: List[(Constraint, Status)]): Map[String, (Type, Type)] \ Store =
        List.foldLeft((acc, pair) -> match pair {
            case (Constraint.Probe(n, t, e), _) =>
                let t1 = Unify.settle(env, t);
                let e1 = Unify.settle(env, e);
                Map.insert(n, (t1, e1), acc)
            case _ => acc
        }, Map.empty(), inert)

}
