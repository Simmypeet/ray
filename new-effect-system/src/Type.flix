///
/// A rigid variable: a parameter of a declaration, such as `t`, `e` or `'a`.
///
/// It stands for something fixed that the code in scope cannot see.
///
pub enum TVar(String, Kind) with Eq, Order

///
/// An inference variable: `?t` for a type, `ρ` for a row, `'_` for a region.
///
pub enum IVar(Int32, Kind) with Eq, Order

///
/// Types of every kind. A row and a lifetime are types of kind `Effect` and `Lifetime`.
///
pub enum Type with Eq, Order {
    // t, e, 'a
    case Var(TVar)
    // ?t, ρ, '_
    case Infer(IVar)
    // int32, Vec[t], Ref['a, t]
    case Con(String, List[Type])
    // def(τ…) -> τ \ ε        the row is part of the type
    case Fn(List[Type], Type, Type)
    // Trait[τ…].A[υ…]         an associated type or effect of the instance that implements Trait[τ…]
    case Proj(Kind, String, List[Type], String, List[Type])
    // { x₁ ∖ K₁, …, xₙ ∖ Kₙ }  the only form of a row; `+` and `-` are surface syntax
    case Row(List[Guarded])
    // 'static
    case Forever
    // ⌊'a⌋                    a lifetime that has been erased
    case Erased
}

///
/// A label `E[τ…]`: an effect with its arguments.
///
/// An *instance* is a label with its lifetimes erased. A handler handles one instance, and a row
/// has at most one label for each instance.
///
pub enum Label(String, List[Type]) with Eq, Order

///
/// A generator of a row: a label, or an atom.
///
/// An atom is a row that cannot be looked into: an effect variable, an associated effect that does
/// not reduce, or an inference variable.
///
pub enum Entry with Eq, Order {
    case Lbl(Label)
    case Atom(Type)
}

///
/// A guarded entry `x ∖ K`: what `x` stands for, without the instances in `K`.
///
/// `K` is a set of instances (labels with their lifetimes erased), sorted. For a label `ℓ`, every
/// instance in `K` is one that `ℓ` may or may not turn out to be: an instance that is the same as
/// `ℓ` removes the entry, and an instance that is apart from `ℓ` is dropped from `K`.
///
pub enum Guarded(Entry, List[Label]) with Eq, Order

///
/// The state of an atom.
///
pub enum AtomState with Eq {
    // fixed but unknown here: an effect variable, or a projection that does not reduce
    case Rigid
    // a projection that mentions an inference variable; it may still reduce
    case Stuck
    // an inference variable
    case Flexible
}

mod Type {

    pub def kindOf(t: Type): Kind = match t {
        case Type.Var(TVar.TVar(_, k))   => k
        case Type.Infer(IVar.IVar(_, k)) => k
        case Type.Con(_, _)              => Kind.Star
        case Type.Fn(_, _, _)            => Kind.Star
        case Type.Proj(k, _, _, _, _)    => k
        case Type.Row(_)                 => Kind.Effect
        case Type.Forever                => Kind.Lifetime
        case Type.Erased                 => Kind.Lifetime
    }

    pub def isLifetime(t: Type): Bool = kindOf(t) == Kind.Lifetime

    pub def isEffect(t: Type): Bool = kindOf(t) == Kind.Effect

    ///
    /// Rebuilds `t` with `f` applied to its leaves: variables, inference variables and lifetimes.
    ///
    /// Rows are brought back into normal form on the way, so a row that replaces an atom is
    /// merged into the row around it, and the guards are decided again.
    ///
    pub def mapLeaves(f: Type -> Type \ ef, t: Type): Type \ ef = match t {
        case Type.Con(c, args) => Type.Con(c, List.map(mapLeaves(f), args))
        case Type.Fn(ps, r, e) =>
            let ps1 = List.map(mapLeaves(f), ps);
            let r1 = mapLeaves(f, r);
            let e1 = mapLeaves(f, e);
            Type.Fn(ps1, r1, e1)
        case Type.Proj(k, tr, targs, a, args) =>
            let targs1 = List.map(mapLeaves(f), targs);
            let args1 = List.map(mapLeaves(f), args);
            Type.Proj(k, tr, targs1, a, args1)
        case Type.Row(gs) => Row.mk(List.map(Guarded.mapLeaves(f), gs))
        case _ => f(t)
    }

