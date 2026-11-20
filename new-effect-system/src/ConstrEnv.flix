// A type constructor, with the kind and the variance of each parameter.
pub type alias TyConDecl = { name = String, params = List[(Kind, Variance)] }

// An operation of an effect:  def op(τ…): τ
pub type alias OpSig = { name = String, params = List[Type], ret = Type }

// An effect, with the variance of each parameter.
pub type alias EffectDecl = { name = String, params = List[(TVar, Variance)], ops = List[OpSig] }

// An associated type or effect of a trait:  type Aef['x]: Effect
pub type alias AssocDecl = { name = String, params = List[TVar], kind = Kind }

// A trait. `methods` holds the parameter names of each method; its scheme is in `fns`.
pub type alias TraitDecl = { name = String, params = List[TVar], assocs = List[AssocDecl], methods = List[(String, List[String])] }

// The definition of an associated type or effect in an instance:  type Aef['x] = {Log['x]}
pub type alias AssocDef = { name = String, params = List[TVar], body = Type }

// An instance:  inst name[vars] for traitName[head] where preds
pub type alias InstDecl = { name = String, vars = List[TVar], traitName = String, head = List[Type], preds = List[Pred], assocs = List[AssocDef] }

///
/// The constraint environment: the declarations of the program, and the givens `Γ` in scope.
///
/// The givens are the where clause of the function being checked, with the bounds its signature
/// implies. Every judgment `Γ ⊢ …` takes this environment.
///
pub type alias ConstrEnv = {
    tycons  = Map[String, TyConDecl],
    effects = Map[String, EffectDecl],
    traits  = Map[String, TraitDecl],
    insts   = List[InstDecl],
    fns     = Map[String, Scheme],
    givens  = List[Pred]
}

mod ConstrEnv {

    pub def empty(): ConstrEnv = {
        tycons  = Map.empty(),
        effects = Map.empty(),
        traits  = Map.empty(),
        insts   = Nil,
        fns     = Map.empty(),
        givens  = Nil
    }

    ///
    /// The built-in types: `int32`, `bool`, `unit`, `&'a t` and `&'a mut t`.
    ///
    pub def prelude(): ConstrEnv =
        let co = Variance.Covariant;
        let tycons = List#{
            { name = "int32", params = Nil },
            { name = "bool", params = Nil },
            { name = "unit", params = Nil },
            { name = "Ref", params = (Kind.Lifetime, co) :: (Kind.Star, co) :: Nil },
            { name = "RefMut", params = (Kind.Lifetime, co) :: (Kind.Star, Variance.Invariant) :: Nil }
        };
        { tycons = List.toMapWith(d -> (d#name, d), tycons) | empty() }

    pub def withGivens(givens: List[Pred], env: ConstrEnv): ConstrEnv = { givens = givens | env }

    ///
    /// Returns the variances of the parameters of the type constructor `c`.
    ///
    pub def conVariances(env: ConstrEnv, c: String): List[Variance] = match Map.get(c, env#tycons) {
        case Some(d) => List.map(snd, d#params)
        case None    => Nil
    }

    ///
    /// Returns the variances of the parameters of the effect `e`.
    ///
    pub def effectVariances(env: ConstrEnv, e: String): List[Variance] = match Map.get(e, env#effects) {
        case Some(d) => List.map(snd, d#params)
        case None    => Nil
    }

}
