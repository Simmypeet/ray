///
/// The kind of a type.
///
pub enum Kind with Eq, Order, ToString {
    // The type of a value:  int32,  &'a t,  def() -> unit \ {Fs}
    case Star
    // An effect row:        {Fs | e}
    case Effect
    // A lifetime:           'a
    case Lifetime
}