    ///
    /// Returns the leaves of `t`.
    ///
    pub def leaves(t: Type): List[Type] = match t {
        case Type.Con(_, args)               => List.flatMap(leaves, args)
        case Type.Fn(ps, r, e)               => List.flatMap(leaves, ps) ::: leaves(r) ::: leaves(e)
        case Type.Proj(_, _, targs, _, args) => List.flatMap(leaves, targs ::: args)
        case Type.Row(gs)                    => List.flatMap(Guarded.leaves, gs)
        case _                               => t :: Nil
    }

    pub def ivars(t: Type): List[IVar] =
        List.distinct(
            List.filterMap(
                l -> match l {
                    case Type.Infer(v) => Some(v)
                    case _             => None
                },
                leaves(t)
            )
        )

    pub def tvars(t: Type): List[TVar] =
        List.distinct(
            List.filterMap(
                l -> match l {
                    case Type.Var(v) => Some(v)
                    case _           => None
                },
                leaves(t)
            )
        )

    ///
    /// Returns the inference variables of `t` that stand for a type or a row.
    ///
    /// Regions do not count: nothing ever waits for a region.
    ///
    pub def unknowns(t: Type): List[IVar] =
        List.filter(match IVar.IVar(_, k) -> k != Kind.Lifetime, ivars(t))

    pub def isKnown(t: Type): Bool = List.isEmpty(unknowns(t))

    ///
    /// Returns the row variables of `t` that an equation on `t` could still add entries to:
    /// the ones that are not an argument of a projection.
    ///
    pub def sinks(t: Type): List[IVar] = match t {
        case Type.Infer(v) => if (isEffect(t)) v :: Nil else Nil
        case Type.Con(_, args) => List.flatMap(sinks, args)
        case Type.Fn(ps, r, e) => List.flatMap(sinks, ps) ::: sinks(r) ::: sinks(e)
        case Type.Row(gs) => List.flatMap(
            match Guarded.Guarded(x, _) -> match x {
                case Entry.Lbl(Label.Label(_, args)) => List.flatMap(sinks, args)
                case Entry.Atom(a)                   => sinks(a)
            },
            gs
        )
        case _ => Nil
    }

    ///
    /// Returns the rows that occur in `t`, outermost first.
    ///
    pub def rowsIn(t: Type): List[Type] = match t {
        case Type.Con(_, args) => List.flatMap(rowsIn, args)
        case Type.Fn(ps, r, e) => List.flatMap(rowsIn, ps) ::: rowsIn(r) ::: rowsIn(e)
        case Type.Proj(k, _, targs, _, args) => (if (k == Kind.Effect) t :: Nil else Nil) ::: List.flatMap(rowsIn, targs ::: args)
        case Type.Row(gs) =>
            t
                :: List.flatMap(
                    match Guarded.Guarded(x, _) -> match x {
                        case Entry.Lbl(Label.Label(_, args)) => List.flatMap(rowsIn, args)
                        case Entry.Atom(_)                   => Nil
                    },
                    gs
                )
        case Type.Var(TVar.TVar(_, Kind.Effect)) => t :: Nil
        case _ => Nil
    }

    ///
    /// Returns `⌊t⌋`: `t` with its lifetimes erased.
    ///
    pub def erase(t: Type): Type =
        mapLeaves(l -> if (isLifetime(l)) Type.Erased else l, t)

    ///
    /// Returns `true` if `t` is *plain*: it is closed and has no place for a lifetime.
    ///
    /// Nothing that is substituted later can change a plain type, and two types with the same
    /// erasure, one of which is plain, are equal.
    ///
    pub def isPlain(t: Type): Bool = List.isEmpty(leaves(t)) and not hasProjection(t)

    pub def hasProjection(t: Type): Bool = match t {
        case Type.Proj(_, _, _, _, _) => true
        case Type.Con(_, args) => List.exists(hasProjection, args)
        case Type.Fn(ps, r, e) => List.exists(hasProjection, e :: r :: ps)
        case Type.Row(gs) => List.exists(
            match Guarded.Guarded(x, _) -> match x {
                case Entry.Lbl(Label.Label(_, args)) => List.exists(hasProjection, args)
                case Entry.Atom(a)                   => hasProjection(a)
            },
            gs
        )
        case _ => false
    }

