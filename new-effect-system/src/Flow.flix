///
/// What became of one entry of a row.
///
pub enum Decision {
    case Settled
    case Unsettled
    case Pending(Choice)
}

///
/// Rows with unknowns: an effect that is performed under handlers, and row equations.
///
/// An effect variable `ρ` is never unified. The guarded entries that flow into it are collected
/// in `low(ρ)`, which only grows. Every function here looks at what is known now, does what that
/// allows, and says whether it has to be looked at again.
///
mod Flow {

    // -- low(ρ) ----------------------------------------------------------------------------

    ///
    /// Returns `low(ρ)` under what is known now, in normal form.
    ///
    pub def lowOf(env: ConstrEnv, rho: IVar): List[Guarded] \ Store =
        Run.quiet(() -> Row.view(Unify.norm(env, Type.Row(Store.low(rho)))))

    ///
    /// Returns the entries of the row `r` that are known now: its labels, its rigid atoms, and
    /// what has flowed into its row variables, with the guard of each variable.
    ///
    pub def present(env: ConstrEnv, r: Type): List[Guarded] \ Store =
        let flowed = List.flatMap(match (rho, ks) -> List.map(Guarded.minus(ks), lowOf(env, rho)), Row.flexible(r));
        Row.fixed(Row.mk(Row.fixed(r) ::: flowed))

    ///
    /// `g` flows into `ρ`.
    ///
    /// When `low(ρ)` has an entry that provides `g` outright, `g` is related to it. Otherwise
    /// `g` enters `low(ρ)` with regions of its own, and is related to that copy: an inferred
    /// row has one label for each instance, at a lifetime that every label that flowed in
    /// satisfies.
    ///
    /// Only an entry of the same generator counts, not one that the labels of `low(ρ)` complete:
    /// what `low(ρ)` holds depends on the order in which entries flow in, and what is asked of
    /// `g` must not.
    ///
    pub def addLow(env: ConstrEnv, v: Variance, g: Guarded, rho: IVar): Unit \ { Fresh, Store, Emit, Report } =
        match Cover.outright(g, lowOf(env, rho)) {
            case ys if List.nonEmpty(ys) =>
                foreach (y <- ys)
                    Relate.entries(env, v, Guarded.generator(g), Guarded.generator(y))
            case _ => match g {
                case Guarded.Guarded(x, ks) =>
                    let copy = Entry.mapLeaves(l -> if (Type.isLifetime(l)) Fresh.fresh(Kind.Lifetime) else l, x);
                    Store.grow(rho, Guarded.Guarded(copy, ks));
                    Relate.entries(env, v, x, copy)
            }
        }

    ///
    /// Relates the lifetimes of `g` to what covers it: its generator to the generator that
    /// matches, and, for an instance that a label of the allowed row provides, agreement with
    /// that label.
    ///
    pub def relateSteps(env: ConstrEnv, v: Variance, g: Guarded, steps: List[Step]): Unit \ { Emit, Report } =
        foreach (s <- steps) {
            match s {
                case Step.Match(y)   => Relate.entries(env, v, Guarded.generator(g), Guarded.generator(y))
                case Step.Capture(l) => Emit.emit(Constraint.Capture(Row.ofGuarded(g), l))
            }
        }

    // -- equations -------------------------------------------------------------------------

    ///
    /// `ε₁ ≤[v] ε₂`: a row inside a type.
    ///
    /// The two rows have the same instances and atoms. The equation is solved with two flows,
    /// one in each direction: every entry of one side is in the other.
    ///
    pub def equation(env: ConstrEnv, v: Variance, e1: Type, e2: Type): Status \ { Store, Emit } =
        let r1 = Unify.norm(env, e1);
        let r2 = Unify.norm(env, e2);
        if (r1 == r2 and not List.exists(Type.isLifetime, Type.leaves(r1)))
            Status.Done
        else {
            Emit.emit(Constraint.Sub(v, r1, Nil, r2));
            Emit.emit(Constraint.Sub(Variance.flip(v), r2, Nil, r1));
            Status.Done
        }

    // -- performing ------------------------------------------------------------------------

