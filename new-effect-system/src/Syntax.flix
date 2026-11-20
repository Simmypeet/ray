///
/// Surface types. `+`, `-` and `{ℓ, …}` exist only here: resolution turns them into one row in
/// normal form.
///
pub enum Ty {
    // int32, Vec[t], t, e. Inside the braces of a row: a label, Yield[int32].
    case Name(String, List[Ty])
    // 'a, 'static
    case Lt(String)
    // def(τ…) -> τ \ ε
    case Fn(List[Ty], Ty, Ty)
    // Trait[τ…].A[υ…]
    case Proj(String, List[Ty], String, List[Ty])
    // {ℓ, …}            the labels
    case Row(List[Ty])
    // ε + ε             the merge: the operands may overlap, and must agree where they do
    case Union(Ty, Ty)
    // ε - ℓ             the row without the instance of the label ℓ
    case Minus(Ty, Ty)
    // _                 to be inferred
    case Hole
}

///
/// Surface predicates of a where clause.
///
pub enum Bound {
    // Reader[a]
    case Implements(String, List[Ty])
    // Reader[a].Aef = {Fs} + e
    case Equal(Ty, Ty)
    // ε₁ ~ ε₂
    case Agree(Ty, Ty)
    // 'a: 'b
    case Outlives(String, String)
}

///
/// A clause of a handler:  def op(x…): body
///
pub enum Clause {
    case Clause(String, List[String], Expr)
}

pub enum Expr {
    case Var(String)
    case Int(Int32)
    case Bool(Bool)
    case Unit
    // let x = e₁; e₂
    case Let(String, Expr, Expr)
    // e₁; e₂
    case Seq(Expr, Expr)
    case If(Expr, Expr, Expr)
    // e.&
    case Borrow(Expr)
    // (x: τ, …) \ ε -> e        the types and the row may be left out
    case Lambda(List[(String, Ty)], Option[Ty], Expr)
    // e(e…)                     a call of a function value
    case Apply(Expr, List[Expr])
    // f[τ…](e…)                 a call of a function or of a trait method `Trait.method`
    case Call(String, List[Ty], List[Expr])
    // E[τ…].op(e…)              the arguments of the effect may be left out
    case Perform(String, List[Ty], String, List[Expr])
    // run e with E[τ…] { clauses }
    case Run(Expr, String, List[Ty], List[Clause])
    // e: τ
    case Ann(Expr, Ty)
    // Records the type of `e` under a name, and the row it introduces if it is a call, an
    // application or an operation. It has no other meaning.
    case Probe(String, Expr)
}

///
/// A parameter of a declaration, with its kind and, for a struct or an effect, its variance.
///
pub enum Param {
    case Param(String, Kind, Variance)
}

// def op(τ…): τ
pub type alias OpDecl = { name = String, params = List[Ty], ret = Ty }

// type Aef['x]: Effect
pub type alias AssocSig = { name = String, params = List[Param], kind = Kind }

// type Aef['x] = {Log['x]}
pub type alias AssocImpl = { name = String, params = List[String], body = Ty }

// def name[tparams](params) -> ret \ row where bounds
pub type alias Sig = {
    name    = String,
    tparams = List[Param],
    params  = List[(String, Ty)],
    ret     = Ty,
    row     = Ty,
    bounds  = List[Bound]
}

// inst name[tparams] for traitName[args] where bounds
pub type alias InstSig = {
    name      = String,
    tparams   = List[Param],
    traitName = String,
    args      = List[Ty],
    bounds    = List[Bound],
    assocs    = List[AssocImpl],
    methods   = List[(String, Expr)]
}

pub enum Decl {
    case Struct(String, List[Param])
    case Effect(String, List[Param], List[OpDecl])
    case Trait(String, List[Param], List[AssocSig], List[Sig])
    case Inst(InstSig)
    case Def(Sig, Expr)
}