    pub def fmt(t: Type): String = match t {
        case Type.Var(TVar.TVar(n, Kind.Lifetime))   => "'${n}"
        case Type.Var(TVar.TVar(n, _))               => n
        case Type.Infer(IVar.IVar(_, Kind.Lifetime)) => "'_"
        case Type.Infer(IVar.IVar(n, _))             => "?${n}"
        case Type.Con("Ref", l :: inner :: Nil)      => "&${fmt(l)} ${fmt(inner)}"
        case Type.Con("RefMut", l :: inner :: Nil)   => "&${fmt(l)} mut ${fmt(inner)}"
        case Type.Con(c, Nil)                        => c
        case Type.Con(c, args)                       => "${c}[${fmtAll(args)}]"
        case Type.Fn(ps, r, e)                       => "def(${fmtAll(ps)}) -> ${fmt(r)} \\ ${fmt(e)}"
        case Type.Proj(_, tr, targs, a, Nil)         => "${tr}[${fmtAll(targs)}].${a}"
        case Type.Proj(_, tr, targs, a, args)        => "${tr}[${fmtAll(targs)}].${a}[${fmtAll(args)}]"
        case Type.Row(gs)                            => Row.fmt(gs)
        case Type.Forever                            => "'static"
        case Type.Erased                             => "'_"
    }

    pub def fmtAll(ts: List[Type]): String = List.joinWith(fmt, ", ", ts)

}

mod Label {

    pub def effectOf(l: Label): String = match l {
        case Label.Label(e, _) => e
    }

    pub def mapLeaves(f: Type -> Type \ ef, l: Label): Label \ ef = match l {
        case Label.Label(e, args) => Label.Label(e, List.map(Type.mapLeaves(f), args))
    }

    pub def leaves(l: Label): List[Type] = match l {
        case Label.Label(_, args) => List.flatMap(Type.leaves, args)
    }

    pub def isKnown(l: Label): Bool = match l {
        case Label.Label(_, args) => List.forAll(Type.isKnown, args)
    }

    ///
    /// Returns `⌊l⌋`, the instance that `l` denotes.
    ///
    pub def erase(l: Label): Label = mapLeaves(t -> if (Type.isLifetime(t)) Type.Erased else t, l)

    ///
    /// Returns `true` if `l1 ≈ l2`: the two labels denote the same instance.
    ///
    pub def same(l1: Label, l2: Label): Bool = erase(l1) == erase(l2)

    ///
    /// Returns `true` if `l` is plain: it is closed and has no place for a lifetime.
    ///
    pub def isPlain(l: Label): Bool = match l {
        case Label.Label(_, args) => List.forAll(Type.isPlain, args)
    }

    pub def fmt(l: Label): String = match l {
        case Label.Label(e, Nil)  => e
        case Label.Label(e, args) => "${e}[${Type.fmtAll(args)}]"
    }

}

mod Atom {

    pub def state(a: Type): AtomState = match a {
        case Type.Infer(_)            => AtomState.Flexible
        case Type.Proj(_, _, _, _, _) => if (Type.isKnown(a)) AtomState.Rigid else AtomState.Stuck
        case _                        => AtomState.Rigid
    }

    ///
    /// Returns `true` if `a1 ≈ a2`.
    ///
    pub def same(a1: Type, a2: Type): Bool = Type.erase(a1) == Type.erase(a2)

}

mod Entry {

    pub def mapLeaves(f: Type -> Type \ ef, x: Entry): Entry \ ef = match x {
        case Entry.Lbl(l)  => Entry.Lbl(Label.mapLeaves(f, l))
        case Entry.Atom(a) => Entry.Atom(Type.mapLeaves(f, a))
    }

    pub def leaves(x: Entry): List[Type] = match x {
        case Entry.Lbl(l)  => Label.leaves(l)
        case Entry.Atom(a) => Type.leaves(a)
    }

    pub def erase(x: Entry): Entry = match x {
        case Entry.Lbl(l)  => Entry.Lbl(Label.erase(l))
        case Entry.Atom(a) => Entry.Atom(Type.erase(a))
    }