    ///
    /// `ε₁ ≤ ℓ₁ ▷ … ▷ ℓₙ ▷ ε₂`: the row `ε₁` is performed under the handlers `ℓ₁ … ℓₙ`, innermost
    /// first, in a place where `ε₂` is allowed.
    ///
    /// Each entry of `ε₁` goes through the handlers. A handler takes the label of its instance,
    /// lets through what is apart from it, and adds its instance to the guard of anything else.
    /// What is left has to be in `ε₂`: it is covered by what `ε₂` has, or it flows into the row
    /// variable of `ε₂`.
    ///
    pub def sub(env: ConstrEnv, v: Variance, e1: Type, hs: List[Label], e2: Type): Status \ { Fresh, Store, Emit, Report } =
        let r1 = Unify.norm(env, e1);
        let hs1 = List.map(Unify.normLabel(env), hs);
        let r2 = Unify.norm(env, e2);
        if (List.isEmpty(hs1) and r1 == r2 and not List.exists(Type.isLifetime, Type.leaves(r1)))
            Status.Done
        else {
            let ds = List.map(through(env, v, hs1, r2), present(env, r1));
            // While this waits, the row variables of `r2` may still receive entries because of it.
            let flowing = List.nonEmpty(Row.flexVars(r1)) or List.nonEmpty(Row.flexVars(r2));
            summarize(ds, List.nonEmpty(Row.stuck(r1)), flowing, Row.flexVars(r2))
        }

    ///
    /// Takes the entry `g` through the handlers `hs`, and puts what is left into `r2`.
    ///
    pub def through(env: ConstrEnv, v: Variance, hs: List[Label], r2: Type, g: Guarded): Decision \ { Fresh, Store, Emit, Report } = match hs {
        case Nil => include(env, v, r2, g)
        case h :: rest =>
            if (Guarded.excludes(g, h))
                through(env, v, rest, r2, g)
            else
                match g {
                    case Guarded.Guarded(Entry.Lbl(l), _) => match Compare.labels(l, h) {
                        // The handler handles the label: its arguments are related to the handler's.
                        case Outcome.Same => {
                            Relate.labels(env, Variance.Covariant, l, h);
                            Decision.Settled
                        }
                        case Outcome.Apart => through(env, v, rest, r2, g)
                        case Outcome.Blocked => past(env, v, h, rest, r2, g)
                        case Outcome.Unifiable => Decision.Pending(Choice.Choice(Variance.Covariant, l, h :: Nil, true))
                    }
                    case Guarded.Guarded(Entry.Atom(_), _) => past(env, v, h, rest, r2, g)
                }
    }

    ///
    /// The entry `g` may or may not have the instance of the handler `h`. If it has, the handler
    /// takes it, which the entry must allow (`g ◁ h`). The rest, `g − h`, goes on.
    ///
    pub def past(env: ConstrEnv, v: Variance, h: Label, rest: List[Label], r2: Type, g: Guarded): Decision \ { Fresh, Store, Emit, Report } = {
        Emit.emit(Constraint.Capture(Row.ofGuarded(g), h));
        match Row.decide(Guarded.minus(h :: Nil, g)) {
            case Some(g1) => through(env, v, rest, r2, g1)
            case None     => Decision.Settled
        }
    }

    ///
    /// Puts the entry `g` into the row `r2`. It is related to what covers it there. If nothing
    /// does, it goes to the row variable of `r2`, and if `r2` has no row variable either, `g` is
    /// not allowed.
    ///
    /// The labels that take a part of `g` are those of the fixed part of `r2` (see
    /// `Cover.findIn`). What has flowed into the row variable so far only provides the rest.
    ///
    pub def include(env: ConstrEnv, v: Variance, r2: Type, g: Guarded): Decision \ { Fresh, Store, Emit, Report } =
        match Cover.findIn(Row.fixed(r2), g, present(env, r2)) {
            case Found.Covered(steps) => {
                relateSteps(env, v, g, steps);
                Decision.Settled
            }
            case Found.NotCovered => match g {
                case Guarded.Guarded(Entry.Lbl(l), _) =>
                    let cands = List.filter(c -> Compare.labels(l, c) == Outcome.Unifiable, List.map(fst, Row.labels(r2)));
                    match (cands, Row.flexible(r2), Row.stuck(r2)) {
                        case (Nil, _, _) => place(env, v, r2, g)
                        // By force: one candidate, and nowhere else to go.
                        case (c :: Nil, Nil, Nil) => {
                            Relate.labels(env, v, l, c);
                            Decision.Settled
                        }
                        // Several candidates and nothing to choose by: the arguments have to be written.
                        case (_, Nil, Nil) => Decision.Pending(Choice.Choice(v, l, cands, false))
                        // The label is matched, or it goes to the rest.
                        case (_, _ :: Nil, Nil) => Decision.Pending(Choice.Choice(v, l, cands, true))
                        case _ => Decision.Unsettled
                    }
                case _ => place(env, v, r2, g)
            }
        }

