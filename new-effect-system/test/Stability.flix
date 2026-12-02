///
/// What became of one case of a property.
///
pub enum Trial with Eq {
    // The premise does not hold for this case.
    case Skipped
    case Passed
    case Failed(String)
}

///
/// Substitution stability, checked on every combination of a pool of rows, a pool of handlers
/// and a pool of substitutions.
///
/// The property: if `Γ ⊢ J ⇝ C` and `Γ' ⊢ σΓ ⇝ C_σ`, then `Γ' ⊢ σJ ⇝ C'` and `σC ∪ C_σ ⊨ C'`.
/// A judgment that was proved in generic code holds for every instantiation that satisfies the
/// where clause, and asks for no outlives constraint that the generic judgment and the where
/// clause do not already give.
///
mod Stability {

    use Lab.{tv, ev, int32, bool, refTo, fs, network, log, cell, yields, closed, sum, minus, subst, agreed}

    pub def env(): ConstrEnv = Lab.env()

    // -- the pools -------------------------------------------------------------------------

    pub def rows(): List[Type] =
        let a = ev("a");
        let b = ev("b");
        let t = tv("t");
        List#{
            Row.empty(),
            closed(fs() :: Nil),
            closed(fs() :: network() :: Nil),
            closed(yields(t) :: Nil),
            closed(yields(int32()) :: yields(t) :: Nil),
            closed(log("x") :: Nil),
            closed(cell("x") :: Nil),
            closed(yields(refTo("x", t)) :: Nil),
            a,
            sum(a :: b :: Nil),
            sum(closed(log("x") :: Nil) :: a :: Nil),
            sum(closed(fs() :: Nil) :: a :: Nil),
            sum(closed(cell("x") :: Nil) :: b :: Nil),
            minus(a, fs()),
            minus(a, yields(t)),
            minus(a, log("x")),
            sum(closed(yields(t) :: Nil) :: minus(a, yields(t)) :: Nil),
            minus(closed(yields(int32()) :: Nil), yields(t)),
            sum(closed(log("x") :: Nil) :: minus(a, log("x")) :: Nil),
            minus(sum(a :: b :: Nil), fs()),
            sum(minus(a, fs()) :: minus(a, yields(t)) :: Nil),
            sum(minus(a, fs()) :: minus(a, network()) :: Nil),
            // Two atoms that leave out instances that may be one: once `a` and `b` are the same
            // atom, the row has it in two ways.
            sum(List#{closed(yields(t) :: yields(int32()) :: Nil), minus(a, yields(t)), minus(b, yields(int32()))})
        }