    ///
    /// Returns `true` if the two generators are the same: a label of the same instance, or the
    /// same atom. Lifetimes play no part in this. They are related afterwards.
    ///
    pub def same(x: Entry, y: Entry): Bool = erase(x) == erase(y)

    pub def fmt(x: Entry): String = match x {
        case Entry.Lbl(l)  => Label.fmt(l)
        case Entry.Atom(a) => Type.fmt(a)
    }

}

mod Guarded {

    pub def of(x: Entry): Guarded = Guarded.Guarded(x, Nil)

    pub def ofLabel(l: Label): Guarded = Guarded.Guarded(Entry.Lbl(l), Nil)

    pub def generator(g: Guarded): Entry = match g {
        case Guarded.Guarded(x, _) => x
    }

    pub def guard(g: Guarded): List[Label] = match g {
        case Guarded.Guarded(_, ks) => ks
    }

    pub def mapLeaves(f: Type -> Type \ ef, g: Guarded): Guarded \ ef = match g {
        case Guarded.Guarded(x, ks) =>
            let x1 = Entry.mapLeaves(f, x);
            let ks1 = List.map(Label.mapLeaves(f), ks);
            Guarded.Guarded(x1, ks1)
    }

    pub def leaves(g: Guarded): List[Type] = match g {
        case Guarded.Guarded(x, ks) => Entry.leaves(x) ::: List.flatMap(Label.leaves, ks)
    }

    ///
    /// Returns `g` without the instances `ks` as well.
    ///
    pub def minus(ks: List[Label], g: Guarded): Guarded = match g {
        case Guarded.Guarded(x, ks0) => Guarded.Guarded(x, ks0 ::: ks)
    }

    ///
    /// Returns `true` if the instance of `k` is in the guard of `g`.
    ///
    pub def excludes(g: Guarded, k: Label): Bool = List.memberOf(Label.erase(k), guard(g))

    ///
    /// Returns `true` if `g1` stands for at least what `g2` stands for, whatever is substituted:
    /// the same generator, with a guard that is a part of the guard of `g2`.
    ///
    pub def subsumes(g1: Guarded, g2: Guarded): Bool = match (g1, g2) {
        case (Guarded.Guarded(x1, ks1), Guarded.Guarded(x2, ks2)) =>
            Entry.same(x1, x2) and List.forAll(k -> List.memberOf(k, ks2), ks1)
    }

    pub def fmt(g: Guarded): String = match g {
        case Guarded.Guarded(Entry.Lbl(l), Nil)  => "{${Label.fmt(l)}}"
        case Guarded.Guarded(Entry.Atom(a), Nil) => Type.fmt(a)
        case Guarded.Guarded(Entry.Lbl(l), ks)   => "{${Label.fmt(l)}} - ${List.joinWith(Label.fmt, " - ", ks)}"
        case Guarded.Guarded(Entry.Atom(a), ks)  => "${Type.fmt(a)} - ${List.joinWith(Label.fmt, " - ", ks)}"
    }

}

mod Row {

    ///
    /// The empty row `{}`.
    ///
    pub def empty(): Type = Type.Row(Nil)

    ///
    /// Returns the row with the entries `gs`, in normal form.
    ///
    /// 1. A row in the place of an atom is merged into the row around it, and takes the guard of
    ///    the atom it replaces.
    /// 2. Each guard is decided against its label: an instance that is the same as the label
    ///    removes the entry, and an instance that is apart from it is dropped.
    /// 3. A row has one entry for each generator and guard. Two labels of one instance are one
    ///    entry: a row holds at most one label for an instance, and whoever forms the row has to
    ///    show that the two agree.
    /// 4. An entry that another entry subsumes is dropped: `(a − K) + a = a`.
    /// 5. The entries of one generator are joined into one when that is exact (see `join`):
    ///    `(a − Fs) + (a − Net) = a`.
    ///
    /// A row with one unguarded atom is represented by the atom itself.
    ///
    pub def mk(gs: List[Guarded]): Type =
        let flat = List.flatMap(splice, gs);
        let decided = List.filterMap(decide, flat);
        // Of two entries with one key, the one that was written first stays.
        let merged = List.foldLeft((acc, g) -> if (List.exists(h -> key(h) == key(g), acc)) acc else acc ::: (g :: Nil), Nil, decided);
        let sorted = List.sortWith((g1, g2) -> key(g1) <=> key(g2), merged);
        let pruned = List.filter(g -> not List.exists(h -> key(h) != key(g) and Guarded.subsumes(h, g), sorted), sorted);
        let joined = join(pruned);
        match joined {
            case Guarded.Guarded(Entry.Atom(a), Nil) :: Nil => a
            case _                                          => Type.Row(joined)
        }