    ///
    /// Puts `g` into the row variable of `r2`.
    ///
    /// The labels of the fixed part of `r2` take their part of `g` first, and only the rest
    /// goes to the variable. So `a` in `{Fs} + ρ` puts `a − Fs` into `ρ`, whatever else `ρ`
    /// receives and in whichever order.
    ///
    /// When the variable is guarded, as in `{Fs} + (ρ − Fs)`, it cannot hold the instances of
    /// its guard: the rest must not have them.
    ///
    pub def place(env: ConstrEnv, v: Variance, r2: Type, g: Guarded): Decision \ { Fresh, Store, Emit, Report } =
        match (Row.flexible(r2), Row.stuck(r2)) {
            // An atom of `r2` may still reduce to a row that has `g`.
            case (_, _ :: _) => Decision.Unsettled
            case (Nil, Nil) => {
                Report.report(TypeError.NotAllowed(g, r2));
                Decision.Settled
            }
            case ((rho, krho) :: Nil, Nil) =>
                let (captures, rest) = Cover.split(Row.fixed(r2), g);
                if (List.exists(k -> Cover.mayHave(rest, k), krho)) {
                    Report.report(TypeError.NotAllowed(g, r2));
                    Decision.Settled
                } else {
                    relateSteps(env, v, g, captures);
                    match Row.decide(Guarded.minus(krho, rest)) {
                        case Some(g1) => addLow(env, v, g1, rho)
                        case None     => ()
                    };
                    Decision.Settled
                }
            // Two row variables: `g` could go to either, so there is no least solution.
            // Wait until all but one are closed.
            case _ => Decision.Unsettled
        }

    pub def summarize(ds: List[Decision], stuck: Bool, flowing: Bool, sinks: List[IVar]): Status =
        let choices = List.filterMap(
            d -> match d {
                case Decision.Pending(ch) => Some(ch)
                case _                    => None
            },
            ds
        );
        let unsettled = List.exists(
            d -> match d {
                case Decision.Unsettled => true
                case _                  => false
            },
            ds
        );
        if (stuck or unsettled or List.nonEmpty(choices))
            Status.Wait(sinks, choices)
        else if (flowing)
            Status.Hold
        else
            Status.Done

    // -- agreement -------------------------------------------------------------------------

    ///
    /// `ε₁ ~ ε₂`. It is decided once both rows are known.
    ///
    pub def agree(env: ConstrEnv, e1: Type, e2: Type): Status \ { Store, Emit, Report } =
        let r1 = Unify.norm(env, e1);
        let r2 = Unify.norm(env, e2);
        if (not Type.isKnown(r1) or not Type.isKnown(r2))
            Status.Wait(Nil, Nil)
        else {
            Agree.rows(env, r1, r2);
            Status.Done
        }

    ///
    /// `x ◁ ℓ`: the handler of `ℓ` may receive the operations that `x` has at the instance of
    /// `ℓ`. That is agreement, reported as what it means for a handler.
    ///
    pub def capture(env: ConstrEnv, x: Type, h: Label): Status \ { Store, Emit, Report } =
        let r = Unify.norm(env, x);
        let h1 = Unify.normLabel(env, h);
        if (not Type.isKnown(r) or not Label.isKnown(h1))
            Status.Wait(Nil, Nil)
        else {
            foreach (g <- Row.view(r)) {
                if (Agree.entries(env, g, Guarded.ofLabel(h1))) () else Report.report(TypeError.UnsafeCapture(Row.ofGuarded(g), h1))
            };
            Status.Done
        }

}
