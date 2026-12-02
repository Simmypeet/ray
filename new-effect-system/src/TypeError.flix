pub enum TypeError with Eq, Order {
    // the two types differ
    case Mismatch(Type, Type)
    // the entry is performed, but the row that is allowed does not have it
    case NotAllowed(Guarded, Type)
    // the two rows may have one instance with two different labels
    case NotAgreed(Type, Type)
    // a handler would receive operations of a row it cannot see into, at lifetimes it knows nothing about
    case UnsafeCapture(Type, Label)
    // several facts of the where clause make the two entries agree, each at other lifetimes
    case AmbiguousAgreement(Type, Type, List[Pred])
    case NoInstance(String, List[Type])
    case AmbiguousInstance(String, List[Type], List[String])
    // the label may be any of the candidates, and nothing decides
    case AmbiguousLabel(Label, List[Label])
    case CannotInfer(String)
    // the where clause does not imply that the first lifetime outlives the second
    case OutlivesNotImplied(Type, Type)
    case Unbound(String)
    case Arity(String, Int32, Int32)
    case KindMismatch(String, Kind, Kind)
    case IllFormed(String)
}

mod TypeError {

    ///
    /// Returns the name of the kind of error.
    ///
    pub def tag(e: TypeError): String = match e {
        case TypeError.Mismatch(_, _)             => "Mismatch"
        case TypeError.NotAllowed(_, _)           => "NotAllowed"
        case TypeError.NotAgreed(_, _)            => "NotAgreed"
        case TypeError.UnsafeCapture(_, _)        => "UnsafeCapture"
        case TypeError.AmbiguousAgreement(_, _, _) => "AmbiguousAgreement"
        case TypeError.NoInstance(_, _)           => "NoInstance"
        case TypeError.AmbiguousInstance(_, _, _) => "AmbiguousInstance"
        case TypeError.AmbiguousLabel(_, _)       => "AmbiguousLabel"
        case TypeError.CannotInfer(_)             => "CannotInfer"
        case TypeError.OutlivesNotImplied(_, _)   => "OutlivesNotImplied"
        case TypeError.Unbound(_)                 => "Unbound"
        case TypeError.Arity(_, _, _)             => "Arity"
        case TypeError.KindMismatch(_, _, _)      => "KindMismatch"
        case TypeError.IllFormed(_)               => "IllFormed"
    }

    pub def fmt(e: TypeError): String = match e {
        case TypeError.Mismatch(t1, t2) =>
            "expected `${Type.fmt(t2)}`, found `${Type.fmt(t1)}`"
        case TypeError.NotAllowed(g, row) =>
            "`${Guarded.fmt(g)}` is performed here, but it is not in the row `${Type.fmt(row)}`"
        case TypeError.NotAgreed(e1, e2) =>
            "`${Type.fmt(e1)}` and `${Type.fmt(e2)}` are not known to agree: add `where (${Type.fmt(e1)} ~ ${Type.fmt(e2)})`"
        case TypeError.UnsafeCapture(x, l) =>
            "the handler of `${Label.fmt(l)}` would also receive the operations of `${Type.fmt(x)}`, at lifetimes that are not known here: add `where (${Type.fmt(x)} ~ {${Label.fmt(l)}})`"
        case TypeError.AmbiguousAgreement(e1, e2, facts) =>
            "`${Type.fmt(e1)} ~ ${Type.fmt(e2)}` follows from ${List.joinWith(f -> "`${Pred.fmt(f)}`", " and from ", facts)}, at different lifetimes: state it directly"
        case TypeError.NoInstance(tr, args) =>
            "no instance of `${tr}[${Type.fmtAll(args)}]`"
        case TypeError.AmbiguousInstance(tr, args, names) =>
            "`${tr}[${Type.fmtAll(args)}]` is ambiguous between ${List.join(", ", names)}"
        case TypeError.AmbiguousLabel(l, cands) =>
            "`${Label.fmt(l)}` may be any of ${List.joinWith(Label.fmt, ", ", cands)}: write its arguments"
        case TypeError.CannotInfer(what) =>
            "cannot infer `${what}`: an annotation is needed"
        case TypeError.OutlivesNotImplied(a, b) =>
            "`${Type.fmt(a)}: ${Type.fmt(b)}` is required, and the where clause does not imply it"
        case TypeError.Unbound(n) =>
            "`${n}` is not defined"
        case TypeError.Arity(n, expected, found) =>
            "`${n}` takes ${expected} arguments, found ${found}"
        case TypeError.KindMismatch(n, expected, found) =>
            "`${n}` has kind ${found}, expected ${expected}"
        case TypeError.IllFormed(msg) => msg
    }

}