    pub def handlers(): List[List[Label]] = List#{
        Nil,
        fs() :: Nil,
        yields(tv("t")) :: Nil,
        log("x") :: Nil,
        yields(int32()) :: fs() :: Nil
    }

    ///
    /// The substitutions: one choice for `t`, one for `a` and one for `b`. Some of them send `a`
    /// and `b` to the same atom.
    ///
    pub def substs(): List[Subst] =
        let c = ev("c");
        let ts = List#{
            Nil,
            ("t", Kind.Star, int32()) :: Nil,
            ("t", Kind.Star, bool()) :: Nil,
            ("t", Kind.Star, refTo("p", int32())) :: Nil
        };
        let effsA = List#{
            Nil,
            ("a", Kind.Effect, Row.empty()) :: Nil,
            ("a", Kind.Effect, closed(fs() :: yields(int32()) :: Nil)) :: Nil,
            ("a", Kind.Effect, closed(log("y") :: Nil)) :: Nil,
            ("a", Kind.Effect, closed(cell("y") :: yields(refTo("q", int32())) :: Nil)) :: Nil,
            ("a", Kind.Effect, sum(closed(fs() :: Nil) :: c :: Nil)) :: Nil,
            ("a", Kind.Effect, minus(c, yields(int32()))) :: Nil,
            // With `b := c`, two atoms become one.
            ("a", Kind.Effect, c) :: Nil
        };
        let bs = List#{
            Nil,
            ("b", Kind.Effect, closed(network() :: log("z") :: Nil)) :: Nil,
            ("b", Kind.Effect, closed(cell("z") :: yields(bool()) :: Nil)) :: Nil,
            ("b", Kind.Effect, closed(yields(refTo("q", int32())) :: Nil)) :: Nil,
            ("b", Kind.Effect, c) :: Nil
        };
        List.flatMap(x -> List.flatMap(y -> List.map(z -> subst(x ::: y ::: z), bs), effsA), ts)

    ///
    /// The where clause of the generic code: what the rows of the judgment imply, and a few
    /// facts that let a handler receive the operations of an opaque row.
    ///
    pub def givens(e1: Type, e2: Type): List[Pred] =
        Check.implied(env(), List#{
            agreed(ev("a"), closed(log("x") :: Nil)),
            agreed(ev("a"), closed(yields(tv("t")) :: Nil)),
            agreed(ev("b"), closed(log("x") :: Nil))
        }, e1 :: e2 :: Nil)

    ///
    /// The where clause at the place of the instantiation.
    ///
    pub def outer(): List[Pred] = List#{
        agreed(ev("c"), closed(log("x") :: Nil)),
        agreed(ev("c"), closed(log("y") :: Nil)),
        agreed(ev("c"), closed(yields(refTo("p", int32())) :: Nil)),
        agreed(ev("c"), closed(yields(tv("t")) :: Nil))
    }

    // -- the property ----------------------------------------------------------------------

    pub def entailed(edges: List[(Type, Type)], wanted: (Type, Type)): Bool = match wanted {
        case (a, b) => a == b or a == Type.Forever or List.memberOf(b, Entail.reachable(edges, a :: Nil, Nil))
    }

    pub def trial(e1: Type, hs: List[Label], e2: Type, s: Subst): Trial =
        let gamma = givens(e1, e2);
        let generic = Lab.solved(Lab.given(gamma, env()), Lab.under(e1, hs, e2));
        if (List.nonEmpty(generic#errors)) Trial.Skipped
        else {
            let here = Lab.given(outer(), env());
            let satisfied = Lab.solved(here, List.map(p -> Constraint.Holds(Subst.applyPred(s, p)), gamma));
            if (List.nonEmpty(satisfied#errors)) Trial.Skipped
            else {
                let hs1 = List.map(Subst.applyLabel(s), hs);
                let after = Lab.solved(here, Lab.under(Subst.apply(s, e1), hs1, Subst.apply(s, e2)));
                let name = "${Type.fmt(e1)} <= ${List.joinWith(Label.fmt, " > ", hs)} > ${Type.fmt(e2)}  with  ${Lab.bindings(s)}";
                if (List.nonEmpty(after#errors)) Trial.Failed("${name}: ${List.joinWith(TypeError.fmt, "; ", after#errors)}")
                else {
                    let known = List.map(match (a, b) -> (Subst.apply(s, a), Subst.apply(s, b)), Regions.consequences(generic#outlives))
                        ::: Regions.consequences(satisfied#outlives)
                        ::: List.filterMap(p -> match p {
                            case Pred.Outlives(a, b) => Some((a, b))
                            case _                   => None
                        }, outer());
                    let extra = List.filter(w -> not entailed(known, w), Regions.consequences(after#outlives));
                    if (List.isEmpty(extra)) Trial.Passed
                    else Trial.Failed("${name}: needs ${Lab.fmtOutlives(extra)}, has ${Lab.fmtOutlives(known)}")
                }
            }
        }

    ///
    /// Runs the property on the rows `lefts` against every row, handler list and substitution.
    ///
    pub def trials(lefts: List[Type]): List[Trial] =
        List.flatMap(e1 -> List.flatMap(e2 -> List.flatMap(hs -> List.map(s -> trial(e1, hs, e2, s), substs()), handlers()), rows()), lefts)

    pub def passed(ts: List[Trial]): Int32 = List.count(t -> t == Trial.Passed, ts)

    pub def failures(ts: List[Trial]): List[String] = List.filterMap(t -> match t {
        case Trial.Failed(msg) => Some(msg)
        case _                 => None
    }, ts)

    // -- the shape, on its own -------------------------------------------------------------

    ///
    /// `⌊ε₁⌋ ⊆ ⌊ε₂⌋` implies `⌊σε₁⌋ ⊆ ⌊σε₂⌋`, for every pair of rows and every substitution.
    /// Returns the number of cases where the premise holds, and the cases that fail.
    ///
    pub def shape(): (Int32, List[String]) =
        let cases = List.flatMap(e1 -> List.flatMap(e2 ->
            if (Cover.row(e1, e2)) List.map(s -> (e1, e2, s), substs()) else Nil, rows()), rows());
        let bad = List.filterMap(match (e1, e2, s) ->
            if (Cover.row(Subst.apply(s, e1), Subst.apply(s, e2))) None
            else Some("${Type.fmt(e1)} <= ${Type.fmt(e2)}  with  ${Lab.bindings(s)}"), cases);
        (List.length(cases), bad)

    ///
    /// Normal forms commute with substitution: `σ(ε₁ + ε₂) = σε₁ + σε₂` and `σ(ε − ℓ) = σε − σℓ`.
    ///
    pub def homomorphism(): (Int32, List[String]) =
        let ls = List#{fs(), yields(tv("t")), yields(int32()), log("x")};
        let unions = List.flatMap(e1 -> List.flatMap(e2 -> List.map(s -> {
            let lhs = Type.erase(Subst.apply(s, Row.union(e1, e2)));
            let rhs = Type.erase(Row.union(Subst.apply(s, e1), Subst.apply(s, e2)));
            if (lhs == rhs) None else Some("(${Type.fmt(e1)}) + (${Type.fmt(e2)})  with  ${Lab.bindings(s)}: ${Type.fmt(lhs)} and ${Type.fmt(rhs)}")
        }, substs()), rows()), rows());
        let differences = List.flatMap(e -> List.flatMap(l -> List.map(s -> {
            let lhs = Type.erase(Subst.apply(s, Row.minus(e, l)));
            let rhs = Type.erase(Row.minus(Subst.apply(s, e), Subst.applyLabel(s, l)));
            if (lhs == rhs) None else Some("(${Type.fmt(e)}) - ${Label.fmt(l)}  with  ${Lab.bindings(s)}: ${Type.fmt(lhs)} and ${Type.fmt(rhs)}")
        }, substs()), ls), rows());
        (List.length(unions) + List.length(differences), List.filterMap(x -> x, unions ::: differences))

}