    ///
    /// Joins the entries of each generator into one, when that is exact.
    ///
    /// `(x − K₁) + … + (x − Kₙ)` lacks exactly the instances that every `Kᵢ` removes. With `C`
    /// the labels that are in every `Kᵢ`, the sum is `x − C` under every substitution when no
    /// instance outside `C` can be in all the guards at once (see `exact`).
    ///
    /// The whole group is joined or none of it: which pair was joined first would otherwise
    /// decide the result, and it would not be one normal form.
    ///
    pub def join(gs: List[Guarded]): List[Guarded] =
        let gens = List.distinct(List.map(g -> Entry.erase(Guarded.generator(g)), gs));
        List.flatMap(
            x -> {
                let group = List.filter(g -> Entry.erase(Guarded.generator(g)) == x, gs);
                match group {
                    case h :: _ :: _ =>
                        if (exact(group))
                            Guarded.Guarded(Guarded.generator(h), common(group)) :: Nil
                        else
                            group
                    case _ => group
                }
            },
            gens
        )

    ///
    /// Returns `true` if the entries `gs`, of one generator, together lack only the instances
    /// that all their guards name: there is no way to pick one label outside `C` from each
    /// guard such that the picked labels may all be one instance.
    ///
    ///     (a − Fs) + (a − Net)                              exact: Fs # Net
    ///     (a − Yield[t]) + (a − Yield[int32])               not exact: at t = int32
    ///     (a − Fs) + (a − Yield[t]) + (a − Yield[int32])    exact: Fs is apart from both
    ///
    /// Two labels that are not apart are taken to be possibly one instance, so this may say
    /// "not exact" for a group that is, but never the other way.
    ///
    pub def exact(gs: List[Guarded]): Bool =
        let c = common(gs);
        let outside = List.map(g -> List.filter(k -> not List.memberOf(k, c), Guarded.guard(g)), gs);
        not coincide(outside, Nil)

    ///
    /// Returns `true` if one label of each list can be picked such that no two picked labels
    /// are apart.
    ///
    def coincide(rest: List[List[Label]], picked: List[Label]): Bool = match rest {
        case Nil => true
        case ks :: more =>
            List.exists(
                k ->
                    List.forAll(p -> Compare.labels(k, p) != Outcome.Apart, picked)
                        and coincide(more, k :: picked),
                ks
            )
    }

    ///
    /// The labels that every entry of `gs` removes.
    ///
    pub def common(gs: List[Guarded]): List[Label] = match gs {
        case Nil       => Nil
        case g :: rest => List.filter(k -> List.forAll(h -> List.memberOf(k, Guarded.guard(h)), rest), Guarded.guard(g))
    }

    ///
    /// What identifies an entry of a row: its generator without lifetimes, and its guard.
    ///
    pub def key(g: Guarded): (Entry, List[Label]) = match g {
        case Guarded.Guarded(x, ks) => (Entry.erase(x), ks)
    }

    pub def splice(g: Guarded): List[Guarded] = match g {
        case Guarded.Guarded(Entry.Atom(Type.Row(inner)), ks) => List.map(Guarded.minus(ks), inner)
        case _                                                => g :: Nil
    }

    ///
    /// Decides the guard of `g`. Returns `None` when the entry stands for nothing.
    ///
    pub def decide(g: Guarded): Option[Guarded] = match g {
        case Guarded.Guarded(Entry.Lbl(l), ks) =>
            let ks1 = List.sort(List.distinct(List.map(Label.erase, ks)));
            let outcomes = List.map(k -> (k, Compare.labels(l, k)), ks1);
            if (List.exists(match (_, o) -> o == Outcome.Same, outcomes))
                None
            else
                Some(Guarded.Guarded(Entry.Lbl(l), List.filterMap(match (k, o) -> if (o == Outcome.Apart) None else Some(k), outcomes)))
        case Guarded.Guarded(x, ks) =>
            Some(Guarded.Guarded(x, List.sort(List.distinct(List.map(Label.erase, ks)))))
    }

