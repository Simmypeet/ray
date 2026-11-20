///
/// A predicate of a where clause. The givens `Γ` are a list of these.
///
pub enum Pred with Eq, Order {
    // Reader[a]                       the trait is implemented
    case Implements(String, List[Type])
    // Reader[a].Aef = {Fs} + e        an associated type or effect is known
    case Equal(Type, Type)
    // ε₁ ~ ε₂                         the two rows agree: an instance that both have, has one label
    case Agree(Type, Type)
    // 'a: 'b                          'a outlives 'b
    case Outlives(Type, Type)
}

mod Pred {

    pub def mapLeaves(f: Type -> Type \ ef, p: Pred): Pred \ ef = match p {
        case Pred.Implements(tr, args) => Pred.Implements(tr, List.map(Type.mapLeaves(f), args))
        case Pred.Equal(t1, t2) =>
            let t3 = Type.mapLeaves(f, t1);
            let t4 = Type.mapLeaves(f, t2);
            Pred.Equal(t3, t4)
        case Pred.Agree(e1, e2) =>
            let e3 = Type.mapLeaves(f, e1);
            let e4 = Type.mapLeaves(f, e2);
            Pred.Agree(e3, e4)
        case Pred.Outlives(a, b) =>
            let a1 = Type.mapLeaves(f, a);
            let b1 = Type.mapLeaves(f, b);
            Pred.Outlives(a1, b1)
    }

    pub def types(p: Pred): List[Type] = match p {
        case Pred.Implements(_, args) => args
        case Pred.Equal(t1, t2)       => t1 :: t2 :: Nil
        case Pred.Agree(e1, e2)       => e1 :: e2 :: Nil
        case Pred.Outlives(a, b)      => a :: b :: Nil
    }

    pub def fmt(p: Pred): String = match p {
        case Pred.Implements(tr, args) => "${tr}[${Type.fmtAll(args)}]"
        case Pred.Equal(t1, t2)        => "${Type.fmt(t1)} = ${Type.fmt(t2)}"
        case Pred.Agree(e1, e2)        => "${Type.fmt(e1)} ~ ${Type.fmt(e2)}"
        case Pred.Outlives(a, b)       => "${Type.fmt(a)}: ${Type.fmt(b)}"
    }

}
