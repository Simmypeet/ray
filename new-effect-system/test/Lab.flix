///
/// Helpers for the tests: short names for types, and functions that run one judgment and print
/// what it gave.
///
mod Lab {

    // -- types -----------------------------------------------------------------------------

    pub def lt(name: String): Type = Type.Var(TVar.TVar(name, Kind.Lifetime))

    pub def tv(name: String): Type = Type.Var(TVar.TVar(name, Kind.Star))

    pub def ev(name: String): Type = Type.Var(TVar.TVar(name, Kind.Effect))

    /// An inference variable for a type. The solver numbers its own from 1000.
    pub def iv(i: Int32): Type = Type.Infer(IVar.IVar(i, Kind.Star))

    /// An inference variable for a row.
    pub def rho(i: Int32): Type = Type.Infer(IVar.IVar(i, Kind.Effect))

    pub def con(name: String, args: List[Type]): Type = Type.Con(name, args)

    pub def int32(): Type = con("int32", Nil)

    pub def bool(): Type = con("bool", Nil)

    pub def refTo(l: String, t: Type): Type = con("Ref", lt(l) :: t :: Nil)

    pub def lbl(e: String, args: List[Type]): Label = Label.Label(e, args)

    pub def fs(): Label = lbl("FileSystem", Nil)

    pub def network(): Label = lbl("Network", Nil)

    pub def io(): Label = lbl("IO", Nil)

    pub def net(): Label = lbl("Net", Nil)

    /// `Log['l]`, covariant.
    pub def log(l: String): Label = lbl("Log", lt(l) :: Nil)

    /// `Cell['l]`, invariant.
    pub def cell(l: String): Label = lbl("Cell", lt(l) :: Nil)

    pub def yields(t: Type): Label = lbl("Yield", t :: Nil)

    /// `{ℓ, …}`
    pub def closed(ls: List[Label]): Type = Row.ofLabels(ls)

    /// `ε₁ + ε₂ + …`
    pub def sum(es: List[Type]): Type = Row.unionAll(es)

    /// `ε − ℓ`
    pub def minus(e: Type, l: Label): Type = Row.minus(e, l)

    /// `Reader[t].Eff`
    pub def effOf(t: Type): Type = Type.Proj(Kind.Effect, "Reader", t :: Nil, "Eff", Nil)

    /// `D[t].A['l]`: an associated effect that takes a lifetime.
    pub def atomAt(l: String): Type = Type.Proj(Kind.Effect, "D", tv("t") :: Nil, "A", lt(l) :: Nil)

    pub def subst(pairs: List[(String, Kind, Type)]): Subst =
        Subst.ofList(List.map(match (name, k, t) -> (TVar.TVar(name, k), t), pairs))

    // -- environments ----------------------------------------------------------------------

