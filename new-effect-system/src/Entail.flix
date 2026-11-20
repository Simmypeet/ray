///
/// How a goal `Trait[τ…]` is resolved.
///
pub enum Resolution {
    // by a predicate of the where clause in scope
    case ByGiven(List[Type])
    // by an instance, with the bindings of its variables
    case ByInst(InstDecl, Subst, List[(Type, Type)])
    case NoInstance
    case Ambiguous(List[String])
}

///
/// Entailment: what follows from the givens and the instances.
///
mod Entail {

    ///
    /// Resolves the goal `tr[args]`. The arguments are reduced and have no inference variable.
    ///
    pub def resolve(env: ConstrEnv, tr: String, args: List[Type]): Resolution =
        match List.findMap(given(tr, args), env#givens) {
            case Some(gargs) => Resolution.ByGiven(gargs)
            case None        => byInst(env, tr, args)
        }

    pub def given(tr: String, args: List[Type], p: Pred): Option[List[Type]] = match p {
        case Pred.Implements(tr1, args1) =>
            if (tr == tr1 and List.map(Type.erase, args) == List.map(Type.erase, args1)) Some(args1) else None
        case _ => None
    }

    ///
    /// Resolves the goal by an instance: the heads that match are the candidates, and the most
    /// specific candidate is chosen.
    ///
    pub def byInst(env: ConstrEnv, tr: String, args: List[Type]): Resolution =
        let tried = List.filterMap(i -> if (i#traitName == tr) Some((i, Match.head(i#head, args))) else None, env#insts);
        let cands = List.filterMap(match (i, r) -> match r {
            case MatchResult.Matched(s, eqs) => Some((i, s, eqs))
            case _                           => None
        }, tried);
        let unclear = List.filterMap(match (i, r) -> match r {
            case MatchResult.Ambiguous => Some(i#name)
            case _                     => None
        }, tried);
        match cands {
            case Nil                => if (List.isEmpty(unclear)) Resolution.NoInstance else Resolution.Ambiguous(unclear)
            case (i, s, eqs) :: Nil => Resolution.ByInst(i, s, eqs)
            case _ =>
                let best = List.filter(match (i, _, _) ->
                    List.forAll(match (j, _, _) -> i#name == j#name or moreSpecific(i, j), cands), cands);
                match best {
                    case (i, s, eqs) :: Nil => Resolution.ByInst(i, s, eqs)
                    case _                  => Resolution.Ambiguous(List.map(match (i, _, _) -> i#name, cands))
                }
        }

    ///
    /// Returns `true` if the head of `i` is more specific than the head of `j`: `j` matches the
    /// head of `i`, and not the reverse. The variables of the head in target position are held
    /// fixed.
    ///
    pub def moreSpecific(i: InstDecl, j: InstDecl): Bool =
        matches(j#head, i#head) and not matches(i#head, j#head)

    pub def matches(patterns: List[Type], targets: List[Type]): Bool = match Match.head(patterns, targets) {
        case MatchResult.Matched(_, _) => true
        case _                         => false
    }

    ///
    /// `Γ ⊢ 'a: 'b`: reflexivity, `'static`, and the transitive closure of the where clause.
    ///
    pub def outlives(env: ConstrEnv, a: Type, b: Type): Bool =
        let edges = List.filterMap(p -> match p {
            case Pred.Outlives(x, y) => Some((x, y))
            case _                   => None
        }, env#givens);
        a == b or a == Type.Forever or List.memberOf(b, reachable(edges, a :: Nil, Nil))

    ///
    /// Returns the nodes that can be reached from `frontier` along `edges`.
    ///
    pub def reachable(edges: List[(a, a)], frontier: List[a], seen: List[a]): List[a] with Eq[a] = match frontier {
        case Nil       => seen
        case x :: rest =>
            if (List.memberOf(x, seen)) reachable(edges, rest, seen)
            else {
                let next = List.filterMap(match (src, dst) -> if (src == x) Some(dst) else None, edges);
                reachable(edges, next ::: rest, x :: seen)
            }
    }

}
