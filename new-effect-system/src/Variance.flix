///
/// How a parameter of a type constructor or of an effect varies with its argument.
///
/// `Ref` is covariant in its lifetime: `&'a t` may be used where `&'b t` is expected when `'a: 'b`.
///
pub enum Variance with Eq, Order, ToString {
    case Covariant
    case Contravariant
    case Invariant
}

mod Variance {

    ///
    /// Returns `v` with its direction reversed.
    ///
    pub def flip(v: Variance): Variance = match v {
        case Variance.Covariant     => Variance.Contravariant
        case Variance.Contravariant => Variance.Covariant
        case Variance.Invariant     => Variance.Invariant
    }

    ///
    /// Returns `v ∘ w`: the variance of a position of variance `w` that lies inside a position of variance `v`.
    ///
    pub def xform(v: Variance, w: Variance): Variance = match v {
        case Variance.Covariant     => w
        case Variance.Contravariant => flip(w)
        case Variance.Invariant     => Variance.Invariant
    }

}