    ///     eff FileSystem, Network      eff Log[+'a]      eff Cell['a]      eff Yield[+t]
    ///     struct Vec[+t]       struct Option[+t]
    ///     trait D[t]:  type A['x]: Effect;  type Item
    ///     trait Reader[t]:  type Eff: Effect
    pub def env(): ConstrEnv =
        let star = Param.Param("t", Kind.Star, Variance.Covariant);
        Check.environment(Examples.io() ::: List#{
            Examples.logging(),
            Examples.yielding(),
            Decl.Effect("Cell", Dsl.ltParam("a") :: Nil, Nil),
            Decl.Struct("Vec", star :: Nil),
            Decl.Struct("Option", star :: Nil),
            Decl.Trait("D", Dsl.tyParam("t") :: Nil, List#{
                { name = "A", params = Dsl.ltParam("x") :: Nil, kind = Kind.Effect },
                { name = "Item", params = Nil, kind = Kind.Star }
            }, Nil),
            Decl.Trait("Reader", Dsl.tyParam("t") :: Nil, { name = "Eff", params = Nil, kind = Kind.Effect } :: Nil, Nil)
        })

    pub def given(preds: List[Pred], e: ConstrEnv): ConstrEnv = ConstrEnv.withGivens(preds, e)

    /// `ε₁ ~ ε₂`, as a fact.
    pub def agreed(e1: Type, e2: Type): Pred = Pred.Agree(e1, e2)

    // -- judgments -------------------------------------------------------------------------

    /// The solver numbers its inference variables from 1000, so a test can write its own below that.
    pub def solved(e: ConstrEnv, cs: List[Constraint]): Solution = Run.freshFrom(1000, () -> Solve.solution(e, cs))

    ///
    /// Solves `cs` and returns the outlives constraints between named lifetimes that follow.
    ///
    pub def consequences(e: ConstrEnv, cs: List[Constraint]): List[(Type, Type)] =
        Regions.consequences(solved(e, cs)#outlives)

    pub def fmtOutlives(pairs: List[(Type, Type)]): String =
        List.join(", ", List.sort(List.map(match (a, b) -> "${Type.fmt(a)}: ${Type.fmt(b)}", pairs)))

    ///
    /// Solves `cs` and returns the outlives constraints between named lifetimes that follow,
    /// sorted: `'x: 'z, 'y: 'z`.
    ///
    pub def outlives(e: ConstrEnv, cs: List[Constraint]): String = fmtOutlives(consequences(e, cs))

    ///
    /// Solves `cs` and returns the kinds of the errors.
    ///
    pub def errors(e: ConstrEnv, cs: List[Constraint]): List[String] =
        List.map(TypeError.tag, solved(e, cs)#errors)

    pub def holds(e: ConstrEnv, cs: List[Constraint]): Bool = List.isEmpty(solved(e, cs)#errors)

    /// `ε₁ ≤ ε₂`
    pub def sub(e1: Type, e2: Type): List[Constraint] = Constraint.Sub(Variance.Covariant, e1, Nil, e2) :: Nil

    /// `ε₁ ≤ ℓ₁ ▷ … ▷ ε₂`: `ε₁` is performed under the handlers `hs`, where `ε₂` is allowed.
    pub def under(e1: Type, hs: List[Label], e2: Type): List[Constraint] = Constraint.Sub(Variance.Covariant, e1, hs, e2) :: Nil

    /// `ε₁ ≤[v] ε₂`
    pub def rowEq(v: Variance, e1: Type, e2: Type): List[Constraint] = Constraint.RowEq(v, e1, e2) :: Nil

    /// `ε₁ ~ ε₂`
    pub def agree(e1: Type, e2: Type): List[Constraint] = Constraint.Holds(Pred.Agree(e1, e2)) :: Nil

    ///
    /// Solves `cs` and returns the row that the probe `name` was given.
    ///
    pub def rowOf(e: ConstrEnv, name: String, cs: List[Constraint]): String = match Map.get(name, solved(e, cs)#probes) {
        case Some((_, r)) => Type.fmt(r)
        case None         => "no probe `${name}`"
    }

    pub def typeOf(e: ConstrEnv, name: String, cs: List[Constraint]): String = match Map.get(name, solved(e, cs)#probes) {
        case Some((t, _)) => Type.fmt(t)
        case None         => "no probe `${name}`"
    }

    pub def probe(name: String, r: Type): Constraint = Constraint.Probe(name, Infer.unit(), r)

    pub def reduce(e: ConstrEnv, t: Type): String = Type.fmt(Run.quiet(() -> Reduce.reduce(e, t)))

    pub def bindings(s: Subst): String =
        Map.joinWith((k, t) -> match k {
            case TVar.TVar(name, _) => "${name} := ${Type.fmt(t)}"
        }, ", ", s)

    ///
    /// Matches the head of the instance `name` against the goal `args`.
    ///
    pub def matched(e: ConstrEnv, name: String, args: List[Type]): String = match List.find(i -> i#name == name, e#insts) {
        case Some(i) => match Match.head(i#head, args) {
            case MatchResult.Matched(s, _) => if (Map.isEmpty(s)) "matches" else bindings(s)
            case MatchResult.NoMatch       => "fails"
            case MatchResult.Ambiguous     => "ambiguous"
        }
        case None => "no instance `${name}`"
    }

    ///
    /// Resolves the goal `tr[args]` and returns the instance that was chosen.
    ///
    pub def chosen(e: ConstrEnv, tr: String, args: List[Type]): String = match Entail.resolve(e, tr, args) {
        case Resolution.ByGiven(_)       => "given"
        case Resolution.ByInst(i, _, _)  => i#name
        case Resolution.NoInstance       => "none"
        case Resolution.Ambiguous(names) => "ambiguous: ${List.join(", ", names)}"
    }

    pub def moreSpecific(e: ConstrEnv, i: String, j: String): Bool =
        match (List.find(x -> x#name == i, e#insts), List.find(x -> x#name == j, e#insts)) {
            case (Some(a), Some(b)) => Entail.moreSpecific(a, b)
            case _                  => false
        }

    ///
    /// Returns the bounds of the function `f`: its where clause, and what its signature implies.
    ///
    pub def bounds(e: ConstrEnv, f: String): String = match Map.get(f, e#fns) {
        case Some(Scheme.Forall(_, preds, _)) => List.joinWith(Pred.fmt, ", ", preds)
        case None                             => "no function `${f}`"
    }

    ///
    /// Returns the bounds of the instance `name`.
    ///
    pub def instBounds(e: ConstrEnv, name: String): String = match List.find(i -> i#name == name, e#insts) {
        case Some(i) => List.joinWith(Pred.fmt, ", ", i#preds)
        case None    => "no instance `${name}`"
    }

}
