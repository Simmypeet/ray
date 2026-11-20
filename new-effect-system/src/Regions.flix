///
/// The check of the outlives constraints that the relations produced.
///
/// This stands in for region inference in the borrow checker. A region may be anything, so the
/// constraints can be solved exactly when every path from one named lifetime to another, through
/// any number of regions, is implied by the where clause.
///
mod Regions {

    pub def check(env: ConstrEnv, outlives: List[(Type, Type)]): Unit \ Report =
        foreach ((a, b) <- consequences(outlives)) {
            if (Entail.outlives(env, a, b)) () else Report.report(TypeError.OutlivesNotImplied(a, b))
        }

    ///
    /// Returns the pairs `'a: 'b` of named lifetimes that the constraints force.
    ///
    pub def consequences(outlives: List[(Type, Type)]): List[(Type, Type)] =
        let named = List.distinct(List.filter(isNamed, List.flatMap(match (a, b) -> a :: b :: Nil, outlives)));
        List.flatMap(a ->
            List.filterMap(b -> if (isNamed(b) and a != b) Some((a, b)) else None, Entail.reachable(outlives, a :: Nil, Nil)),
            named)

    pub def isNamed(t: Type): Bool = match t {
        case Type.Infer(_) => false
        case _             => true
    }

}