    ///
    /// Returns the entries of the row `t`.
    ///
    pub def view(t: Type): List[Guarded] = match t {
        case Type.Row(gs) => gs
        case _            => Guarded.of(Entry.Atom(t)) :: Nil
    }

    ///
    /// Returns the union `e1 + e2`.
    ///
    pub def union(e1: Type, e2: Type): Type = mk(view(e1) ::: view(e2))

    pub def unionAll(es: List[Type]): Type = mk(List.flatMap(view, es))

    ///
    /// Returns `e − ⌊l⌋`: the row `e` without the instance of `l`.
    ///
    pub def minus(e: Type, l: Label): Type = mk(List.map(Guarded.minus(l :: Nil), view(e)))

    pub def minusAll(e: Type, ls: List[Label]): Type = mk(List.map(Guarded.minus(ls), view(e)))

    pub def ofLabel(l: Label): Type = Type.Row(Guarded.ofLabel(l) :: Nil)

    pub def ofLabels(ls: List[Label]): Type = mk(List.map(Guarded.ofLabel, ls))

    pub def ofGuarded(g: Guarded): Type = mk(g :: Nil)

    ///
    /// Returns the entries of the row `t` whose generator is an inference variable, each with
    /// its guard.
    ///
    pub def flexible(t: Type): List[(IVar, List[Label])] =
        List.filterMap(
            g -> match g {
                case Guarded.Guarded(Entry.Atom(Type.Infer(v)), ks) => Some((v, ks))
                case _                                              => None
            },
            view(t)
        )

    pub def flexVars(t: Type): List[IVar] = List.distinct(List.map(fst, flexible(t)))

    ///
    /// Returns the atoms of the row `t` that may still reduce.
    ///
    pub def stuck(t: Type): List[Type] =
        List.filterMap(
            g -> match g {
                case Guarded.Guarded(Entry.Atom(a), _) => if (Atom.state(a) == AtomState.Stuck) Some(a) else None
                case _                                 => None
            },
            view(t)
        )

    ///
    /// Returns the entries of the row `t` that are fixed: its labels and its rigid atoms.
    ///
    pub def fixed(t: Type): List[Guarded] =
        List.filter(
            g -> match g {
                case Guarded.Guarded(Entry.Lbl(_), _)  => true
                case Guarded.Guarded(Entry.Atom(a), _) => Atom.state(a) == AtomState.Rigid
            },
            view(t)
        )

    ///
    /// Returns the labels of the row `t`, with their guards.
    ///
    pub def labels(t: Type): List[(Label, List[Label])] =
        List.filterMap(
            g -> match g {
                case Guarded.Guarded(Entry.Lbl(l), ks) => Some((l, ks))
                case _                                 => None
            },
            view(t)
        )

    ///
    /// Unguarded labels are written together in braces. Everything else is a term of a sum.
    ///
    pub def fmt(gs: List[Guarded]): String =
        let plain = List.filterMap(
            g -> match g {
                case Guarded.Guarded(Entry.Lbl(l), Nil) => Some(l)
                case _                                  => None
            },
            gs
        );
        let others = List.filter(
            g -> match g {
                case Guarded.Guarded(Entry.Lbl(_), Nil) => false
                case _                                  => true
            },
            gs
        );
        let braces = "{${List.joinWith(Label.fmt, ", ", plain)}}";
        let wrap = g -> match g {
            case Guarded.Guarded(_, Nil) => Guarded.fmt(g)
            case _                       => if (List.length(gs) > 1) "(${Guarded.fmt(g)})" else Guarded.fmt(g)
        };
        match (plain, others) {
            case (_, Nil) => braces
            case (Nil, _) => List.joinWith(wrap, " + ", others)
            case _        => "${braces} + ${List.joinWith(wrap, " + ", others)}"
        }

}

instance ToString[Type] {
    pub def toString(t: Type): String = Type.fmt(t)
}
